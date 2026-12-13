//! [`MetaSource`] over one decrypted Wii U disc partition.
//!
//! The source-agnostic metadata extractor reads only the requested FST file
//! extents; encrypted content ranges are decrypted in bounded chunks.

use anyhow::{Result, anyhow};

use crate::nintendo::wup::disc::partition::PartitionContentSource;
use crate::nintendo::wup::meta_source::{MetaSource, check_meta_file_size};
use crate::nintendo::wup::models::WupTmd;
use crate::nintendo::wup::nus::content_stream::ContentLoader;
use crate::nintendo::wup::nus::fst_parser::VirtualFs;
use crate::nintendo::wup::nus::ticket_parser::TitleKey;

/// [`MetaSource`] backed by one decrypted Wii U disc partition.
pub struct DiscMetaSource<'d> {
    source: PartitionContentSource<'d>,
    title_key: TitleKey,
    tmd: WupTmd,
    fs: VirtualFs,
}

impl<'d> DiscMetaSource<'d> {
    pub fn new(
        source: PartitionContentSource<'d>,
        title_key: TitleKey,
        tmd: WupTmd,
        fs: VirtualFs,
    ) -> Self {
        Self {
            source,
            title_key,
            tmd,
            fs,
        }
    }
}

impl<'d> MetaSource for DiscMetaSource<'d> {
    fn read(&mut self, virtual_path: &str) -> Result<Option<Vec<u8>>> {
        let file = match self.fs.files.iter().find(|f| f.path == virtual_path) {
            Some(f) => f.clone(),
            None => return Ok(None),
        };
        let mut loader = ContentLoader::new(&mut self.source, self.title_key, &self.tmd, &self.fs);
        // Validate the extent (shared / out-of-extent entries) before
        // reserving file_size bytes, so a crafted FST that declares a
        // huge size for a file this title never actually shipped fails
        // cheaply instead of allocating first.
        let extent = match loader.validate_file(&file) {
            Ok(extent) => extent,
            Err(crate::nintendo::wup::error::WupError::FileInheritedFromOtherTitle { .. }) => {
                return Ok(None);
            }
            Err(error) => return Err(anyhow!("disc meta: {error}")),
        };
        check_meta_file_size(virtual_path, u64::from(file.file_size))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(file.file_size as usize)
            .map_err(|e| anyhow!("disc metadata allocation failed: {e}"))?;
        loader
            .stream_prepared_file(&file, extent, |chunk| {
                bytes.extend_from_slice(chunk);
                Ok(())
            })
            .map_err(|error| anyhow!("disc meta: {error}"))?;
        Ok(Some(bytes))
    }
    fn exists(&mut self, virtual_path: &str) -> Result<bool> {
        let file = match self.fs.files.iter().find(|f| f.path == virtual_path) {
            Some(f) => f.clone(),
            None => return Ok(false),
        };
        // Same predicate as read(): a shared or out-of-extent entry has
        // no own bytes on this partition and should not be reported as
        // present.
        let mut loader = ContentLoader::new(&mut self.source, self.title_key, &self.tmd, &self.fs);
        match loader.validate_file(&file) {
            Ok(_) => Ok(true),
            Err(crate::nintendo::wup::error::WupError::FileInheritedFromOtherTitle { .. }) => {
                Ok(false)
            }
            Err(error) => Err(anyhow!("disc meta: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::wup::disc::partition::PartitionContentLocation;
    use crate::nintendo::wup::disc::sector_stream::{InMemoryDisc, SECTOR_SIZE};
    use crate::nintendo::wup::meta_source::MAX_META_FILE_BYTES;
    use crate::nintendo::wup::models::tmd::{TmdContentEntry, TmdContentFlags};
    use crate::nintendo::wup::nus::fst_parser::{FstCluster, FstClusterHashMode, VirtualFile};

    #[test]
    fn read_rejects_a_declared_size_over_the_cap() {
        // The partition and TMD declare a content twice the cap long while
        // the disc holds one sector, so the extent check passes and only
        // the cap stops the read.
        let declared = 2 * MAX_META_FILE_BYTES;
        let mut disc = InMemoryDisc::new(vec![0u8; SECTOR_SIZE]);
        let location = PartitionContentLocation {
            disc_byte_offset: 0,
            size: declared,
        };
        let source = PartitionContentSource::new(&mut disc, vec![(0, location)]);
        let tmd = WupTmd {
            signature_type: 0,
            tmd_version: 1,
            title_id: 0x0005_0000_1010_1000,
            title_type: 0,
            group_id: 0,
            access_rights: 0,
            title_version: 0,
            boot_index: 0,
            content_info_hash: [0; 32],
            contents: vec![TmdContentEntry {
                content_id: 0,
                index: 0,
                flags: TmdContentFlags::ENCRYPTED,
                size: declared,
                hash: [0; 32],
            }],
        };
        let fs = VirtualFs {
            offset_factor: 1,
            hash_is_disabled: false,
            clusters: vec![FstCluster {
                offset: 0,
                size: 0,
                owner_title_id: tmd.title_id,
                group_id: 0,
                hash_mode: FstClusterHashMode::Raw,
            }],
            files: vec![VirtualFile {
                path: "meta/bootTvTex.tga".to_string(),
                cluster_index: 0,
                file_offset: 0,
                file_size: MAX_META_FILE_BYTES as u32 + 1,
                is_shared: false,
            }],
        };
        let mut src = DiscMetaSource::new(source, TitleKey([0; 16]), tmd, fs);

        let err = src.read("meta/bootTvTex.tga").unwrap_err();
        assert!(err.to_string().contains("metadata cap"), "{err}");
    }
}
