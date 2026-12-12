//! `lid/checkSummary`: the result of the last full check, for a status bar.
//!
//! After each load of the repo the server tallies the findings it stored for
//! `lidc check` (see [`super::workspace_diagnostics`]) and sends the totals and
//! the per-file counts to the client. Only the server knows that result: a
//! client counting published diagnostics would count the as-you-type
//! diagnostics of open buffers instead, and LSP4IJ keeps no diagnostics for
//! closed files.
//!
//! The notification is opt-in: it is sent only to a client that passes
//! `initializationOptions.checkSummary: true`, since other editors would
//! log an unknown method.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tower_lsp::lsp_types::notification::Notification;
use tower_lsp::lsp_types::{DiagnosticSeverity, Url};

use super::workspace_diagnostics::WorkspaceMap;

/// The `lid/checkSummary` notification.
#[derive(Debug)]
pub enum CheckSummary {}

impl Notification for CheckSummary {
    type Params = CheckSummaryParams;
    const METHOD: &'static str = "lid/checkSummary";
}

/// What the last load of the repo found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SummaryStatus {
    /// The repo loaded and the checks ran.
    Checked,
    /// The repo failed to load; the counts hold the one load error.
    LoadError,
    /// No `docs/arrows/index.yaml` above the workspace.
    NoProject,
}

/// Finding counts of one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSummary {
    pub uri: Url,
    pub errors: u32,
    pub warnings: u32,
    pub infos: u32,
}

/// Parameters of `lid/checkSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckSummaryParams {
    pub status: SummaryStatus,
    pub errors: u32,
    pub warnings: u32,
    pub infos: u32,
    /// The load error's text, for [`SummaryStatus::LoadError`] only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Files with at least one finding, in path order.
    pub files: Vec<FileSummary>,
}

/// Tally `map` by severity, in total and per file. `uri` gives each file's
/// URI as the client knows it; a file without one is counted in the totals
/// only. An entry without a check is the load error.
#[must_use]
pub fn summarize(map: &WorkspaceMap, uri: impl Fn(&Path) -> Option<Url>) -> CheckSummaryParams {
    let mut summary = CheckSummaryParams {
        status: SummaryStatus::Checked,
        errors: 0,
        warnings: 0,
        infos: 0,
        message: None,
        files: Vec::new(),
    };
    for (path, entries) in map {
        let (mut errors, mut warnings, mut infos) = (0u32, 0u32, 0u32);
        for entry in entries {
            if entry.check.is_none() {
                summary.status = SummaryStatus::LoadError;
                summary.message = Some(entry.diagnostic.message.clone());
            }
            match entry.diagnostic.severity {
                Some(DiagnosticSeverity::WARNING) => warnings += 1,
                Some(DiagnosticSeverity::INFORMATION | DiagnosticSeverity::HINT) => infos += 1,
                // Unset severity is an error, as clients show it.
                _ => errors += 1,
            }
        }
        summary.errors += errors;
        summary.warnings += warnings;
        summary.infos += infos;
        if errors + warnings + infos > 0
            && let Some(uri) = uri(path)
        {
            summary.files.push(FileSummary {
                uri,
                errors,
                warnings,
                infos,
            });
        }
    }
    summary
}

/// The summary when the workspace is not a LID project.
#[must_use]
pub fn no_project() -> CheckSummaryParams {
    CheckSummaryParams {
        status: SummaryStatus::NoProject,
        errors: 0,
        warnings: 0,
        infos: 0,
        message: None,
        files: Vec::new(),
    }
}

