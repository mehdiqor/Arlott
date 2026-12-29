//! Pure parsing and selection of unified diffs for partial staging.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const NO_NEWLINE: &[u8] = b"No newline at end of file";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HunkLine {
    pub kind: LineKind,
    pub text: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub section: String,
    pub lines: Vec<HunkLine>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ParsedPatch {
    pub binary: bool,
    pub hunks: Vec<Hunk>,
}

/// A selection maps a hunk index to the indices of changed lines inside the hunk.
pub type Selection = BTreeMap<usize, BTreeSet<usize>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PatchError {
    MalformedHeader,
    MalformedHunk,
    Binary,
    StaleContext,
    InvalidSelection,
    EmptySelection,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
    pub section: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    pub fn to_view(&self) -> DiffHunk {
        let mut old_line = self.old_start.max(1);
        let mut new_line = self.new_start.max(1);
        let mut lines = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            let (old, new) = match line.kind {
                LineKind::Context => {
                    let value = (Some(old_line), Some(new_line));
                    old_line += 1;
                    new_line += 1;
                    value
                }
                LineKind::Added => {
                    let value = (None, Some(new_line));
                    new_line += 1;
                    value
                }
                LineKind::Removed => {
                    let value = (Some(old_line), None);
                    old_line += 1;
                    value
                }
            };
            lines.push(DiffLine {
                kind: line.kind,
                text: String::from_utf8_lossy(&line.text)
                    .trim_end_matches('\n')
                    .to_owned(),
                old_line: old,
                new_line: new,
            });
        }
        DiffHunk {
            old_start: self.old_start,
            old_lines: self.old_len,
            new_start: self.new_start,
            new_lines: self.new_len,
            section: self.section.clone(),
            lines,
        }
    }
}

/// Parse one file's unified diff. File header lines before the first hunk are ignored.
pub fn parse_patch(raw: &[u8]) -> Result<ParsedPatch, PatchError> {
    if raw
        .split(|byte| *byte == b'\n')
        .any(|line| line.starts_with(b"Binary files ") || line == b"GIT binary patch")
    {
        return Ok(ParsedPatch {
            binary: true,
            hunks: Vec::new(),
        });
    }
    let lines = split_keep_newlines(raw);
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = strip_newline(lines[index]);
        if !line.starts_with(b"@@ ") {
            index += 1;
            continue;
        }
        let header = std::str::from_utf8(line).map_err(|_| PatchError::MalformedHeader)?;
        let (old_start, old_len, new_start, new_len, section) = parse_header(header)?;
        index += 1;
        let mut body: Vec<HunkLine> = Vec::new();
        while index < lines.len() {
            let raw_line = lines[index];
            let Some((&prefix, rest)) = raw_line.split_first() else {
                break;
            };
            match prefix {
                b' ' => body.push(HunkLine {
                    kind: LineKind::Context,
                    text: rest.to_vec(),
                }),
                b'+' => body.push(HunkLine {
                    kind: LineKind::Added,
                    text: rest.to_vec(),
                }),
                b'-' => body.push(HunkLine {
                    kind: LineKind::Removed,
                    text: rest.to_vec(),
                }),
                b'\\' => {
                    let Some(previous) = body.last_mut() else {
                        return Err(PatchError::MalformedHunk);
                    };
                    let text = std::str::from_utf8(rest).unwrap_or_default();
                    if !text
                        .trim_end()
                        .ends_with(std::str::from_utf8(NO_NEWLINE).unwrap_or(""))
                    {
                        return Err(PatchError::MalformedHunk);
                    }
                    if previous.text.ends_with(b"\n") {
                        previous.text.pop();
                    }
                }
                _ => break,
            }
            index += 1;
        }
        let removed = body
            .iter()
            .filter(|line| line.kind != LineKind::Added)
            .count();
        let added = body
            .iter()
            .filter(|line| line.kind != LineKind::Removed)
            .count();
        if removed != old_len || added != new_len {
            return Err(PatchError::MalformedHunk);
        }
        hunks.push(Hunk {
            old_start,
            old_len,
            new_start,
            new_len,
            section,
            lines: body,
        });
    }
    Ok(ParsedPatch {
        binary: false,
        hunks,
    })
}

