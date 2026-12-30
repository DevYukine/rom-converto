//! Synthetic dump folders and hand-built containers for the x1z tests.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use super::casefold::{build_index, fold, path_hash};
use super::error::X1zResult;
use super::format::{
    ATTR_ARCHIVE, ATTR_DIRECTORY, Block, CASEFOLD_ID, COMPAT_FILEHASH, Codec, Extent, ExtentKind,
    HEADER_SIZE, Header, META_TOOL, Node, NodeKind, PackageKind, Platform, SectionType,
    VERSION_MAJOR, VERSION_MINOR, check32, push_meta, to_filetime,
};
use super::pack::write_sections;
use super::reader::{Package, Tree};
use super::verify::{X1zVerifyResult, verify_blocking};
use super::{dump, extract, pack};
use crate::nintendo::nxar::format::CRC32C;
use crate::util::CancelToken;

pub(super) const DUMP_NAME: &str = "ContosoRacer_1.0.0.20_x64__zjr0dfhgjwvde";

pub(super) const BASE_MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/2010/manifest" xmlns:mx="http://schemas.microsoft.com/appx/2013/xbox/manifest" IgnorableNamespaces="mx">
  <Identity Name="ContosoRacer" Publisher="CN=Publisher" Version="1.0.0.20" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>Contoso Racer</DisplayName>
    <PublisherDisplayName>Contoso</PublisherDisplayName>
  </Properties>
  <Applications>
    <Application Id="App" Executable="Racer.exe" EntryPoint="Racer.App">
      <Extensions>
        <mx:Extension Category="xbox.live">
          <mx:XboxLive TitleId="1A2B3C4D" PrimaryServiceConfigId="0c0a1b2c-3d4e-4f50-8a6b-7c8d9e0f1a2b" />
        </mx:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>
"#;

const DLC_MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/2010/manifest" xmlns:mx="http://schemas.microsoft.com/appx/2013/xbox/manifest" IgnorableNamespaces="mx">
  <Identity Name="ContosoRacerPack" Publisher="CN=Publisher" Version="1.0.0.0" ProcessorArchitecture="neutral" />
  <Properties>
    <DisplayName>Contoso Racer Track Pack</DisplayName>
    <PublisherDisplayName>Contoso</PublisherDisplayName>
    <mx:ContentPackage>true</mx:ContentPackage>
    <mx:AllowedProduct Id="6f9619ff-8b86-d011-b42d-00c04fc964ff" />
  </Properties>
</Package>
"#;

/// Bytes zstd cannot shrink, different for every `seed`.
pub(super) fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed ^ 0x1234_5678_9ABC_DEF0;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

/// Bytes zstd shrinks well, without a zero among them.
pub(super) fn text(len: usize) -> Vec<u8> {
    (0..len).map(|i| b'a' + (i / 7 % 26) as u8).collect()
}

/// Writes `files` under `root`, creating their folders.
pub(super) fn write_files(root: &Path, files: &[(&str, Vec<u8>)]) {
    for (name, data) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
}

/// A base game dump with every kind of file and folder the format treats
/// differently.
pub(super) fn base_dump(parent: &Path) -> PathBuf {
    const BLOCK: usize = 128 * 1024;
    let root = parent.join(DUMP_NAME);
    let mut mixed = vec![0; BLOCK];
    mixed.extend(text(BLOCK));
    mixed.extend(vec![0; BLOCK + 9]);
    write_files(
        &root,
        &[
            ("Mount/AppxManifest.xml", BASE_MANIFEST.into()),
            ("Mount/Racer.exe", text(6000)),
            ("Mount/empty.txt", Vec::new()),
            ("Mount/a/x.bin", noise(BLOCK - 1, 1)),
            ("Mount/a.txt", text(BLOCK)),
            ("Mount/Datos/ñandú Ω.bin", text(BLOCK + 1)),
            ("Mount/Datos/noise.bin", noise(2 * BLOCK + 77, 2)),
            ("Mount/Datos/noise copy.bin", noise(2 * BLOCK + 77, 2)),
            ("Mount/Datos/zero.bin", vec![0; 3 * BLOCK + 5]),
            ("Mount/Datos/mixed.bin", mixed),
            ("era.vbi", vec![0x5A; 4096]),
        ],
    );
    fs::create_dir(root.join("Mount/emptydir")).unwrap();
    root
}

/// A small DLC dump.
pub(super) fn dlc_dump(parent: &Path) -> PathBuf {
    let root = parent.join("ContosoRacerPack_1.0.0.0_neutral__zjr0dfhgjwvde");
    write_files(
        &root,
        &[
            ("Mount/AppxManifest.xml", DLC_MANIFEST.into()),
            ("Mount/Tracks/harbor.bin", noise(20_000, 3)),
        ],
    );
    root
}

