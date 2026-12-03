//! The package set every pack input is read into and every output is
//! written from: an application's base, updates, add-ons and Switch 2
//! Edition programs, each a complete file tree whose files name where
//! their bytes live, plus the metadata that sits beside the trees.

use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::Arc;

use crate::nintendo::nup::{FileId, NupReader, TreeNode};
pub(crate) use crate::nintendo::nx::decrypt::Counted;
use crate::nintendo::nx::error::{NxError, NxResult};
use crate::nintendo::nx::models::nacp::Nacp;
use crate::nintendo::nx::models::npdm::{Npdm, Platform};
use crate::nintendo::nx::walker::{InputReader, NcaInput};
use crate::nintendo::nxar::read::{
    SNAPSHOT_NODES_BUDGET, SNAPSHOT_PATH_BUDGET, TOTAL_NODES_BUDGET, TOTAL_PATH_BUDGET,
};
use crate::nintendo::nxar::{NxFileRef, NxReader};

/// Metadata bytes one package set may hold, counted per use.
const META_BUDGET: u64 = 256 << 20;
/// Filesystem table bytes one package set may read: RomFS metadata
/// tables, PFS0 headers and patch tables. Real sets read well under 1 GiB.
const TABLE_BUDGET: u64 = 4 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum PackageKind {
    Base,
    Update,
    Addon,
}

/// Where the bytes of one tree file live. Each source is read once, front
/// to back, through [`PackageSet::open`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum FileSource {
    /// A file in a RAW dump folder.
    Raw(PathBuf),
    /// A file stored in the set's NUP.
    Nup(FileId),
    /// A file record of the set's NX archive.
    Nx(NxFileRef),
    /// `size` bytes at `offset` in section storage `storage` of the set's
    /// [`Archive::Sections`].
    Section {
        storage: usize,
        offset: u64,
        size: u64,
    },
}

impl FileSource {
    /// Where the bytes sit in a section storage, so writers can read a
    /// storage front to back, which a solid NCZ needs.
    pub fn position(&self) -> Option<(usize, u64)> {
        match *self {
            Self::Section {
                storage, offset, ..
            } => Some((storage, offset)),
            _ => None,
        }
    }
}

/// One package: a program tree of a base or update, or an add-on tree.
#[derive(Debug, Clone)]
pub(crate) struct Package {
    pub kind: PackageKind,
    /// An update stored without its base.
    pub standalone: bool,
    /// Program ID of a base or update (the application ID when no NPDM
    /// names it), add-on ID of an add-on.
    pub title_id: u64,
    /// 0 for the main program, N for program N (1..=15) of a Switch 2
    /// Edition, which shares the kind and version of its main program.
    pub program: u8,
    pub version: u32,
    /// Every node of the tree; files carry their source.
    pub tree: Vec<(TreeNode, Option<FileSource>)>,
    pub meta: Metadata,
}

/// Metadata kept beside a package tree.
#[derive(Debug, Clone, Default)]
pub(crate) struct Metadata {
    pub npdm: Option<Arc<[u8]>>,
    pub build_id: Option<[u8; 32]>,
    pub nacp: Option<Arc<[u8]>>,
    pub display_version: Option<String>,
    pub name: Option<String>,
    pub publisher: Option<String>,
    /// Default-language icon.
    pub icon: Option<Arc<[u8]>>,
    pub localized: Vec<Localized>,
}

/// Lowercase BCP 47 tag, title, icon.
pub(crate) type Localized = (String, Option<String>, Option<Arc<[u8]>>);

/// What one package set may resolve: tree nodes and path bytes per
/// package and in all, nodes walked but not kept, metadata bytes counted
/// per use, so packages sharing a tree or a blob still pay for every copy
/// they make, and filesystem table bytes read.
pub(crate) struct Budget {
    nodes: u64,
    path_bytes: u64,
    meta_bytes: u64,
    table_bytes: u64,
    max_package_nodes: u64,
    max_package_path_bytes: u64,
    max_nodes: u64,
    max_path_bytes: u64,
    max_meta_bytes: u64,
    max_table_bytes: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            nodes: 0,
            path_bytes: 0,
            meta_bytes: 0,
            table_bytes: 0,
            max_package_nodes: SNAPSHOT_NODES_BUDGET as u64,
            max_package_path_bytes: SNAPSHOT_PATH_BUDGET,
            max_nodes: TOTAL_NODES_BUDGET,
            max_path_bytes: TOTAL_PATH_BUDGET,
            max_meta_bytes: META_BUDGET,
            max_table_bytes: TABLE_BUDGET,
        }
    }
}

