//! Copying a cue or gdi set as a set (`no_compress`): every track lands
//! beside the sheet output under a name derived from it, and the sheet is
//! rewritten to name them, every other byte kept.

use super::plan::{Action, UnitPlan};
use crate::dat::units::DatUnit;
use crate::disc::cd::MAX_TRACKS;
use crate::util::OutputVerify;
use crate::util::hash::CRC32;
use crate::util::template::{MAX_COMPONENT_BYTES, sanitize_file_stem, truncate_bytes};
use anyhow::{Context, Result, bail};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// A sheet is a few KiB; a larger file is never read whole.
const MAX_SHEET_BYTES: u64 = 16 * 1024 * 1024;

const BOM: &[u8] = "\u{feff}".as_bytes();

/// The sheet and tracks of the cue or gdi set a copy or link plan places
/// as a set: a scanned set's own, or for a set staged out of an archive,
/// where its sheet and tracks would sit beside the archive. A CDN title is
/// grouped like a set under its TMD and never is one.
pub(super) fn copied_set<'a>(
    plan: &'a UnitPlan,
    unit: &'a DatUnit,
) -> Option<(&'a Path, &'a [PathBuf])> {
    if !matches!(plan.action, Action::Copy | Action::Link) {
        return None;
    }
    match (unit, &plan.member) {
        (DatUnit::CueSet { cue, bins }, _) if super::cdn::title_dir(unit).is_none() => {
            Some((cue, bins))
        }
        (_, Some(member)) if !member.tracks.is_empty() => Some((&member.basis, &member.tracks)),
        _ => None,
    }
}

/// The tracks the sheet staged at `sheet` names, in sheet order, resolved
/// beside `basis` (the sheet's place next to its archive) the way a scanned
/// set's are. Staging extracts tracks flat and picks them by file name, so
/// each must sit in the sheet's own folder under a name no other track
/// shares, and be staged as a regular file.
///
/// # Errors
/// Fails when the sheet cannot be read or parsed, names a track outside its
/// folder or one track twice, or a track was not staged as a regular file.
pub(super) async fn staged_tracks(sheet: &Path, basis: &Path) -> Result<Vec<PathBuf>> {
    let names: Vec<String> = if super::ext_of(sheet).eq_ignore_ascii_case("gdi") {
        crate::sega::katana::parse_gdi_index(sheet)?
            .tracks
            .into_iter()
            .map(|track| track.filename)
            .collect()
    } else {
        crate::disc::cue::CueParser::new(sheet)
            .parse()
            .await?
            .files
            .into_iter()
            .map(|file| file.filename)
            .collect()
    };
    let mut seen = HashSet::new();
    for name in &names {
        if !crate::util::is_safe_dirent_name(name) {
            bail!("the sheet names a track outside its folder or by an unsafe name: {name}");
        }
        if !seen.insert(name.to_lowercase()) {
            bail!("the sheet names the track {name} twice");
        }
        let meta = tokio::fs::metadata(sheet.with_file_name(name))
            .await
            .with_context(|| format!("the archive holds no track {name}"))?;
        if !meta.is_file() {
            bail!("the track {name} is not a regular file");
        }
    }
    let dir = basis.parent().unwrap_or(Path::new("."));
    Ok(names.iter().map(|name| dir.join(name)).collect())
}

/// Where each track of the set `plan` copies lands, in sheet order, when
/// its sheet lands at `sheet_output`: beside it, named after it. Empty when
/// the plan copies no set.
pub(super) fn track_outputs(plan: &UnitPlan, unit: &DatUnit, sheet_output: &Path) -> Vec<PathBuf> {
    let Some((sheet, tracks)) = copied_set(plan, unit) else {
        return Vec::new();
    };
    let dir = sheet_output.parent().unwrap_or(Path::new(""));
    track_names(sheet_output, sheet, tracks)
        .into_iter()
        .map(|name| dir.join(name))
        .collect()
}