/// Every path under `root` with its contents, `None` for a folder.
pub(super) fn tree_of(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
            if entry.path().is_dir() {
                pending.push((entry.path(), format!("{name}/")));
                out.insert(name, None);
            } else {
                out.insert(name, Some(fs::read(entry.path()).unwrap()));
            }
        }
    }
    out
}

/// Packs `folder` and returns the container.
pub(super) fn packed(folder: &Path) -> X1zResult<Vec<u8>> {
    let cancel = CancelToken::new();
    let mut out = tempfile::NamedTempFile::new().unwrap();
    pack::pack_blocking(
        &dump::inspect(folder)?,
        pack::list(folder, &cancel)?,
        "dump",
        out.reopen().unwrap(),
        3,
        &AtomicU64::new(0),
        &cancel,
    )?;
    out.flush().unwrap();
    Ok(fs::read(out.path()).unwrap())
}

/// `bytes` as an open file.
pub(super) fn file_of(bytes: &[u8]) -> fs::File {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    file
}

pub(super) fn verify_bytes(bytes: &[u8]) -> X1zResult<X1zVerifyResult> {
    let package = Package::open(file_of(bytes))?;
    verify_blocking(&package, &AtomicU64::new(0), &CancelToken::new())
}

pub(super) fn extract_bytes(bytes: &[u8], output_dir: &Path) -> X1zResult<()> {
    let package = Package::open(file_of(bytes))?;
    extract::extract_blocking(
        &package,
        output_dir,
        &AtomicU64::new(0),
        &CancelToken::new(),
    )
}

/// Edits both header copies of `container` and renews their checksums.
pub(super) fn patch_headers(container: &mut [u8], edit: impl Fn(&mut [u8])) {
    let end = container.len() - HEADER_SIZE;
    for start in [0, end] {
        let header = &mut container[start..start + HEADER_SIZE];
        edit(header);
        renew_checksum(header);
    }
}

pub(super) fn renew_checksum(header: &mut [u8]) {
    let crc = CRC32C.checksum(&header[..HEADER_SIZE - 4]);
    header[HEADER_SIZE - 4..].copy_from_slice(&crc.to_le_bytes());
}

/// The records of a container, for files the writer never produces.
pub(super) struct Parts {
    pub(super) header: Header,
    pub(super) nodes: Vec<Node>,
    pub(super) strings: Vec<u8>,
    pub(super) extents: Vec<Extent>,
    pub(super) blocks: Vec<Block>,
    pub(super) raw_checks: Vec<u32>,
    pub(super) hashes: Vec<[u8; 32]>,
    /// The bytes between the first header copy and the sections.
    pub(super) data: Vec<u8>,
}

impl Parts {
    /// The files of [`Self::sample`].
    pub(super) fn sample_files() -> Vec<(&'static str, Vec<u8>)> {
        let mut a = text(4096);
        a.extend(noise(1000, 4));
        let mut c = vec![0; 5000];
        c.extend(text(4096));
        vec![
            ("a.bin", a),
            ("b.bin", noise(4596, 5)),
            ("c.bin", c),
            ("d/e.txt", Vec::new()),
        ]
    }

