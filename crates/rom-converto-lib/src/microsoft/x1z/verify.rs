//! Checks a whole `.x1z` container: every section, block, file, the path
//! index, and the content id.

use std::io;
use std::sync::atomic::AtomicU64;

use super::casefold::{check_index, fold, path_hash};
use super::error::{X1zResult, corrupt};
use super::format::{SectionType, meta_records};
use super::reader::Package;
use crate::util::CancelToken;

/// What a successful verify run covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X1zVerifyResult {
    pub files: u64,
    /// Compressed blocks in the container. Repeated data shares a block.
    pub blocks: u64,
    /// The size of all files together.
    pub logical_bytes: u64,
    /// Lowercase hex of the id that equal file trees share.
    pub content_id: String,
}

/// Checks everything [`Package::open`] has not checked yet.
pub(super) fn verify_blocking(
    package: &Package,
    bytes_done: &AtomicU64,
    cancel: &CancelToken,
) -> X1zResult<X1zVerifyResult> {
    let container = &package.container;
    let tree = &package.tree;
    // Opening the package read and checked the other sections it needs.
    const LOADED: [SectionType; 6] = [
        SectionType::Nodes,
        SectionType::Strings,
        SectionType::Extents,
        SectionType::Blocks,
        SectionType::FileHash,
        SectionType::RawCheck,
    ];
    for section in &container.header.sections {
        if LOADED.iter().any(|&ty| ty as u32 == section.ty) {
            continue;
        }
        let data = container.read_section(section)?;
        if section.ty == SectionType::Index as u32 {
            check_index(&data, tree.nodes.len(), |node| {
                path_hash(&fold(&tree.path(node)))
            })?;
        } else if section.ty == SectionType::Meta as u32 {
            meta_records(&data)?;
        }
    }
    package.read_files(bytes_done, cancel, |_| Ok(io::sink()), |_, _| Ok(()))?;
    if tree.content_id(&package.hashes) != container.header.content_id {
        return Err(corrupt("the content id does not match the files"));
    }
    Ok(X1zVerifyResult {
        files: tree.files.len() as u64,
        blocks: package.blocks.len() as u64,
        logical_bytes: package.logical_bytes,
        content_id: hex::encode(container.header.content_id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::x1z::error::X1zError;
    use crate::microsoft::x1z::format::hash128;
    use crate::microsoft::x1z::test_fixtures::{
        Parts, base_dump, file_of, packed, patch_headers, tree_of, verify_bytes,
    };

    #[test]
    fn a_packed_dump_verifies_with_its_totals() {
        let dir = tempfile::tempdir().unwrap();
        let dump = base_dump(dir.path());
        let result = verify_bytes(&packed(&dump).unwrap()).unwrap();
        let files: Vec<_> = tree_of(&dump).into_values().flatten().collect();
        assert_eq!(result.files, files.len() as u64);
        assert_eq!(
            result.logical_bytes,
            files.iter().map(|data| data.len() as u64).sum::<u64>()
        );
        assert_eq!(result.content_id.len(), 64);
    }

    #[test]
    fn a_flipped_byte_anywhere_in_the_contents_fails() {
        let good = Parts::sample().build();
        let package = Package::open(file_of(&good)).unwrap();
        let sections = &package.container.header.sections;
        let mut used: Vec<_> = sections
            .iter()
            .map(|section| section.offset..section.offset + section.stored_size)
            .collect();
        used.extend(
            package
                .blocks
                .iter()
                .map(|block| block.offset..block.offset + u64::from(block.stored_size)),
        );
        let raw = &package.extents[1];
        used.push(raw.b..raw.b + raw.length);
        for range in used {
            for at in range.step_by(131) {
                let mut damaged = good.clone();
                damaged[at as usize] ^= 0x04;
                assert!(verify_bytes(&damaged).is_err(), "byte {at}");
            }
        }
    }

    #[test]
    fn a_wrong_content_id_or_index_fails() {
        let mut container = Parts::sample().build();
        patch_headers(&mut container, |header| header[40] ^= 1);
        assert!(matches!(
            verify_bytes(&container),
            Err(X1zError::Corrupt(_))
        ));

        // An index that passes its hash but has a wrong tag.
        let mut container = Parts::sample().build();
        let package = Package::open(file_of(&container)).unwrap();
        let index = &package.container.header.sections[2];
        assert_eq!(index.ty, SectionType::Index as u32);
        let range = index.offset as usize..(index.offset + index.size) as usize;
        let listed = container[range.clone()]
            .chunks(8)
            .skip(1)
            .position(|bucket| bucket[4..] != [0; 4])
            .unwrap();
        container[range.start + 8 + listed * 8] ^= 1;
        let hash = hash128(&container[range]);
        patch_headers(&mut container, |header| {
            header[584 + 2 * 48 + 32..][..16].copy_from_slice(&hash)
        });
        assert!(matches!(
            verify_bytes(&container),
            Err(X1zError::Corrupt(_))
        ));
    }

    #[test]
    fn a_cancelled_verify_stops() {
        let package = Package::open(file_of(&Parts::sample().build())).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let result = verify_blocking(&package, &AtomicU64::new(0), &cancel);
        assert!(matches!(result, Err(X1zError::Cancelled(_))));
    }
}