/// The [`track_outputs`] a write would replace: all but a scanned track
/// already at its output, which is its own source in place. An archive's
/// tracks are staged, so none is ever in place.
pub(super) fn written_tracks(plan: &UnitPlan, unit: &DatUnit, sheet_output: &Path) -> Vec<PathBuf> {
    let outputs = track_outputs(plan, unit, sheet_output);
    match unit {
        DatUnit::CueSet { bins, .. } => outputs
            .into_iter()
            .zip(bins)
            .filter(|(output, bin)| !super::same_location(bin, output))
            .map(|(output, _)| output)
            .collect(),
        _ => outputs,
    }
}

/// Whether anything sits at `output` or at one of the [`written_tracks`]
/// beside it.
pub(super) fn output_exists(plan: &UnitPlan, unit: &DatUnit, output: &Path) -> bool {
    output.exists()
        || written_tracks(plan, unit, output)
            .iter()
            .any(|track| track.exists())
}

/// The track names for a set whose sheet is written as `sheet_output`. A
/// single track takes the new sheet stem; a track named after the old
/// sheet stem swaps it for the new one. Any other track, a name that is not
/// one safe file name as it is, and a name two tracks (or a track and the
/// sheet) would share is numbered by sheet order instead.
fn track_names(sheet_output: &Path, sheet: &Path, tracks: &[PathBuf]) -> Vec<String> {
    let stem = sheet_output
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let old_stem = sheet.file_stem().and_then(|stem| stem.to_str());
    let sheet_name = sheet_output
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let ext = |track: &Path| {
        track
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| format!(".{ext}"))
            .unwrap_or_default()
    };
    // The stem gives way to the suffix, so numbered names stay distinct
    // when the component limit cuts them. A cut stem can spell the sheet's
    // own name back (a stem ending in " (Track 1)" and a .cue track); one
    // byte less of it cannot.
    let numbered: Vec<String> = tracks
        .iter()
        .enumerate()
        .map(|(at, track)| {
            let suffix = format!(" (Track {}){}", at + 1, ext(track));
            let room = MAX_COMPONENT_BYTES.saturating_sub(suffix.len());
            let name =
                |room| sanitize_file_stem(&format!("{}{suffix}", truncate_bytes(&stem, room)));
            let full = name(room);
            if full.to_lowercase() == sheet_name {
                name(room.saturating_sub(1))
            } else {
                full
            }
        })
        .collect();
    let derived: Vec<Option<String>> = tracks
        .iter()
        .map(|track| {
            let name = if tracks.len() == 1 {
                format!("{stem}{}", ext(track))
            } else {
                let file = track.file_name()?.to_str()?;
                format!("{stem}{}", file.strip_prefix(old_stem?)?)
            };
            (!name.is_empty() && sanitize_file_stem(&name) == name).then_some(name)
        })
        .collect();
    // Numbered names differ by index, so a derived name is kept only when
    // nothing else takes it: no other derived name, the sheet, and no
    // other index's numbered name. Names differing only in case clash on a
    // case-insensitive volume.
    let numbered_at: HashMap<String, usize> = numbered
        .iter()
        .enumerate()
        .map(|(at, name)| (name.to_lowercase(), at))
        .collect();
    let mut derived_counts: HashMap<String, usize> = HashMap::new();
    for name in derived.iter().flatten() {
        *derived_counts.entry(name.to_lowercase()).or_default() += 1;
    }
    derived
        .into_iter()
        .zip(numbered)
        .enumerate()
        .map(|(at, (derived, numbered))| {
            derived
                .filter(|name| {
                    let name = name.to_lowercase();
                    derived_counts[&name] == 1
                        && name != sheet_name
                        && numbered_at.get(&name).is_none_or(|&other| other == at)
                })
                .unwrap_or(numbered)
        })
        .collect()
}

/// A copied set ready to place: its sheet's bytes, where each track's file
/// name sits in them, and the track files to copy.
pub(super) struct SheetSet<'a> {
    plan: &'a UnitPlan,
    unit: &'a DatUnit,
    /// The track files on disk, in sheet order: a scanned set's own, or an
    /// archive's staged beside its sheet.
    pub(super) tracks: Vec<PathBuf>,
    bytes: Vec<u8>,
    spans: Vec<Range<usize>>,
    gdi: bool,
    size: u64,
}

