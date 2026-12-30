//! Case folding of names and paths with the x1z-upcase-1 table, and the path
//! index of a container, which is a hash table over the folded paths.

use std::sync::LazyLock;

use twox_hash::XxHash3_64;

use super::casefold_table::RUNS;
use super::error::{X1zResult, corrupt};
use crate::util::bytes::u32_le;

/// The fold of every UTF-16 code unit.
static TABLE: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let mut table: Vec<u16> = (0..=u16::MAX).collect();
    for &(first, last, step, delta) in RUNS {
        for unit in (first..=last).step_by(usize::from(step)) {
            table[usize::from(unit)] = (i32::from(unit) + delta) as u16;
        }
    }
    table
});

/// Folds a name or path. Names that fold equal are the same entry.
pub(super) fn fold(name: &str) -> Vec<u16> {
    name.encode_utf16()
        .map(|unit| TABLE[usize::from(unit)])
        .collect()
}

/// The index hash of a folded path.
pub(super) fn path_hash(folded: &[u16]) -> u64 {
    XxHash3_64::oneshot(&utf16_bytes(folded))
}

/// The little-endian bytes of UTF-16 code units.
pub(super) fn utf16_bytes(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// Builds the INDEX section from the path hashes of nodes 1, 2, and so on.
pub(super) fn build_index(hashes: &[u64]) -> Vec<u8> {
    let count = (hashes.len() * 2).next_power_of_two();
    let mask = count - 1;
    let mut buckets = vec![(0u32, 0u32); count];
    for (i, &hash) in hashes.iter().enumerate() {
        let mut at = hash as usize & mask;
        while buckets[at].1 != 0 {
            at = (at + 1) & mask;
        }
        buckets[at] = ((hash >> 32) as u32, i as u32 + 2);
    }
    let mut out = Vec::with_capacity(8 + count * 8);
    out.extend_from_slice(&(count as u64).to_le_bytes());
    for (tag, node_plus_1) in buckets {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&node_plus_1.to_le_bytes());
    }
    out
}

/// Checks that a lookup in `index` finds each of the `nodes` nodes except the
/// root: every node is listed once, under the tag of its path, with no empty
/// bucket between its start bucket and its place.
///
/// # Errors
///
/// Fails with the first bucket or node that breaks this.
pub(super) fn check_index(
    index: &[u8],
    nodes: usize,
    hash_of: impl Fn(u32) -> u64,
) -> X1zResult<()> {
    let buckets = index.get(8..).unwrap_or_default().as_chunks::<8>().0;
    let count = buckets.len();
    if !count.is_power_of_two()
        || index.len() != 8 + count * 8
        || u32_le(index, 0) as usize != count
        || count < 2 * (nodes - 1)
    {
        return Err(corrupt("the path index has a wrong size"));
    }
    let mask = count - 1;
    let node_plus_1 = |at: usize| u32_le(&buckets[at], 4) as usize;
    // Starting after an empty bucket makes `run` right from the first step.
    let start = (0..count)
        .find(|&at| node_plus_1(at) == 0)
        .ok_or_else(|| corrupt("the path index is full"))?;
    let mut run = 0;
    let mut seen = vec![false; nodes];
    seen[0] = true;
    for at in (start + 1..start + count).map(|at| at & mask) {
        let Some(node) = node_plus_1(at).checked_sub(1) else {
            run = 0;
            continue;
        };
        if seen.get(node) != Some(&false) {
            return Err(corrupt("the path index lists a wrong node"));
        }
        seen[node] = true;
        let hash = hash_of(node as u32);
        let distance = at.wrapping_sub(hash as usize) & mask;
        if u32_le(&buckets[at], 0) != (hash >> 32) as u32 || distance > run {
            return Err(corrupt("the path index has an entry in the wrong place"));
        }
        run += 1;
    }
    if seen.contains(&false) {
        return Err(corrupt("the path index misses a node"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_matches_the_published_checksum() {
        let mapped = (0..=u16::MAX)
            .filter(|&unit| TABLE[usize::from(unit)] != unit)
            .count();
        assert_eq!(mapped, 1163);
        let fnv = utf16_bytes(&TABLE)
            .iter()
            .fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            });
        assert_eq!(fnv, 0xbe6a_33e0_7511_1552);
    }

    #[test]
    fn folding_uppercases_only_round_trip_mappings() {
        assert_eq!(fold("Straße é.txt"), fold("STRAßE É.TXT"));
        for name in ["µ", "ı", "ſ", "ς", "ß", "\u{1f600}"] {
            assert_eq!(fold(name), name.encode_utf16().collect::<Vec<_>>());
        }
    }

    fn hashes(count: u64) -> Vec<u64> {
        // The low bits collide on purpose, so probing has to wrap around.
        (0..count).map(|i| (i << 32) | (i % 3 + 13)).collect()
    }

    #[test]
    fn a_built_index_finds_every_node() {
        for count in [0, 1, 5, 8, 100] {
            let hashes = hashes(count);
            let index = build_index(&hashes);
            check_index(&index, hashes.len() + 1, |node| hashes[node as usize - 1]).unwrap();
        }
    }

    #[test]
    fn a_misplaced_missing_or_repeated_entry_is_refused() {
        let hashes = hashes(5);
        let check = |index: &[u8]| check_index(index, 6, |node| hashes[node as usize - 1]);
        let index = build_index(&hashes);
        let full: Vec<usize> = (0..16)
            .map(|bucket| 8 + bucket * 8)
            .filter(|&at| u32_le(&index, at + 4) != 0)
            .collect();
        let empty = (0..16)
            .map(|bucket| 8 + bucket * 8)
            .rfind(|&at| u32_le(&index, at + 4) == 0)
            .unwrap();

        let mut wrong_tag = index.clone();
        wrong_tag[full[0]] ^= 1;
        assert!(check(&wrong_tag).is_err());

        let mut moved = index.clone();
        moved.copy_within(full[0]..full[0] + 8, empty);
        moved[full[0]..full[0] + 8].fill(0);
        assert!(check(&moved).is_err());

        let mut missing = index.clone();
        missing[full[4]..full[4] + 8].fill(0);
        assert!(check(&missing).is_err());

        let mut repeated = index.clone();
        repeated.copy_within(full[0]..full[0] + 8, full[1]);
        assert!(check(&repeated).is_err());

        assert!(check(&index[..index.len() - 8]).is_err());
        assert!(check(&index[..4]).is_err());
    }
}
