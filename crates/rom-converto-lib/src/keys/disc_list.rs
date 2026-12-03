//! Parser and matcher for disc key lists and single disc key files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::keys::KeysError;
use crate::keys::search::read_capped;

/// Most keys one file contributes. Every candidate costs a check against the
/// disc, and redump's whole PS3 set is about 5k discs.
pub(crate) const MAX_FILE_KEYS: usize = 1 << 16;

/// Skipped line numbers a warning names besides their count.
const NAMED_SKIPPED_LINES: usize = 5;

/// One disc key read from a disc key list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscKeyEntry {
    /// Text before the `=`, such as a title id or a game name.
    pub label: Option<String>,
    /// The disc key.
    pub key: [u8; 16],
    /// 1-based line number.
    pub line: usize,
}

/// The disc keys of a disc key list or a single disc key file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscKeyList {
    /// Entries in file order.
    pub entries: Vec<DiscKeyEntry>,
    /// 1-based numbers of lines that are neither comments nor entries.
    pub skipped_lines: Vec<usize>,
}

/// Parses a disc key list, a hex `.dkey` file or a raw 16-byte key file.
///
/// Exactly 16 bytes are one raw key. Anything else is read as text with one
/// `label = KEY` or `KEY` entry per line, where KEY is 32 hex digits with an
/// optional `0x` and may be followed by a `#` or `;` comment. Lines that are
/// neither comments nor entries land in [`DiscKeyList::skipped_lines`].
pub fn parse_disc_keys(bytes: &[u8]) -> DiscKeyList {
    if let Ok(key) = <[u8; 16]>::try_from(bytes) {
        return DiscKeyList {
            entries: vec![DiscKeyEntry {
                label: None,
                key,
                line: 1,
            }],
            skipped_lines: Vec::new(),
        };
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut list = DiscKeyList::default();
    for (number, raw) in text.lines().enumerate() {
        let line = number + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';']) {
            continue;
        }
        let (label, key) = match trimmed.split_once('=') {
            Some((label, key)) => (Some(label.trim()).filter(|l| !l.is_empty()), key),
            None => (None, trimmed),
        };
        match parse_key(key) {
            Some(key) => list.entries.push(DiscKeyEntry {
                label: label.map(str::to_owned),
                key,
                line,
            }),
            None => list.skipped_lines.push(line),
        }
    }
    list
}

/// Reads 32 hex digits with an optional `0x`, followed only by whitespace or
/// a `#` or `;` comment.
fn parse_key(text: &str) -> Option<[u8; 16]> {
    let text = text.trim_start();
    let text = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    let (digits, rest) = text.split_at_checked(32)?;
    let rest = rest.trim_start();
    if !rest.is_empty() && !rest.starts_with(['#', ';']) {
        return None;
    }
    let mut key = [0; 16];
    hex::decode_to_slice(digits, &mut key).ok()?;
    Some(key)
}

/// Lowercases ASCII, drops every `-` and trims, so `BLUS-30490` matches
/// `blus30490`.
fn normalize(label: &str) -> String {
    label
        .to_ascii_lowercase()
        .replace('-', "")
        .trim()
        .to_owned()
}

impl DiscKeyList {
    /// Returns the keys of the entries whose label matches one of `hints`, in
    /// file order, each key once.
    pub fn matching(&self, hints: &[&str]) -> Vec<[u8; 16]> {
        let hints: Vec<String> = hints.iter().map(|hint| normalize(hint)).collect();
        let mut seen = HashSet::new();
        self.entries
            .iter()
            .filter(|entry| {
                entry
                    .label
                    .as_deref()
                    .is_some_and(|label| hints.contains(&normalize(label)))
            })
            .map(|entry| entry.key)
            .filter(|key| seen.insert(*key))
            .collect()
    }

    /// Returns every key, the ones matching `hints` first (see
    /// [`DiscKeyList::matching`]), then the rest in file order, each key once.
    pub fn ordered(&self, hints: &[&str]) -> Vec<[u8; 16]> {
        let mut seen = HashSet::new();
        self.matching(hints)
            .into_iter()
            .chain(self.entries.iter().map(|entry| entry.key))
            .filter(|key| seen.insert(*key))
            .collect()
    }
}