/// The summary when loading the repo failed inside the server itself (the
/// load task panicked), not because of the project's files.
#[must_use]
pub fn internal_error() -> CheckSummaryParams {
    CheckSummaryParams {
        status: SummaryStatus::LoadError,
        errors: 1,
        warnings: 0,
        infos: 0,
        message: Some(
            "lid-lsp failed internally while loading the project; see its log".to_owned(),
        ),
        files: Vec::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::PathBuf;

    use lid_core::checks::CheckId;
    use serde_json::json;
    use tower_lsp::lsp_types::Diagnostic;

    use super::super::workspace_diagnostics::WorkspaceDiagnostic;
    use super::*;

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\repo")
        } else {
            PathBuf::from("/repo")
        }
    }

    fn entry(
        check: Option<CheckId>,
        severity: DiagnosticSeverity,
        message: &str,
    ) -> WorkspaceDiagnostic {
        WorkspaceDiagnostic {
            check,
            diagnostic: Diagnostic {
                severity: Some(severity),
                message: message.to_owned(),
                ..Diagnostic::default()
            },
        }
    }

    fn file_uri(p: &Path) -> Option<Url> {
        Url::from_file_path(p).ok()
    }

    #[test]
    fn an_empty_map_is_checked_and_clean() {
        let s = summarize(&WorkspaceMap::new(), file_uri);
        assert_eq!(s.status, SummaryStatus::Checked);
        assert_eq!((s.errors, s.warnings, s.infos), (0, 0, 0));
        assert_eq!(s.files, vec![]);
        assert_eq!(s.message, None);
    }

    #[test]
    fn severities_are_tallied_per_file_and_in_total_in_path_order() {
        let mut map = WorkspaceMap::new();
        map.insert(
            root().join("src/b.ts"),
            vec![
                entry(Some(CheckId::ReverseOrphan), DiagnosticSeverity::ERROR, "x"),
                entry(Some(CheckId::Coverage), DiagnosticSeverity::WARNING, "x"),
                entry(Some(CheckId::Coverage), DiagnosticSeverity::HINT, "x"),
            ],
        );
        map.insert(
            root().join("docs/a.md"),
            vec![
                entry(Some(CheckId::Coverage), DiagnosticSeverity::WARNING, "x"),
                entry(
                    Some(CheckId::Coverage),
                    DiagnosticSeverity::INFORMATION,
                    "x",
                ),
            ],
        );
        // A file whose findings were all fixed stays out of `files`.
        map.insert(root().join("src/clean.rs"), vec![]);
        let s = summarize(&map, file_uri);
        assert_eq!(s.status, SummaryStatus::Checked);
        assert_eq!((s.errors, s.warnings, s.infos), (1, 2, 2));
        let files: Vec<_> = s
            .files
            .iter()
            .map(|f| {
                (
                    f.uri.path().rsplit('/').next().unwrap(),
                    f.errors,
                    f.warnings,
                    f.infos,
                )
            })
            .collect();
        assert_eq!(files, vec![("a.md", 0, 1, 1), ("b.ts", 1, 1, 1)]);
    }

    #[test]
    fn a_file_without_a_client_uri_counts_in_the_totals_only() {
        let mut map = WorkspaceMap::new();
        map.insert(
            root().join("src/a.rs"),
            vec![entry(
                Some(CheckId::ReverseOrphan),
                DiagnosticSeverity::ERROR,
                "x",
            )],
        );
        let s = summarize(&map, |_| None);
        assert_eq!(s.errors, 1);
        assert_eq!(s.files, vec![]);
    }

    #[test]
    fn the_load_error_sets_the_status_and_message() {
        let mut map = WorkspaceMap::new();
        map.insert(
            root().join("docs/arrows/index.yaml"),
            vec![entry(None, DiagnosticSeverity::ERROR, "bad yaml at line 3")],
        );
        let s = summarize(&map, file_uri);
        assert_eq!(s.status, SummaryStatus::LoadError);
        assert_eq!(s.errors, 1);
        assert_eq!(s.message.as_deref(), Some("bad yaml at line 3"));
        assert_eq!(s.files.len(), 1);
    }

    #[test]
    fn json_is_camel_case_and_no_project_has_no_message() {
        assert_eq!(
            serde_json::to_value(no_project()).unwrap(),
            json!({"status": "noProject", "errors": 0, "warnings": 0, "infos": 0, "files": []})
        );
        let mut map = WorkspaceMap::new();
        map.insert(
            root().join("docs/arrows/index.yaml"),
            vec![entry(None, DiagnosticSeverity::ERROR, "boom")],
        );
        let v = serde_json::to_value(summarize(&map, file_uri)).unwrap();
        assert_eq!(v["status"], "loadError");
        assert_eq!(v["message"], "boom");
        assert_eq!(v["files"][0]["errors"], 1);
        assert_eq!(<CheckSummary as Notification>::METHOD, "lid/checkSummary");
    }
}