fn parse_header(header: &str) -> Result<(usize, usize, usize, usize, String), PatchError> {
    let rest = header
        .strip_prefix("@@ -")
        .ok_or(PatchError::MalformedHeader)?;
    let (ranges, section) = rest.split_once(" @@").ok_or(PatchError::MalformedHeader)?;
    let (old, new) = ranges.split_once(" +").ok_or(PatchError::MalformedHeader)?;
    let (old_start, old_len) = parse_range(old)?;
    let (new_start, new_len) = parse_range(new)?;
    Ok((old_start, old_len, new_start, new_len, section.to_owned()))
}

fn parse_range(value: &str) -> Result<(usize, usize), PatchError> {
    let (start, len) = match value.split_once(',') {
        Some((start, len)) => (start, len),
        None => (value, "1"),
    };
    let start = start.parse().map_err(|_| PatchError::MalformedHeader)?;
    let len = len.parse().map_err(|_| PatchError::MalformedHeader)?;
    Ok((start, len))
}

fn split_keep_newlines(raw: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in raw.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(&raw[start..=index]);
            start = index + 1;
        }
    }
    if start < raw.len() {
        lines.push(&raw[start..]);
    }
    lines
}

fn strip_newline(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\n").unwrap_or(line)
}

fn base_lines(base: &[u8]) -> Vec<&[u8]> {
    split_keep_newlines(base)
}

/// Every changed line index in every hunk.
pub fn all_changes(hunks: &[Hunk]) -> Selection {
    hunks
        .iter()
        .enumerate()
        .map(|(hunk, value)| {
            let lines = value
                .lines
                .iter()
                .enumerate()
                .filter(|(_, line)| line.kind != LineKind::Context)
                .map(|(index, _)| index)
                .collect();
            (hunk, lines)
        })
        .filter(|(_, lines): &(usize, BTreeSet<usize>)| !lines.is_empty())
        .collect()
}

/// The changed lines that are not part of `excluded`.
pub fn complement(hunks: &[Hunk], excluded: &Selection) -> Selection {
    all_changes(hunks)
        .into_iter()
        .filter_map(|(hunk, lines)| {
            let excluded_lines = excluded.get(&hunk);
            let lines: BTreeSet<_> = lines
                .into_iter()
                .filter(|line| excluded_lines.is_none_or(|value| !value.contains(line)))
                .collect();
            (!lines.is_empty()).then_some((hunk, lines))
        })
        .collect()
}