/// Whether `name` matches one of `hints`, the way [`DiscKeyList::matching`]
/// compares labels.
pub(crate) fn names_disc(name: &str, hints: &[&str]) -> bool {
    let name = normalize(name);
    hints.iter().any(|hint| normalize(hint) == name)
}

/// The naming basis and archive of `disc`, the file read for `input`: `input`
/// itself, or for an archive `input`, its folder plus the name of `disc`.
pub(crate) fn disc_basis(input: &Path, disc: &Path) -> (PathBuf, Option<PathBuf>) {
    if input == disc {
        (input.to_path_buf(), None)
    } else {
        (
            input.with_file_name(disc.file_name().unwrap_or_default()),
            Some(input.to_path_buf()),
        )
    }
}

/// The file stem of `path` when it is UTF-8.
pub(crate) fn stem(path: &Path) -> Option<&str> {
    path.file_stem()?.to_str()
}

/// Parses the key file `path` holding `bytes`, keeping its first
/// [`MAX_FILE_KEYS`] keys. Warns once about the lines that hold no key and
/// once when keys are cut.
pub(crate) fn parse_key_file(path: &Path, bytes: &[u8]) -> DiscKeyList {
    let mut list = parse_disc_keys(bytes);
    if !list.skipped_lines.is_empty() {
        let first: Vec<String> = list
            .skipped_lines
            .iter()
            .take(NAMED_SKIPPED_LINES)
            .map(ToString::to_string)
            .collect();
        log::warn!(
            "{}: skipped {} line(s) without a disc key, first: {}",
            path.display(),
            list.skipped_lines.len(),
            first.join(", ")
        );
    }
    if list.entries.len() > MAX_FILE_KEYS {
        log::warn!(
            "{}: holds {} disc keys; only the first {MAX_FILE_KEYS} are tried",
            path.display(),
            list.entries.len()
        );
        list.entries.truncate(MAX_FILE_KEYS);
    }
    list
}

