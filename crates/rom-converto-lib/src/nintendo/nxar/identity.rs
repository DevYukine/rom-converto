//! Canonical snapshot identity (spec section 12): SHA-256 over the
//! executable scope and every node of the tree, sorted by full path bytes.

use sha2::{Digest as _, Sha256};

/// The non-tree inputs of a snapshot identity.
pub(crate) struct IdentityScope {
    pub platform: u8,
    pub app: u64,
    /// Program ID, or `u64::MAX` for DLC without a program.
    pub program: u64,
    pub kind: u8,
    pub version: u32,
    /// The stored `content_id` bytes (add-on ID included).
    pub content_id: [u8; 16],
}

/// Size and SHA-256 of a file node; `None` for a directory.
pub(crate) type NodeFile = Option<(u64, [u8; 32])>;

/// One non-root node: its `/`-joined path and what [`NodeFile`] says.
pub(crate) type IdentityNode<'a> = (&'a [u8], NodeFile);

/// Hashes a snapshot. `nodes` excludes the root, which the identity always
/// starts with; they are sorted here by full path bytes, so `a-b` comes
/// before `a/x`.
pub(crate) fn snapshot_identity(scope: &IdentityScope, nodes: &mut [IdentityNode<'_>]) -> [u8; 32] {
    nodes.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut h = Sha256::new();
    h.update(b"NX-SNAPSHOT-ID\0");
    h.update(3u16.to_le_bytes());
    h.update([scope.platform]);
    h.update(scope.app.to_le_bytes());
    h.update(scope.program.to_le_bytes());
    h.update([scope.kind]);
    h.update(scope.version.to_le_bytes());
    h.update(scope.content_id);
    // Node counts are bounded by the Manifest entry limit, far below u32::MAX.
    h.update((nodes.len() as u32 + 1).to_le_bytes());
    h.update([1u8]);
    h.update(0u32.to_le_bytes());
    for (path, file) in nodes.iter() {
        h.update([if file.is_some() { 2u8 } else { 1 }]);
        h.update((path.len() as u32).to_le_bytes());
        h.update(path);
        if let Some((size, sha)) = file {
            h.update(size.to_le_bytes());
            h.update(sha);
        }
    }
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tree of the spec's `nested_vfs` conformance fixture, whose
    /// published identity is the expected value.
    #[test]
    fn matches_nested_vfs_fixture() {
        let scope = IdentityScope {
            platform: 1,
            app: 0x0100_0000_0000_0001,
            program: 0x0100_0000_0000_0001,
            kind: 0,
            version: 0,
            content_id: [0; 16],
        };
        let mut nodes: Vec<IdentityNode<'_>> = vec![
            (b"root.txt", Some((4, Sha256::digest(b"root").into()))),
            (
                b"folder/child.bin",
                Some((12, Sha256::digest(b"nested child").into())),
            ),
            (b"folder", None),
        ];
        assert_eq!(
            hex::encode(snapshot_identity(&scope, &mut nodes)),
            "79de47fec6e04397085e6f91ed3fb28bdba35f586ff5ebbfd323cf32d3be6946"
        );
    }

    #[test]
    fn sorts_by_full_path_bytes() {
        let scope = IdentityScope {
            platform: 2,
            app: 1,
            program: u64::MAX,
            kind: 2,
            version: 0,
            content_id: [0; 16],
        };
        let mut a: Vec<IdentityNode<'_>> = vec![(b"a", None), (b"a/x", None), (b"a-b", None)];
        let mut b: Vec<IdentityNode<'_>> = vec![(b"a-b", None), (b"a", None), (b"a/x", None)];
        assert_eq!(
            snapshot_identity(&scope, &mut a),
            snapshot_identity(&scope, &mut b)
        );
        assert_eq!(a[1].0, b"a-b");
    }
}