impl Budget {
    #[cfg(test)]
    pub fn limited(package_nodes: u64, nodes: u64, meta_bytes: u64, table_bytes: u64) -> Self {
        Self {
            max_package_nodes: package_nodes,
            max_nodes: nodes,
            max_meta_bytes: meta_bytes,
            max_table_bytes: table_bytes,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn table_bytes(&self) -> u64 {
        self.table_bytes
    }

    /// Charges one resolved package tree.
    ///
    /// # Errors
    ///
    /// When the tree or the set passes its node or path byte limit.
    pub fn tree(&mut self, tree: &[(TreeNode, Option<FileSource>)]) -> NxResult<()> {
        let nodes = tree.len() as u64;
        let path_bytes = tree
            .iter()
            .map(|(n, _)| n.path.len() as u64)
            .fold(0, u64::saturating_add);
        if nodes > self.max_package_nodes || path_bytes > self.max_package_path_bytes {
            return Err(limit(format!(
                "a package resolves to more than {} tree nodes or {} path bytes",
                self.max_package_nodes, self.max_package_path_bytes
            )));
        }
        self.visit(nodes)?;
        self.path_bytes = self.path_bytes.saturating_add(path_bytes);
        if self.path_bytes > self.max_path_bytes {
            return Err(limit(format!(
                "the packages resolve to more than {} path bytes",
                self.max_path_bytes
            )));
        }
        Ok(())
    }

    /// Charges `n` tree nodes walked but not kept.
    ///
    /// # Errors
    ///
    /// When the set passes its node limit.
    pub fn visit(&mut self, n: u64) -> NxResult<()> {
        self.nodes = self.nodes.saturating_add(n);
        if self.nodes > self.max_nodes {
            return Err(limit(format!(
                "the packages resolve to more than {} tree nodes",
                self.max_nodes
            )));
        }
        Ok(())
    }

    /// Charges `n` filesystem table bytes, before they are read.
    ///
    /// # Errors
    ///
    /// When the set passes its table byte limit.
    pub fn tables(&mut self, n: u64) -> NxResult<()> {
        self.table_bytes = self.table_bytes.saturating_add(n);
        if self.table_bytes > self.max_table_bytes {
            return Err(limit(format!(
                "the packages' filesystems declare more than {} table bytes",
                self.max_table_bytes
            )));
        }
        Ok(())
    }

    /// Charges one use of an `n` byte metadata blob.
    ///
    /// # Errors
    ///
    /// When the set passes its metadata limit.
    pub fn meta(&mut self, n: u64) -> NxResult<()> {
        self.meta_bytes = self.meta_bytes.saturating_add(n);
        if self.meta_bytes > self.max_meta_bytes {
            return Err(limit(format!(
                "the packages hold more than {} metadata bytes",
                self.max_meta_bytes
            )));
        }
        Ok(())
    }
}

fn limit(msg: String) -> NxError {
    io::Error::new(io::ErrorKind::InvalidData, msg).into()
}

/// The archive a set's [`FileSource::Nup`] and [`FileSource::Nx`] files
/// are read from.
pub(crate) enum Archive {
    Nup(NupReader),
    Nx(NxReader),
    /// The ExeFS and RomFS storages of Switch 1 NCAs, from containers or a
    /// native NX archive.
    Sections(Vec<Box<dyn NcaInput>>),
}

/// Every package of one application.
pub(crate) struct PackageSet {
    /// Platform the content shows, `None` without evidence.
    pub platform: Option<Platform>,
    /// Program ID of the base (or of the first update without a base); 0
    /// when no NPDM names it.
    pub application_id: u64,
    /// Bases and updates first, each followed by its Edition programs, then
    /// add-ons.
    pub packages: Vec<Package>,
    pub archive: Option<Archive>,
}

impl PackageSet {
    /// Opens the bytes of a tree file.
    ///
    /// # Errors
    ///
    /// I/O errors and archive decoder setup errors.
    pub fn open(&self, src: &FileSource) -> NxResult<Box<dyn Read + Send + '_>> {
        Ok(match (src, &self.archive) {
            (FileSource::Raw(path), _) => Box::new(File::open(path)?),
            (FileSource::Nup(id), Some(Archive::Nup(nup))) => nup.open_file(*id)?,
            (FileSource::Nx(f), Some(Archive::Nx(nx))) => nx.open_file(*f)?,
            (
                &FileSource::Section {
                    storage,
                    offset,
                    size,
                },
                Some(Archive::Sections(storages)),
            ) => Box::new(InputReader::new(&*storages[storage], offset, size)),
            _ => unreachable!("file sources come from the set's own archive"),
        })
    }

    /// Sum of every tree file size. Sizes come from the input, so the sum
    /// saturates and an absurd total fails the space check.
    pub fn logical_size(&self) -> u64 {
        self.packages
            .iter()
            .flat_map(|p| &p.tree)
            .filter_map(|(node, _)| node.size)
            .fold(0, u64::saturating_add)
    }
}

/// Reads past the declared end of a tree file's source: archive readers
/// check the file hash there, and a RAW file that grew since the scan
/// fails instead of being cut short.
pub(crate) fn expect_end(src: &mut dyn Read, path: &str) -> NxResult<()> {
    if src.read(&mut [0u8; 1])? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{path} is longer than when it was listed"),
        )
        .into());
    }
    Ok(())
}

