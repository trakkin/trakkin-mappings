use std::time::{Duration, Instant};

use serde::Serialize;
use similar::{Algorithm, DiffOp, DiffTag, TextDiff};

use super::super::PatchFile;

const PREVIEW_LINES: usize = 2_000;

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct PatchDiff {
    pub files: Vec<FileDiff>,
    pub stats: Stats,
}

#[derive(Default, Serialize, utoipa::ToSchema)]
pub(super) struct Stats {
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct FileDiff {
    pub index: usize,
    pub path: String,
    pub status: &'static str,
    pub stats: Stats,
    #[schema(required = true)]
    pub hunks: Option<Vec<Hunk>>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct Hunk {
    pub header: String,
    pub groups: Vec<Vec<Line>>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct Line {
    #[schema(required = true)]
    pub old: Option<usize>,
    #[schema(required = true)]
    pub new: Option<usize>,
    pub text: String,
    pub missing_newline: bool,
    #[schema(required = true)]
    highlight: Option<Highlight>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Highlight {
    start: usize,
    end: usize,
}

impl PatchDiff {
    pub fn new(files: Vec<PatchFile>, selected: Option<usize>) -> Self {
        let mut stats = Stats::default();
        let mut remaining = PREVIEW_LINES;
        let deadline = Instant::now() + Duration::from_millis(200);
        let files = files
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let status = match (&file.before, &file.after) {
                    (None, _) => "Added",
                    (_, None) => "Deleted",
                    _ => "Modified",
                };
                let diff = TextDiff::configure()
                    .algorithm(Algorithm::Patience)
                    .deadline(deadline)
                    .diff_lines(
                        file.before.as_deref().unwrap_or_default(),
                        file.after.as_deref().unwrap_or_default(),
                    );
                let mut counts = Stats::default();
                let hunks = diff.unified_diff().iter_hunks().collect::<Vec<_>>();
                let mut lines = 0;
                for hunk in &hunks {
                    for op in hunk.ops() {
                        let (tag, old, new) = op.as_tag_tuple();
                        lines += old.len();
                        if tag != DiffTag::Equal {
                            lines += new.len();
                            counts.additions += new.len();
                            counts.deletions += old.len();
                        }
                    }
                }
                stats.additions += counts.additions;
                stats.deletions += counts.deletions;
                let hunks = (lines <= remaining || selected == Some(index)).then(|| {
                    remaining = remaining.saturating_sub(lines);
                    hunks
                        .iter()
                        .map(|hunk| Hunk {
                            header: hunk.header().to_string(),
                            groups: hunk
                                .ops()
                                .iter()
                                .map(|op| render_group(&diff, op))
                                .collect(),
                        })
                        .collect()
                });
                FileDiff {
                    index,
                    path: file.path,
                    status,
                    stats: counts,
                    hunks,
                }
            })
            .collect();
        Self { files, stats }
    }
}

fn render_group(diff: &TextDiff<'_, '_, '_, str>, op: &DiffOp) -> Vec<Line> {
    let mut lines = diff
        .iter_changes(op)
        .map(|change| Line {
            old: change.old_index().map(|line| line + 1),
            new: change.new_index().map(|line| line + 1),
            text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
            missing_newline: change.missing_newline(),
            highlight: None,
        })
        .collect::<Vec<_>>();
    if op.tag() == DiffTag::Replace {
        let (removed, added) = lines.split_at_mut(op.old_range().len());
        for (old, new) in removed.iter_mut().zip(added) {
            highlight_pair(old, new);
        }
    }
    lines
}

fn highlight_pair(old: &mut Line, new: &mut Line) {
    let start = old
        .text
        .chars()
        .zip(new.text.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let end = old.text[start..]
        .chars()
        .rev()
        .zip(new.text[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    for line in [old, new] {
        let range = start..line.text.len() - end;
        if !range.is_empty() && range.len() < line.text.len() {
            let start = line.text[..range.start].encode_utf16().count();
            let length = line.text[range].encode_utf16().count();
            line.highlight = Some(Highlight {
                start,
                end: start + length,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_files_keep_their_paths_counts_and_utf16_inline_edits() {
        let patch = PatchDiff::new(
            vec![
                PatchFile {
                    path: "mappings/demo/0a/b.trk".into(),
                    before: Some("左 \u{1f4d6} <=> <old> 右\r\n".into()),
                    after: Some("左 \u{1f4d6} <=> <ใหม่> 右\r\n".into()),
                },
                PatchFile {
                    path: "mappings/demo/10/3.trk".into(),
                    before: None,
                    after: Some("first\nsecond\n".into()),
                },
                PatchFile {
                    path: "mappings/other/2a/1.trk".into(),
                    before: Some("removed\n".into()),
                    after: None,
                },
            ],
            None,
        );
        assert_eq!(patch.files.len(), 3);
        assert_eq!(patch.files[0].path, "mappings/demo/0a/b.trk");
        assert_eq!((patch.stats.additions, patch.stats.deletions), (3, 2));
        let lines = &patch.files[0].hunks.as_ref().unwrap()[0].groups[0];
        assert_eq!(lines.len(), 2);
        for (line, expected) in lines.iter().zip(["old", "ใหม่"]) {
            let text = line.text.encode_utf16().collect::<Vec<_>>();
            let highlight = line.highlight.as_ref().unwrap();
            assert_eq!(
                String::from_utf16(&text[highlight.start..highlight.end]).unwrap(),
                expected
            );
            assert!(!line.missing_newline);
        }
        assert_eq!(patch.files[2].status, "Deleted");
    }

    #[test]
    fn large_diffs_keep_totals_and_load_the_requested_file() {
        let patch = |selected| {
            PatchDiff::new(
                vec![
                    PatchFile {
                        path: "a.trk".into(),
                        before: None,
                        after: Some("row\n".into()),
                    },
                    PatchFile {
                        path: "b.trk".into(),
                        before: Some("row\n".repeat(PREVIEW_LINES)),
                        after: None,
                    },
                ],
                selected,
            )
        };
        let initial = patch(None);
        assert_eq!(initial.stats.deletions, PREVIEW_LINES);
        assert_eq!(initial.stats.additions, 1);
        assert!(initial.files[0].hunks.is_some());
        assert!(initial.files[1].hunks.is_none());
        assert_eq!(initial.files[1].index, 1);
        assert!(patch(Some(1)).files[1].hunks.is_some());
    }

    #[test]
    fn diff_keeps_old_and_new_line_numbers_across_hunks() {
        let common = (0..12)
            .map(|index| format!("context {index}\n"))
            .collect::<String>();
        let file = PatchFile {
            path: "mappings/demo/0a/b.trk".into(),
            before: Some(format!("old title\n{common}ending\n")),
            after: Some(format!("new title\n{common}ending\nextra")),
        };
        let patch = PatchDiff::new(vec![file], None);
        let rendered = &patch.files[0];
        assert_eq!((rendered.stats.additions, rendered.stats.deletions), (2, 1));
        let hunks = rendered.hunks.as_ref().unwrap();
        assert_eq!(hunks.len(), 2);
        let deletion = &hunks[0].groups[0][0];
        assert_eq!((deletion.old, deletion.new), (Some(1), None));
        let insertion = hunks[1].groups.iter().flatten().last().unwrap();
        assert_eq!((insertion.old, insertion.new), (None, Some(15)));
        assert_eq!(insertion.text, "extra");
        assert!(insertion.missing_newline);
    }
}