impl<'a> SheetSet<'a> {
    /// Reads the sheet of the set `plan` copies from `file`, the sheet
    /// itself or its extraction out of an archive; `None` when the plan
    /// copies no set.
    ///
    /// # Errors
    /// Fails when the sheet or a track is not a regular file, the sheet
    /// cannot be read, is too large to be a sheet, or no longer names the
    /// tracks planned from it.
    pub(super) async fn load(
        plan: &'a UnitPlan,
        unit: &'a DatUnit,
        file: &Path,
    ) -> Result<Option<Self>> {
        let Some((sheet, planned)) = copied_set(plan, unit) else {
            return Ok(None);
        };
        let tracks: Vec<PathBuf> = match &plan.member {
            Some(_) => planned
                .iter()
                .map(|track| file.with_file_name(track.file_name().unwrap_or_default()))
                .collect(),
            None => planned.to_vec(),
        };
        // Track paths come from the sheet: a link to a device or a FIFO
        // would never end a copy or a digest.
        let mut size = 0u64;
        for track in &tracks {
            let meta = tokio::fs::metadata(track)
                .await
                .with_context(|| format!("reading {}", track.display()))?;
            if !meta.is_file() {
                bail!("{} is not a regular file", track.display());
            }
            size = size.saturating_add(meta.len());
        }
        let read = || format!("reading {}", file.display());
        let meta = tokio::fs::metadata(file).await.with_context(read)?;
        if !meta.is_file() {
            bail!("{} is not a regular file", file.display());
        }
        if meta.len() > MAX_SHEET_BYTES {
            bail!("{} is too large to be a sheet", file.display());
        }
        let bytes = tokio::fs::read(file).await.with_context(read)?;
        let gdi = super::ext_of(sheet).eq_ignore_ascii_case("gdi");
        let spans = name_spans(&bytes, gdi)?;
        let dir = sheet.parent().unwrap_or(Path::new("."));
        let named = spans.len() == planned.len()
            && spans.iter().zip(planned).all(|(span, track)| {
                let name = if bytes[span.start] == b'"' {
                    &bytes[span.start + 1..span.end - 1]
                } else {
                    &bytes[span.clone()]
                };
                std::str::from_utf8(name).is_ok_and(|name| dir.join(name) == *track)
            });
        if !named {
            bail!("{} changed since it was scanned", file.display());
        }
        Ok(Some(Self {
            plan,
            unit,
            tracks,
            size: size.saturating_add(bytes.len() as u64),
            bytes,
            spans,
            gdi,
        }))
    }

    /// Where each track lands beside `sheet_output`; see [`track_outputs`].
    pub(super) fn outputs(&self, sheet_output: &Path) -> Vec<PathBuf> {
        track_outputs(self.plan, self.unit, sheet_output)
    }

    /// The set's size on disk: the sheet and every track.
    pub(super) fn size(&self) -> u64 {
        self.size
    }

    /// The sheet as written to `sheet_output`: each track's file name
    /// replaced by its output's, quoted in a cue sheet and in a gdi sheet
    /// only when it holds whitespace. Every other byte stays as it is.
    pub(super) fn rewrite(&self, sheet_output: &Path) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bytes.len());
        let mut at = 0;
        for (span, output) in self.spans.iter().zip(self.outputs(sheet_output)) {
            let name = output.file_name().unwrap_or_default().to_string_lossy();
            out.extend_from_slice(&self.bytes[at..span.start]);
            if self.gdi && !name.chars().any(char::is_whitespace) {
                out.extend_from_slice(name.as_bytes());
            } else {
                out.push(b'"');
                out.extend_from_slice(name.as_bytes());
                out.push(b'"');
            }
            at = span.end;
        }
        out.extend_from_slice(&self.bytes[at..]);
        out
    }

    /// What a valid copy landing at `sheet_output` holds: the rewritten
    /// sheet, and each track with its source's `(crc, size)` from
    /// `digests`, in sheet order.
    pub(super) fn verify_target(
        &self,
        sheet_output: &Path,
        digests: &[(u32, u64)],
    ) -> OutputVerify {
        let sheet = self.rewrite(sheet_output);
        let mut files = vec![(
            sheet_output.to_path_buf(),
            CRC32.checksum(&sheet),
            sheet.len() as u64,
        )];
        files.extend(
            self.outputs(sheet_output)
                .into_iter()
                .zip(digests)
                .map(|(track, &(crc, size))| (track, crc, size)),
        );
        OutputVerify::Files(files)
    }
}

