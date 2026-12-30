//! `Read + Seek` view over a PFSC file, the block-compressed form a package
//! stores its inner file system in. Blocks inflate on the shared worker pool
//! via [`PipelinedGroupReader`]; the reader thread only reads the source.

use std::io::{self, Read, Seek, SeekFrom};

use flate2::{Decompress, FlushDecompress, Status};

use super::error::{Ps4Error, Ps4Result};
use crate::util::bytes::{u32_le, u64_le};
use crate::util::group_reader::{GroupSpan, PipelinedGroupReader, in_flight_cap};
use crate::util::worker_pool::{Worker, parallelism};

const PFSC_MAGIC: &[u8; 4] = b"PFSC";
const HEADER_LEN: usize = 0x30;
/// Cap on the block size, far above the 64 KiB in use. It bounds what one
/// corrupt header can allocate, and what a read out of order inflates.
const MAX_BLOCK_SIZE: u32 = 1 << 20;
/// Cap on the block count, 512 GiB in the usual 64 KiB blocks. The block
/// table takes several times its stored size in memory.
const MAX_BLOCK_COUNT: u64 = 1 << 23;

enum Block {
    /// Stored bytes, as long as the logical block.
    Stored(Vec<u8>),
    /// One zlib stream.
    Deflated(Vec<u8>),
    /// A hole, which reads as zeros.
    Sparse,
}

struct BlockWork {
    index: u64,
    block: Block,
    /// Logical bytes the block contributes; shorter for the last one.
    size: u32,
}

struct BlockWorker {
    inflater: Decompress,
    block_size: usize,
}

impl Worker<BlockWork, Vec<u8>, Ps4Error> for BlockWorker {
    fn process(&mut self, work: BlockWork) -> Ps4Result<Vec<u8>> {
        let mut out = match work.block {
            Block::Stored(data) => data,
            Block::Sparse => vec![0; work.size as usize],
            Block::Deflated(data) => {
                let mut out = vec![0; self.block_size];
                self.inflater.reset(true);
                let status = self
                    .inflater
                    .decompress(&data, &mut out, FlushDecompress::Finish)
                    .map_err(|e| Ps4Error::Inflate {
                        block: work.index,
                        reason: e.to_string(),
                    })?;
                let written = self.inflater.total_out();
                if status != Status::StreamEnd || written < u64::from(work.size) {
                    return Err(Ps4Error::Inflate {
                        block: work.index,
                        reason: format!("got {written} of {} bytes", work.size),
                    });
                }
                out
            }
        };
        out.truncate(work.size as usize);
        Ok(out)
    }
}

type ProduceFn = Box<dyn FnMut(u64) -> Ps4Result<BlockWork> + Send>;

/// `Read + Seek` view over the decompressed contents of a PFSC file.
pub(super) struct PfscReader {
    pipeline: PipelinedGroupReader<BlockWork, Ps4Error, ProduceFn>,
}

impl PfscReader {
    /// Opens the PFSC file that `inner` holds, `len` bytes long.
    ///
    /// # Errors
    /// Returns [`Ps4Error::Pfs`] when the header or block table is invalid.
    pub fn open<R: Read + Seek + Send + 'static>(mut inner: R, len: u64) -> Ps4Result<Self> {
        let invalid = |what: &str| Ps4Error::Pfs(format!("PFSC {what}"));

        let mut header = [0u8; HEADER_LEN];
        inner.seek(SeekFrom::Start(0))?;
        inner.read_exact(&mut header)?;
        if &header[..4] != PFSC_MAGIC {
            return Err(invalid("magic is missing"));
        }
        let block_size = u32_le(&header, 0x0C);
        if !block_size.is_power_of_two()
            || block_size > MAX_BLOCK_SIZE
            || u64_le(&header, 0x10) != u64::from(block_size)
        {
            return Err(invalid("block size is not supported"));
        }
        let table_offset = u64_le(&header, 0x18);
        let logical_size = u64_le(&header, 0x28);

        let block_count = logical_size.div_ceil(u64::from(block_size));
        // The table must fit the file, which bounds its allocation.
        let table_len = block_count
            .checked_add(1)
            .and_then(|count| count.checked_mul(8))
            .filter(|&size| crate::util::extent_end(table_offset, size, len).is_some())
            .ok_or_else(|| invalid("block table runs past the end of the file"))?;
        if block_count == 0 {
            return Err(invalid("file is empty"));
        }
        if block_count > MAX_BLOCK_COUNT {
            return Err(invalid("file has too many blocks"));
        }
        let mut table = vec![0u8; table_len as usize];
        inner.seek(SeekFrom::Start(table_offset))?;
        inner.read_exact(&mut table)?;
        let offsets: Vec<u64> = table
            .as_chunks::<8>()
            .0
            .iter()
            .map(|offset| u64::from_le_bytes(*offset))
            .collect();
        for pair in offsets.windows(2) {
            let size = pair[1]
                .checked_sub(pair[0])
                .ok_or_else(|| invalid("block table is not in order"))?;
            // A range longer than a block marks a hole and has no data.
            if size <= u64::from(block_size) && pair[1] > len {
                return Err(invalid("block runs past the end of the file"));
            }
        }

        let block_len = move |index: u64| {
            (logical_size - index * u64::from(block_size)).min(u64::from(block_size)) as u32
        };
        let spans = (0..block_count)
            .map(|index| GroupSpan {
                logical_offset: index * u64::from(block_size),
                logical_size: block_len(index),
            })
            .collect();
        let cap = in_flight_cap(u64::from(block_size));
        let workers = (0..parallelism().min(cap))
            .map(|_| BlockWorker {
                inflater: Decompress::new(true),
                block_size: block_size as usize,
            })
            .collect();
        let produce: ProduceFn = Box::new(move |index| {
            let start = offsets[index as usize];
            let stored = offsets[index as usize + 1] - start;
            let block = if stored > u64::from(block_size) {
                Block::Sparse
            } else {
                let mut data = vec![0u8; stored as usize];
                inner.seek(SeekFrom::Start(start))?;
                inner.read_exact(&mut data)?;
                if stored == u64::from(block_size) {
                    Block::Stored(data)
                } else {
                    Block::Deflated(data)
                }
            };
            Ok(BlockWork {
                index,
                block,
                size: block_len(index),
            })
        });
        Ok(Self {
            pipeline: PipelinedGroupReader::new(workers, spans, cap, produce),
        })
    }

    /// Size of the decompressed file in bytes.
    pub fn logical_size(&self) -> u64 {
        self.pipeline.logical_size()
    }
}

impl Read for PfscReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.pipeline.read(buf)
    }
}

impl Seek for PfscReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.pipeline.seek(pos)
    }
}
