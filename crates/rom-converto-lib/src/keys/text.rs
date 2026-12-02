//! Parser for the `name = value` key file format.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

use crate::keys::KeysError;

/// One `name = value` entry of a key file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyLine {
    /// Entry name, ASCII-lowercased.
    pub name: String,
    /// Entry value, trimmed.
    pub value: String,
    /// 1-based line number.
    pub line: usize,
}

/// Parses `text`, the contents of the key file `path`, into its entries.
///
/// Blank lines and lines starting with `#`, `;`, `[` or `:` are skipped, and
/// a `#` anywhere starts a comment. Names compare case-insensitively and a
/// later duplicate replaces the earlier entry.
///
/// # Errors
///
/// [`KeysError::Syntax`] for a line without `=` or with an empty name.
pub fn parse_key_file(path: &Path, text: &str) -> Result<Vec<KeyLine>, KeysError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines: Vec<KeyLine> = Vec::new();
    let mut index = HashMap::new();
    for (number, raw) in text.lines().enumerate() {
        let line = number + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with(['#', ';', '[', ':']) {
            continue;
        }
        let content = trimmed
            .split_once('#')
            .map_or(trimmed, |(before, _)| before);
        let syntax = || KeysError::Syntax {
            path: path.to_path_buf(),
            line,
        };
        let (name, value) = content.split_once('=').ok_or_else(syntax)?;
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() {
            return Err(syntax());
        }
        let entry = KeyLine {
            name: name.clone(),
            value: value.trim().to_owned(),
            line,
        };
        match index.entry(name) {
            Entry::Occupied(slot) => lines[*slot.get()] = entry,
            Entry::Vacant(slot) => {
                slot.insert(lines.len());
                lines.push(entry);
            }
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeysError;
    use std::path::Path;

    fn parse(text: &str) -> Result<Vec<KeyLine>, KeysError> {
        parse_key_file(Path::new("test.keys"), text)
    }

    fn triples(lines: &[KeyLine]) -> Vec<(&str, &str, usize)> {
        lines
            .iter()
            .map(|l| (l.name.as_str(), l.value.as_str(), l.line))
            .collect()
    }

    #[test]
    fn lowercases_names_trims_values_and_numbers_lines() {
        let lines = parse("Wii_Common_Key = 0A0B\n  second=  value with spaces  \n").unwrap();

        assert_eq!(
            triples(&lines),
            vec![
                ("wii_common_key", "0A0B", 1),
                ("second", "value with spaces", 2)
            ]
        );
    }

    #[test]
    fn handles_crlf_and_leading_bom() {
        let lines = parse("\u{feff}a = 1\r\nb = 2\r\n").unwrap();

        assert_eq!(triples(&lines), vec![("a", "1", 1), ("b", "2", 2)]);
    }

    #[test]
    fn skips_blank_comment_and_section_lines_but_counts_them() {
        let lines = parse("\n# comment\n; comment\n[section]\n:AES\n   \nkey = v\n").unwrap();

        assert_eq!(triples(&lines), vec![("key", "v", 7)]);
    }

    #[test]
    fn strips_inline_comment() {
        let lines = parse("key = value  # note\nother = 2#x\n").unwrap();

        assert_eq!(
            triples(&lines),
            vec![("key", "value", 1), ("other", "2", 2)]
        );
    }

    #[test]
    fn splits_at_first_equals() {
        let lines = parse("key = a=b\n").unwrap();

        assert_eq!(triples(&lines), vec![("key", "a=b", 1)]);
    }

    #[test]
    fn line_without_equals_is_syntax_error_with_line() {
        let err = parse("a = 1\n\nbogus line\n").unwrap_err();

        assert!(matches!(err, KeysError::Syntax { line: 3, .. }));
    }

    #[test]
    fn empty_name_is_syntax_error() {
        let err = parse("a = 1\n  = 5\n").unwrap_err();

        assert!(matches!(err, KeysError::Syntax { line: 2, .. }));
    }
}