/// Each line's offset in `sheet` and its bytes without the line ending,
/// split the way the sheet parsers read lines: on `\n`, dropping a `\r`
/// before it.
fn lines(sheet: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    let mut offset = 0;
    sheet
        .split_inclusive(|&byte| byte == b'\n')
        .map(move |line| {
            let start = offset;
            offset += line.len();
            let text = match line.strip_suffix(b"\n") {
                Some(text) => text.strip_suffix(b"\r").unwrap_or(text),
                None => line,
            };
            (start, text)
        })
}

/// The ranges of `line`'s whitespace-separated fields, after any leading
/// byte order marks.
fn fields(line: &[u8]) -> Vec<Range<usize>> {
    let mut at = 0;
    while line[at..].starts_with(BOM) {
        at += BOM.len();
    }
    let mut fields = Vec::new();
    while at < line.len() {
        let len = line[at..]
            .iter()
            .take_while(|byte| !byte.is_ascii_whitespace())
            .count();
        if len == 0 {
            at += 1;
        } else {
            fields.push(at..at + len);
            at += len;
        }
    }
    fields
}

/// Where the file name sits in a sheet line, quotes included: from the
/// first quote to the last one (cue) or the next one (gdi), else the field
/// at `field`.
fn name_span(line: &[u8], gdi: bool, field: usize) -> Option<Range<usize>> {
    let Some(open) = line.iter().position(|&byte| byte == b'"') else {
        return fields(line).get(field).cloned();
    };
    let close = if gdi {
        open + 1 + line[open + 1..].iter().position(|&byte| byte == b'"')?
    } else {
        line.iter()
            .rposition(|&byte| byte == b'"')
            .filter(|&close| close > open)?
    };
    Some(open..close + 1)
}