/// Reads a key file the search found. A missing file is skipped quietly,
/// an unreadable one with a warning.
pub(crate) fn read_searched(path: &Path) -> Option<DiscKeyList> {
    match read_capped(path) {
        Ok(bytes) => Some(parse_key_file(path, &bytes)),
        Err(KeysError::Missing(_)) => None,
        Err(err) => {
            log::warn!("{err}; skipped");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(byte: u8) -> String {
        format!("{byte:02X}").repeat(16)
    }

    fn parse(text: &str) -> DiscKeyList {
        parse_disc_keys(text.as_bytes())
    }

    fn labels(list: &DiscKeyList) -> Vec<Option<&str>> {
        list.entries.iter().map(|e| e.label.as_deref()).collect()
    }

    fn sample_list() -> DiscKeyList {
        parse(&format!(
            "BLUS30490 = {}\nOther Game = {}\n3D Dot Game Heroes (USA) = {}\n",
            hex(0x11),
            hex(0x22),
            hex(0x33)
        ))
    }

    #[test]
    fn sixteen_raw_bytes_is_one_unlabeled_entry() {
        let list = parse_disc_keys(&[0x11; 16]);

        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].label, None);
        assert_eq!(list.entries[0].key, [0x11; 16]);
        assert_eq!(list.entries[0].line, 1);
        assert!(list.skipped_lines.is_empty());
    }

    #[test]
    fn dkey_style_hex_with_crlf_is_one_entry() {
        let list = parse(&format!("{}\r\n", hex(0x11)));

        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].label, None);
        assert_eq!(list.entries[0].key, [0x11; 16]);
        assert!(list.skipped_lines.is_empty());
    }

    #[test]
    fn accepts_0x_prefix_and_lowercase_hex() {
        let list = parse(&format!(
            "0x{}\n0X{}\n{}\n",
            hex(0xAB),
            hex(0xCD),
            hex(0xEF).to_lowercase()
        ));

        let keys: Vec<_> = list.entries.iter().map(|e| e.key).collect();
        assert_eq!(keys, vec![[0xAB; 16], [0xCD; 16], [0xEF; 16]]);
        assert!(list.skipped_lines.is_empty());
    }

    #[test]
    fn parses_labeled_bare_and_commented_lines() {
        let list = parse(&format!(
            "# header\nBLUS30490 = {}\n3D Dot Game Heroes (USA) = {}  # note\n; other\n{}  ; note\n",
            hex(0x11),
            hex(0x22),
            hex(0x33)
        ));

        assert_eq!(
            labels(&list),
            vec![Some("BLUS30490"), Some("3D Dot Game Heroes (USA)"), None]
        );
        let keys: Vec<_> = list.entries.iter().map(|e| e.key).collect();
        assert_eq!(keys, vec![[0x11; 16], [0x22; 16], [0x33; 16]]);
        let lines: Vec<_> = list.entries.iter().map(|e| e.line).collect();
        assert_eq!(lines, vec![2, 3, 5]);
        assert!(list.skipped_lines.is_empty());
    }

    #[test]
    fn bad_lines_are_skipped_and_parsing_continues() {
        let list = parse(&format!(
            "A = {}\n{}\n{}\n{}\n{} trailing\nB = {}\n",
            hex(0x11),
            "1".repeat(31),
            "1".repeat(33),
            "zz".repeat(16),
            hex(0x22),
            hex(0x33)
        ));

        assert_eq!(list.skipped_lines, vec![2, 3, 4, 5]);
        assert_eq!(labels(&list), vec![Some("A"), Some("B")]);
        assert_eq!(list.entries[1].line, 6);
    }

    #[test]
    fn labeled_bad_key_is_skipped() {
        let list = parse(&format!("A = {}\nB = {}\n", "1".repeat(31), hex(0x22)));

        assert_eq!(list.skipped_lines, vec![1]);
        assert_eq!(labels(&list), vec![Some("B")]);
    }

    #[test]
    fn hash_before_equals_stays_in_label() {
        let list = parse(&format!("Game #1 (USA) = {}\n", hex(0x11)));

        assert_eq!(labels(&list), vec![Some("Game #1 (USA)")]);
        assert!(list.skipped_lines.is_empty());
    }

    #[test]
    fn matching_ignores_case_and_hyphens() {
        let list = sample_list();

        assert_eq!(list.matching(&["BLUS-30490"]), vec![[0x11; 16]]);
        assert_eq!(list.matching(&["blus30490"]), vec![[0x11; 16]]);
        assert_eq!(list.matching(&["BLUS30490"]), vec![[0x11; 16]]);
    }

    #[test]
    fn matching_redump_name_is_case_insensitive() {
        let list = sample_list();

        assert_eq!(
            list.matching(&["3d dot game heroes (usa)"]),
            vec![[0x33; 16]]
        );
        assert!(list.matching(&["unknown"]).is_empty());
    }

    #[test]
    fn matching_returns_each_key_once_in_file_order() {
        let list = parse(&format!(
            "A = {}\nB = {}\nC = {}\n",
            hex(0x11),
            hex(0x22),
            hex(0x11)
        ));

        assert_eq!(
            list.matching(&["C", "B", "A"]),
            vec![[0x11; 16], [0x22; 16]]
        );
    }

    #[test]
    fn ordered_puts_matches_first_then_file_order_without_repeats() {
        let list = parse(&format!(
            "A = {}\nB = {}\nC = {}\nD = {}\n",
            hex(0x11),
            hex(0x22),
            hex(0x11),
            hex(0x33)
        ));

        assert_eq!(
            list.ordered(&["D"]),
            vec![[0x33; 16], [0x11; 16], [0x22; 16]]
        );
        assert_eq!(
            list.ordered(&["C"]),
            vec![[0x11; 16], [0x22; 16], [0x33; 16]]
        );
        assert_eq!(list.ordered(&[]), vec![[0x11; 16], [0x22; 16], [0x33; 16]]);
    }

    #[test]
    fn a_key_file_contributes_at_most_max_file_keys() {
        let text: String = (0..=MAX_FILE_KEYS as u32)
            .map(|i| format!("{i:032X}\n"))
            .collect();

        let list = parse_key_file(Path::new("big.keys"), text.as_bytes());

        assert_eq!(list.entries.len(), MAX_FILE_KEYS);
        assert_eq!(list.entries[MAX_FILE_KEYS - 1].line, MAX_FILE_KEYS);
    }

    #[test]
    fn names_disc_compares_like_labels() {
        assert!(names_disc("blus-30490", &["Game", "BLUS30490"]));
        assert!(!names_disc("Other Game", &["Game", "BLUS30490"]));
    }
}