/// Apply only the selected changes of a parsed diff to the old-side content.
///
/// Context is verified against `base`, so an out-of-date diff is rejected
/// instead of silently staging overlapping edits.
pub fn apply_selection(
    base: &[u8],
    hunks: &[Hunk],
    selection: &Selection,
) -> Result<Vec<u8>, PatchError> {
    if selection.values().all(BTreeSet::is_empty) {
        return Err(PatchError::EmptySelection);
    }
    if selection.keys().any(|hunk| *hunk >= hunks.len()) {
        return Err(PatchError::InvalidSelection);
    }
    let old = base_lines(base);
    let mut output: Vec<u8> = Vec::with_capacity(base.len() + 64);
    let mut cursor = 0usize;
    for (index, hunk) in hunks.iter().enumerate() {
        let selected = selection.get(&index);
        if let Some(lines) = selected {
            for line in lines {
                let Some(value) = hunk.lines.get(*line) else {
                    return Err(PatchError::InvalidSelection);
                };
                if value.kind == LineKind::Context {
                    return Err(PatchError::InvalidSelection);
                }
            }
        }
        let start = hunk.old_start.saturating_sub(1);
        if start < cursor || start > old.len() {
            return Err(PatchError::StaleContext);
        }
        output.extend_from_slice(&old[cursor..start].concat());
        cursor = start;
        for (line_index, line) in hunk.lines.iter().enumerate() {
            let chosen = selected.is_some_and(|lines| lines.contains(&line_index));
            match line.kind {
                LineKind::Context => {
                    let current = old.get(cursor).ok_or(PatchError::StaleContext)?;
                    if *current != line.text.as_slice() {
                        return Err(PatchError::StaleContext);
                    }
                    output.extend_from_slice(current);
                    cursor += 1;
                }
                LineKind::Removed => {
                    let current = old.get(cursor).ok_or(PatchError::StaleContext)?;
                    if *current != line.text.as_slice() {
                        return Err(PatchError::StaleContext);
                    }
                    if !chosen {
                        output.extend_from_slice(current);
                    }
                    cursor += 1;
                }
                LineKind::Added => {
                    if chosen {
                        output.extend_from_slice(&line.text);
                    }
                }
            }
        }
    }
    if cursor > old.len() {
        return Err(PatchError::StaleContext);
    }
    output.extend_from_slice(&old[cursor..].concat());
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &[u8] = b"alpha\nbeta\ngamma\ndelta\n";
    const PATCH: &[u8] = b"diff --git a/file.txt b/file.txt\nindex 1111111..2222222 100644\n--- a/file.txt\n+++ b/file.txt\n@@ -1,4 +1,5 @@\n alpha\n-beta\n+BETA\n gamma\n+new\n delta\n";

    fn hunk_selection(hunk: usize, lines: &[usize]) -> Selection {
        BTreeMap::from([(hunk, lines.iter().copied().collect())])
    }

    #[test]
    fn parses_hunks_and_line_numbers() {
        let parsed = parse_patch(PATCH).expect("parse patch");
        assert!(!parsed.binary);
        assert_eq!(parsed.hunks.len(), 1);
        let hunk = &parsed.hunks[0];
        assert_eq!((hunk.old_start, hunk.new_start), (1, 1));
        assert_eq!(hunk.lines.len(), 6);
        let view = hunk.to_view();
        assert_eq!(view.lines[1].old_line, Some(2));
        assert_eq!(view.lines[1].new_line, None);
        assert_eq!(view.lines[2].new_line, Some(2));
        assert_eq!(view.lines[4].new_line, Some(4));
        assert_eq!(view.lines[5].new_line, Some(5));
    }

    #[test]
    fn stages_only_selected_additions_and_removals() {
        let parsed = parse_patch(PATCH).expect("parse patch");
        let all = all_changes(&parsed.hunks);
        assert_eq!(all[&0], BTreeSet::from([1, 2, 4]));

        let only_addition =
            apply_selection(BASE, &parsed.hunks, &hunk_selection(0, &[4])).expect("stage addition");
        assert_eq!(only_addition, b"alpha\nbeta\ngamma\nnew\ndelta\n");

        let only_replacement = apply_selection(BASE, &parsed.hunks, &hunk_selection(0, &[1, 2]))
            .expect("stage replacement");
        assert_eq!(only_replacement, b"alpha\nBETA\ngamma\ndelta\n");

        let complement = complement(&parsed.hunks, &hunk_selection(0, &[4]));
        assert_eq!(complement[&0], BTreeSet::from([1, 2]));
        let unstaged_rest = apply_selection(BASE, &parsed.hunks, &complement)
            .expect("apply remaining staged changes");
        assert_eq!(unstaged_rest, b"alpha\nBETA\ngamma\ndelta\n");
    }

    #[test]
    fn rejects_stale_context_and_invalid_selections() {
        let parsed = parse_patch(PATCH).expect("parse patch");
        assert_eq!(
            apply_selection(
                b"changed\nbeta\ngamma\ndelta\n",
                &parsed.hunks,
                &hunk_selection(0, &[4])
            ),
            Err(PatchError::StaleContext)
        );
        assert_eq!(
            apply_selection(BASE, &parsed.hunks, &hunk_selection(0, &[0])),
            Err(PatchError::InvalidSelection)
        );
        assert_eq!(
            apply_selection(BASE, &parsed.hunks, &hunk_selection(0, &[99])),
            Err(PatchError::InvalidSelection)
        );
        assert_eq!(
            apply_selection(BASE, &parsed.hunks, &hunk_selection(9, &[0])),
            Err(PatchError::InvalidSelection)
        );
        assert_eq!(
            apply_selection(BASE, &parsed.hunks, &Selection::new()),
            Err(PatchError::EmptySelection)
        );
    }

    #[test]
    fn detects_binary_and_malformed_diffs() {
        assert!(
            parse_patch(b"diff --git a/x b/x\nBinary files a/x and b/x differ\n")
                .expect("binary")
                .binary
        );
        assert_eq!(
            parse_patch(b"@@ malformed\n"),
            Err(PatchError::MalformedHeader)
        );
        assert_eq!(
            parse_patch(b"@@ -1,3 +1,3 @@\n a\n"),
            Err(PatchError::MalformedHunk)
        );
    }

    #[test]
    fn preserves_missing_trailing_newline() {
        let patch = b"@@ -1,1 +1,1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n";
        let parsed = parse_patch(patch).expect("parse");
        assert_eq!(parsed.hunks[0].lines[0].text, b"old");
        assert_eq!(parsed.hunks[0].lines[1].text, b"new");
        let applied =
            apply_selection(b"old", &parsed.hunks, &hunk_selection(0, &[0, 1])).expect("apply");
        assert_eq!(applied, b"new");
    }
}