/// The range of each track's file name in a sheet, in sheet order, read
/// the way the sheet parsers read them: a cue sheet's `FILE` names, or the
/// file names of the track lines a gdi sheet's track count declares.
fn name_spans(sheet: &[u8], gdi: bool) -> Result<Vec<Range<usize>>> {
    let malformed = || anyhow::anyhow!("malformed sheet");
    let mut spans = Vec::new();
    let mut track_lines: Option<usize> = None;
    for (start, line) in lines(sheet) {
        let fields = fields(line);
        let (Some(first), Some(last)) = (fields.first(), fields.last()) else {
            continue;
        };
        let span = if gdi {
            match track_lines.as_mut() {
                None => {
                    let count = std::str::from_utf8(&line[first.start..last.end])
                        .ok()
                        .and_then(|count| count.parse::<usize>().ok())
                        .ok_or_else(malformed)?;
                    track_lines = Some(count.min(MAX_TRACKS));
                    continue;
                }
                Some(0) => break,
                Some(left) => {
                    *left -= 1;
                    name_span(line, true, 4)
                }
            }
        } else if &line[first.clone()] == b"FILE" {
            name_span(line, false, 1)
        } else {
            continue;
        };
        let span = span.ok_or_else(malformed)?;
        spans.push(start + span.start..start + span.end);
    }
    Ok(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::TemplateTokens;
    use tempfile::TempDir;

    fn plan(action: Action) -> UnitPlan {
        UnitPlan {
            index: 0,
            source: PathBuf::from("game.cue"),
            source_ext: "cue".to_string(),
            action,
            tokens: TemplateTokens::new(None, Path::new("game.cue"), "cue"),
            input_subdir: PathBuf::new(),
            game: None,
            header: None,
            strip: 0,
            trim: None,
            drop_tail: 0,
            pad: 0,
            pad_fill: 0,
            patch: None,
            staging_error: None,
            output_error: None,
            match_error: None,
            member: None,
            desired: None,
            decision: super::super::plan::Decision::Keep,
        }
    }

    fn names(sheet: &str, tracks: &[&str], sheet_output: &str) -> Vec<String> {
        let tracks: Vec<PathBuf> = tracks
            .iter()
            .map(|track| Path::new("in").join(track))
            .collect();
        track_names(
            &Path::new("out").join(sheet_output),
            &Path::new("in").join(sheet),
            &tracks,
        )
    }

    #[test]
    fn tracks_are_named_after_the_new_sheet() {
        // A track named after the old sheet swaps its prefix.
        assert_eq!(
            names(
                "Orig Game.cue",
                &["Orig Game (Track 1).bin", "Orig Game (Track 2).bin"],
                "Renamed Game.cue"
            ),
            ["Renamed Game (Track 1).bin", "Renamed Game (Track 2).bin"]
        );
        // The prefix match is case-sensitive; any other track is numbered
        // by sheet order.
        assert_eq!(
            names(
                "Orig Game.cue",
                &[
                    "orig game (Track 1).bin",
                    "Orig Game (Track 2).bin",
                    "audio.wav"
                ],
                "New.cue"
            ),
            [
                "New (Track 1).bin",
                "New (Track 2).bin",
                "New (Track 3).wav"
            ]
        );
        // A single track takes the new stem, whatever its own name.
        assert_eq!(names("disc.cue", &["image.BIN"], "New.cue"), ["New.BIN"]);
    }

    #[test]
    fn clashing_names_are_numbered() {
        // Two tracks deriving one name both take the numbered form, and so
        // does a name numbering then made clash.
        assert_eq!(
            names(
                "Orig.cue",
                &["Orig (Track 3).bin", "Orig A.bin", "Orig A.BIN"],
                "New.cue"
            ),
            [
                "New (Track 1).bin",
                "New (Track 2).bin",
                "New (Track 3).BIN"
            ]
        );
        // A track deriving the sheet's own name is numbered too.
        assert_eq!(
            names("disc.cue", &["disc.cue"], "New.cue"),
            ["New (Track 1).cue"]
        );
    }

    #[test]
    fn a_track_name_is_one_safe_file_name() {
        // Only the file name of a FILE entry counts; directory parts and
        // `..` never reach the output.
        assert_eq!(
            names(
                "Orig.cue",
                &["sub/Orig (Track 1).bin", "sub/../Orig (Track 2).bin"],
                "New.cue"
            ),
            ["New (Track 1).bin", "New (Track 2).bin"]
        );
        // A name the sanitizer would change, or a track with no file name,
        // is numbered.
        assert_eq!(
            names("Orig.cue", &["Orig: 1.bin", "a/b/.."], "New.cue"),
            ["New (Track 1).bin", "New (Track 2)"]
        );
        // A cut stem never numbers a track onto the sheet's own name.
        let stem = format!("{} (Track 1)", "x".repeat(MAX_COMPONENT_BYTES - 14));
        let sheet = format!("{stem}.cue");
        assert_eq!(sheet.len(), MAX_COMPONENT_BYTES);
        let tracks = names("Orig.cue", &["a.cue", "b.bin"], &sheet);
        assert_ne!(tracks[0], sheet);
        assert!(tracks[0].ends_with(" (Track 1).cue"), "{tracks:?}");
        // The numbered form keeps its suffix under the component limit.
        let long = "x".repeat(MAX_COMPONENT_BYTES);
        let tracks = names("Orig.cue", &["a.bin", "b.bin"], &format!("{long}.cue"));
        assert!(tracks[0].ends_with(" (Track 1).bin"), "{tracks:?}");
        assert!(tracks[1].ends_with(" (Track 2).bin"), "{tracks:?}");
        assert!(tracks.iter().all(|name| name.len() <= MAX_COMPONENT_BYTES));
    }

    #[test]
    fn a_cdn_title_is_never_a_copied_set() {
        let cdn = DatUnit::CueSet {
            cue: PathBuf::from("lib/Title/tmd"),
            bins: vec![PathBuf::from("lib/Title/00000000")],
        };
        let set = DatUnit::CueSet {
            cue: PathBuf::from("lib/game.cue"),
            bins: vec![PathBuf::from("lib/game.bin")],
        };
        assert!(copied_set(&plan(Action::Copy), &cdn).is_none());
        assert!(copied_set(&plan(Action::Copy), &set).is_some());
        assert!(copied_set(&plan(Action::Link), &set).is_some());
        assert!(copied_set(&plan(Action::Zip), &set).is_none());
        assert!(track_outputs(&plan(Action::Copy), &cdn, Path::new("out/x.cue")).is_empty());
    }

    async fn rewritten(name: &str, sheet: &[u8], tracks: &[&str], output: &str) -> Vec<u8> {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, sheet).unwrap();
        for track in tracks {
            std::fs::write(dir.path().join(track), b"track").unwrap();
        }
        let unit = DatUnit::CueSet {
            cue: path.clone(),
            bins: tracks.iter().map(|track| dir.path().join(track)).collect(),
        };
        let plan = plan(Action::Copy);
        let set = SheetSet::load(&plan, &unit, &path).await.unwrap().unwrap();
        set.rewrite(&dir.path().join("out").join(output))
    }

    #[tokio::test]
    async fn a_cue_sheet_keeps_every_byte_but_its_file_names() {
        let sheet = b"\xEF\xBB\xBFREM FILE \"x.bin\" BINARY\r\nFILE \"Orig (Track 1).bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n FILE t2.bin BINARY\r\n  TRACK 02 AUDIO\r\n";
        assert_eq!(
            rewritten(
                "Orig.cue",
                sheet,
                &["Orig (Track 1).bin", "t2.bin"],
                "New.cue"
            )
            .await,
            b"\xEF\xBB\xBFREM FILE \"x.bin\" BINARY\r\nFILE \"New (Track 1).bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n FILE \"New (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n"
        );
    }

    #[tokio::test]
    async fn a_gdi_sheet_quotes_only_names_with_whitespace() {
        let sheet = b"3\n1 0 4 2352 track01.bin 0\n2 450 0 2352 \"my track.raw\" 0\n\n3 45000 4 2048 track03.bin 0\nnot a track line\n";
        assert_eq!(
            rewritten(
                "game.gdi",
                sheet,
                &["track01.bin", "my track.raw", "track03.bin"],
                "Game.gdi"
            )
            .await,
            b"3\n1 0 4 2352 \"Game (Track 1).bin\" 0\n2 450 0 2352 \"Game (Track 2).raw\" 0\n\n3 45000 4 2048 \"Game (Track 3).bin\" 0\nnot a track line\n"
        );
        // Tracks named after the old sheet keep a name without spaces.
        assert_eq!(
            rewritten(
                "game.gdi",
                b"2\r\n1 0 4 2352 game01.bin 0\r\n2 450 0 2352 game02.raw 0\r\n",
                &["game01.bin", "game02.raw"],
                "Game.gdi"
            )
            .await,
            b"2\r\n1 0 4 2352 Game01.bin 0\r\n2 450 0 2352 Game02.raw 0\r\n"
        );
        // The gdi parser splits on any whitespace, not only an ASCII space.
        assert_eq!(
            rewritten(
                "game.gdi",
                b"1\n1 0 4 2352 game01.bin 0\n",
                &["game01.bin"],
                "Game\u{a0}X.gdi"
            )
            .await,
            "1\n1 0 4 2352 \"Game\u{a0}X.bin\" 0\n".as_bytes()
        );
    }

    #[tokio::test]
    async fn a_sheet_that_no_longer_names_its_tracks_fails() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("game.cue");
        std::fs::write(&path, "FILE \"other.bin\" BINARY\n").unwrap();
        std::fs::write(dir.path().join("game.bin"), b"track").unwrap();
        let unit = DatUnit::CueSet {
            cue: path.clone(),
            bins: vec![dir.path().join("game.bin")],
        };
        let plan = plan(Action::Copy);
        let err = SheetSet::load(&plan, &unit, &path)
            .await
            .err()
            .expect("a changed sheet fails");
        assert!(err.to_string().contains("changed since"), "{err:#}");
    }
}
