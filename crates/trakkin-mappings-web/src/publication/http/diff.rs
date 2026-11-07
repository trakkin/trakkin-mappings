use serde::Serialize;
use similar::{Algorithm, ChangeTag, TextDiff};

use super::super::PatchFile;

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
    pub path: String,
    pub status: &'static str,
    pub stats: Stats,
    pub hunks: Vec<Hunk>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct Hunk {
    pub header: String,
    pub lines: Vec<Line>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(super) struct Line {
    #[schema(required = true)]
    pub old: Option<usize>,
    #[schema(required = true)]
    pub new: Option<usize>,
    pub text: String,
    pub missing_newline: bool,
}

impl PatchDiff {
    pub fn new(files: Vec<PatchFile>) -> Self {
        let mut stats = Stats::default();
        let files = files
            .into_iter()
            .map(|file| {
                let status = match (&file.before, &file.after) {
                    (None, _) => "Added",
                    (_, None) => "Deleted",
                    _ => "Modified",
                };
                let diff = TextDiff::configure()
                    .algorithm(Algorithm::Patience)
                    .diff_lines(
                        file.before.as_deref().unwrap_or_default(),
                        file.after.as_deref().unwrap_or_default(),
                    );
                let mut counts = Stats::default();
                for change in diff.iter_all_changes() {
                    match change.tag() {
                        ChangeTag::Insert => counts.additions += 1,
                        ChangeTag::Delete => counts.deletions += 1,
                        ChangeTag::Equal => {}
                    }
                }
                stats.additions += counts.additions;
                stats.deletions += counts.deletions;
                let hunks = diff
                    .unified_diff()
                    .iter_hunks()
                    .map(|hunk| Hunk {
                        header: hunk.header().to_string(),
                        lines: hunk
                            .iter_changes()
                            .map(|change| Line {
                                old: change.old_index().map(|line| line + 1),
                                new: change.new_index().map(|line| line + 1),
                                text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
                                missing_newline: change.missing_newline(),
                            })
                            .collect(),
                    })
                    .collect();
                FileDiff {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_files_keep_their_paths_and_counts() {
        let patch = PatchDiff::new(vec![
            PatchFile {
                path: "mappings/demo/0a/b.trk".into(),
                before: Some("左 <=> 右\r\n".into()),
                after: Some("左 !<=> 右\r\n".into()),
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
        ]);
        assert_eq!(patch.files.len(), 3);
        assert_eq!(patch.files[0].path, "mappings/demo/0a/b.trk");
        assert_eq!((patch.stats.additions, patch.stats.deletions), (3, 2));
        let lines = &patch.files[0].hunks[0].lines;
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].text, "左 !<=> 右");
        assert!(!lines[1].missing_newline);
        assert_eq!(patch.files[2].status, "Deleted");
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
        let patch = PatchDiff::new(vec![file]);
        let rendered = &patch.files[0];
        assert_eq!((rendered.stats.additions, rendered.stats.deletions), (2, 1));
        let hunks = &rendered.hunks;
        assert_eq!(hunks.len(), 2);
        let deletion = &hunks[0].lines[0];
        assert_eq!((deletion.old, deletion.new), (Some(1), None));
        let insertion = hunks[1].lines.last().unwrap();
        assert_eq!((insertion.old, insertion.new), (None, Some(15)));
        assert_eq!(insertion.text, "extra");
        assert!(insertion.missing_newline);
    }
}