/// The platform NPDMs show: Switch 2 when any does (a Switch 2 upgrade
/// of a Switch 1 base included), else Switch 1 when any does.
pub(crate) fn npdm_platform<'a>(npdms: impl Iterator<Item = &'a Npdm>) -> Option<Platform> {
    let found: Vec<Platform> = npdms.filter_map(Npdm::platform).collect();
    [Platform::Switch2, Platform::Switch1]
        .into_iter()
        .find(|p| found.contains(p))
}

/// The platform to pack as: the `family` asked for, refused when the
/// content shows the other one.
///
/// # Errors
///
/// [`NxError::WrongPlatform`] when `evidence` is the other platform.
pub(crate) fn check_family(evidence: Option<Platform>, family: Platform) -> NxResult<Platform> {
    match evidence {
        Some(found) if found != family => Err(NxError::WrongPlatform { found }),
        _ => Ok(family),
    }
}

impl Metadata {
    /// Fills the display fields still unset from the NACP: name and
    /// publisher of the first populated language, display version, and a
    /// localized title per language. The default icon becomes the first
    /// populated language's icon, else the first localized one.
    pub fn fill_from_nacp(&mut self) {
        let nacp = self.nacp.as_deref().and_then(|b| Nacp::parse(b).ok());
        if let Some(nacp) = &nacp {
            let first = nacp.titles.first();
            let some = |s: &str| (!s.is_empty()).then(|| s.to_owned());
            self.name = self
                .name
                .take()
                .or_else(|| first.and_then(|t| some(&t.name)));
            self.publisher = self
                .publisher
                .take()
                .or_else(|| first.and_then(|t| some(&t.publisher)));
            self.display_version = self
                .display_version
                .take()
                .or_else(|| some(&nacp.display_version));
            for title in &nacp.titles {
                let tag = title.language.tag();
                match self.localized.iter_mut().find(|(t, ..)| t == tag) {
                    Some((_, name, _)) => *name = name.take().or_else(|| some(&title.name)),
                    None if !title.name.is_empty() => {
                        self.localized
                            .push((tag.to_owned(), Some(title.name.clone()), None))
                    }
                    None => {}
                }
            }
        }
        if self.icon.is_none() {
            let first_tag = nacp
                .as_ref()
                .and_then(|n| n.titles.first())
                .map(|t| t.language.tag());
            self.icon = first_tag
                .and_then(|tag| self.localized.iter().find(|(t, ..)| t == tag))
                .or_else(|| self.localized.iter().find(|(.., icon)| icon.is_some()))
                .and_then(|(.., icon)| icon.clone());
        }
    }