    /// A valid container with 4 KiB blocks that uses every codec and extent
    /// type a base game may have: `a.bin` is a zstd and a stored block,
    /// `b.bin` is raw, `c.bin` is zeros and an LZ4 block, and `d/e.txt` is
    /// empty.
    pub(super) fn sample() -> Self {
        let files = Self::sample_files();
        let mut data = Vec::new();
        let mut store = |bytes: &[u8]| {
            let offset = (HEADER_SIZE + data.len()) as u64;
            data.extend_from_slice(bytes);
            offset
        };
        let mut block = |plain: &[u8], codec: Codec| {
            let stored = match codec {
                Codec::Stored => plain.to_vec(),
                Codec::Zstd => zstd::bulk::compress(plain, 3).unwrap(),
                Codec::Lz4 => lz4::block::compress(plain, None, false).unwrap(),
            };
            Block {
                offset: store(&stored),
                stored_size: stored.len() as u32,
                size: plain.len() as u32,
                check: check32(plain),
                codec,
            }
        };
        let blocks = vec![
            block(&files[0].1[..4096], Codec::Zstd),
            block(&files[0].1[4096..], Codec::Stored),
            block(&files[2].1[5000..], Codec::Lz4),
        ];
        let raw_offset = store(&files[1].1);
        let extent = |kind, a, length, b| Extent {
            kind,
            a,
            length,
            b,
            c: 0,
        };
        let mtime = to_filetime(std::time::UNIX_EPOCH);
        let node = |kind, size, first, count| Node {
            parent: 0,
            name_off: 0,
            name_len: 0,
            kind,
            attrs: match kind {
                NodeKind::Dir => ATTR_DIRECTORY,
                NodeKind::File => ATTR_ARCHIVE,
            },
            mtime,
            size,
            first,
            count,
        };
        let mut parts = Self {
            header: Header {
                version_major: VERSION_MAJOR,
                version_minor: VERSION_MINOR,
                kind: PackageKind::Base,
                platform: Platform::Era,
                casefold_id: CASEFOLD_ID,
                feat_compat: COMPAT_FILEHASH,
                feat_incompat: 0,
                file_size: 0,
                content_id: [0; 32],
                scid: [0; 16],
                pkg_version: [1, 0, 0, 0],
                pfn: String::new(),
                display_name: String::new(),
                executable: String::new(),
                block_log2: 12,
                sections: Vec::new(),
            },
            nodes: vec![
                node(NodeKind::Dir, 0, 1, 4),
                node(NodeKind::File, 5096, 0, 1),
                node(NodeKind::File, 4596, 1, 1),
                node(NodeKind::File, 9096, 2, 2),
                node(NodeKind::Dir, 0, 5, 1),
                node(NodeKind::File, 0, 4, 0),
            ],
            strings: Vec::new(),
            extents: vec![
                extent(ExtentKind::Blocks, 2, 5096, 0),
                extent(ExtentKind::Raw, 0, 4596, raw_offset),
                extent(ExtentKind::Zero, 0, 5000, 0),
                extent(ExtentKind::Blocks, 1, 4096, 2),
            ],
            blocks,
            raw_checks: files[1].1.chunks(4096).map(check32).collect(),
            hashes: [&[][..], &files[0].1, &files[1].1, &files[2].1, &[], &[]]
                .iter()
                .enumerate()
                .map(|(i, data)| match i {
                    0 | 4 => [0; 32],
                    _ => *blake3::hash(data).as_bytes(),
                })
                .collect(),
            data,
        };
        parts.nodes[5].parent = 4;
        for (node, name) in [
            (1, "a.bin"),
            (2, "b.bin"),
            (3, "c.bin"),
            (4, "d"),
            (5, "e.txt"),
        ] {
            parts.rename(node, name);
        }
        parts
    }

    pub(super) fn rename(&mut self, node: usize, name: &str) {
        self.nodes[node].name_off = self.strings.len() as u32;
        self.nodes[node].name_len = name.len() as u16;
        self.strings.extend_from_slice(name.as_bytes());
    }

    /// Writes the container. The index and content id only make sense when
    /// the tree is valid.
    pub(super) fn build(&self) -> Vec<u8> {
        let mut header = self.header.clone();
        let mut path_hashes = vec![0; self.nodes.len() - 1];
        if let Ok(tree) = Tree::new(self.nodes.clone(), self.strings.clone())
            && tree.nodes.len() == self.hashes.len()
        {
            header.content_id = tree.content_id(&self.hashes);
            for (i, hash) in path_hashes.iter_mut().enumerate() {
                *hash = path_hash(&fold(&tree.path(i as u32 + 1)));
            }
        }
        let mut meta = Vec::new();
        push_meta(&mut meta, META_TOOL, b"test");
        let mut nodes = Vec::new();
        self.nodes.iter().for_each(|node| node.encode(&mut nodes));
        let mut extents = Vec::new();
        self.extents
            .iter()
            .for_each(|extent| extent.encode(&mut extents));
        let mut blocks = Vec::new();
        self.blocks
            .iter()
            .for_each(|block| block.encode(&mut blocks));

        let mut out = vec![0; HEADER_SIZE];
        out.extend_from_slice(&self.data);
        let pos = out.len() as u64;
        let raw = write_sections(
            &mut out,
            pos,
            header,
            vec![
                (SectionType::Nodes, nodes),
                (SectionType::Strings, self.strings.clone()),
                (SectionType::Index, build_index(&path_hashes)),
                (SectionType::Extents, extents),
                (SectionType::Blocks, blocks),
                (SectionType::Meta, meta),
                (SectionType::FileHash, self.hashes.concat()),
                (
                    SectionType::RawCheck,
                    self.raw_checks
                        .iter()
                        .flat_map(|check| check.to_le_bytes())
                        .collect(),
                ),
            ],
        )
        .unwrap();
        out[..HEADER_SIZE].copy_from_slice(&raw);
        out
    }
}