    /// Whether this package names its application (title, icon or NACP).
    pub fn has_display(&self) -> bool {
        self.nacp.is_some()
            || self.name.is_some()
            || self.publisher.is_some()
            || self.icon.is_some()
            || !self.localized.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nintendo::nx::models::npdm::tests::npdm;

    fn parsed(magic: usize, id: u64) -> Npdm {
        Npdm::parse(&npdm(magic, id)).unwrap()
    }

    #[test]
    fn switch_2_evidence_wins_over_switch_1() {
        let s1 = parsed(0x200, 0x0100_0000_0000_0000);
        let s2 = parsed(0x300, 0x0400_0000_0000_0000);
        let unknown = parsed(0x300, 0x0100_0000_0000_0000);

        assert_eq!(npdm_platform([s1, s2].iter()), Some(Platform::Switch2));
        assert_eq!(npdm_platform([s1, unknown].iter()), Some(Platform::Switch1));
        assert_eq!(npdm_platform([unknown].iter()), None);
    }

    #[test]
    fn family_decides_without_evidence_and_refuses_the_other_platform() {
        assert_eq!(
            check_family(None, Platform::Switch2).unwrap(),
            Platform::Switch2
        );
        assert!(matches!(
            check_family(Some(Platform::Switch2), Platform::Switch1),
            Err(NxError::WrongPlatform {
                found: Platform::Switch2
            })
        ));
    }

    fn files(n: usize) -> Vec<(TreeNode, Option<FileSource>)> {
        (0..n)
            .map(|i| {
                let path = format!("f{i}");
                (
                    TreeNode {
                        path,
                        size: Some(0),
                    },
                    None,
                )
            })
            .collect()
    }

    #[test]
    fn budget_caps_each_package_the_set_and_metadata_per_use() {
        let mut budget = Budget::limited(3, 5, 10, 10);
        assert!(budget.tree(&files(4)).is_err());
        budget.tree(&files(3)).unwrap();
        budget.visit(2).unwrap();
        assert!(budget.visit(1).is_err());

        let mut budget = Budget::limited(3, 5, 10, 10);
        budget.meta(6).unwrap();
        assert!(budget.meta(6).is_err());
        budget.tables(6).unwrap();
        assert!(budget.tables(6).is_err());

        let mut budget = Budget::default();
        assert!(budget.visit(u64::MAX).is_err());
        assert!(budget.visit(u64::MAX).is_err());
        assert!(budget.meta(u64::MAX).is_err());
        assert!(budget.meta(u64::MAX).is_err());
        assert!(budget.tables(u64::MAX).is_err());
        assert!(budget.tables(u64::MAX).is_err());
    }

    #[test]
    fn nacp_fills_names_version_and_default_icon() {
        let mut nacp = vec![0u8; 0x4000];
        // Japanese slot only: index 2.
        nacp[2 * 0x300..2 * 0x300 + 4].copy_from_slice(b"Game");
        nacp[2 * 0x300 + 0x200..2 * 0x300 + 0x203].copy_from_slice(b"Pub");
        nacp[0x3060..0x3065].copy_from_slice(b"1.2.3");
        let mut meta = Metadata {
            nacp: Some(nacp.into()),
            localized: vec![
                ("en-us".into(), None, Some(Arc::from(&b"us"[..]))),
                ("ja".into(), None, Some(Arc::from(&b"ja"[..]))),
            ],
            ..Metadata::default()
        };

        meta.fill_from_nacp();

        assert_eq!(meta.name.as_deref(), Some("Game"));
        assert_eq!(meta.publisher.as_deref(), Some("Pub"));
        assert_eq!(meta.display_version.as_deref(), Some("1.2.3"));
        assert_eq!(meta.icon.as_deref(), Some(&b"ja"[..]));
        let ja = meta.localized[1].2.as_ref().unwrap();
        assert!(Arc::ptr_eq(meta.icon.as_ref().unwrap(), ja));
        assert_eq!(meta.localized[1].1.as_deref(), Some("Game"));
        assert_eq!(meta.localized[0].1, None);
    }
}
