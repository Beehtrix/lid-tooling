use std::collections::BTreeSet;
use std::path::Path;

use lid_core::baseline::Baseline;
use lid_core::checks::CheckId;
use rmcp::model::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::McpToolError;
use crate::registry::RepoRegistry;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CheckInput {
    /// Absolute path to the LID project root.
    pub project_root: String,
    /// Optional list of check IDs to run, kebab-case as `lidc check --only`
    /// takes them (e.g. "reverse-orphan"). An unknown ID is an error. When
    /// absent, the project's `settings.checks` run, or every check that is
    /// not opt-in, plus any listed in `settings.enable`.
    #[serde(default)]
    pub checks: Vec<String>,
    /// Optional baseline file, relative to the project root, as
    /// `lidc check --write-baseline` writes it. The findings it records are
    /// left out of `findings` and the counts; `baseline` says how many.
    /// Defaults to the project's `settings.baseline`; "" means none.
    #[serde(default)]
    pub baseline: Option<String>,
    /// Optional git revision (e.g. "main", "HEAD~1") to compare with, as
    /// `lidc check --base` does: specs implemented and cited there that
    /// have since lost their `[x]` marker, or were deleted, along with their
    /// last citation are added as `lost-links` warnings. The repository is
    /// not changed. An unknown revision is an error. Defaults to the
    /// project's `settings.base` (unless `checks` leaves out `lost-links`);
    /// "" means none.
    #[serde(default)]
    pub base: Option<String>,
    /// Optional JUnit XML test results, as `lidc check --results` takes
    /// them: paths or globs (`*`, `**`) relative to the project root and
    /// inside it. Implemented specs whose citing tests fail are added as
    /// `proven-coverage` errors, and those with no passing result as
    /// warnings. A pattern matching no file, or a file that is not JUnit
    /// XML, is an error. Defaults to the project's `settings.results`
    /// (unless `checks` leaves out `proven-coverage`); [] means none.
    #[serde(default)]
    pub results: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct FindingSummary {
    /// [`lid_core::baseline::finding_ids`], numbered over every finding before
    /// the baseline split: stable across runs, line moves and baselines.
    id: String,
    check: String,
    severity: String,
    category: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<LocationSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remediation: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    related: Vec<LocationSummary>,
}

#[derive(Debug, Serialize)]
struct LocationSummary {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
}

#[derive(Debug, Serialize)]
struct CheckOutput {
    root: String,
    total: usize,
    errors: usize,
    warnings: usize,
    infos: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<BaselineOutput>,
    findings: Vec<FindingSummary>,
}

#[derive(Debug, Serialize)]
struct BaselineOutput {
    path: String,
    /// Findings the baseline covered, left out of `findings`.
    baselined: usize,
    /// Recorded findings of the checks that ran that no longer occur.
    resolved: usize,
}

pub async fn lid_check(registry: &RepoRegistry, input: CheckInput) -> Result<String, ErrorData> {
    let repo = registry
        .load(&input.project_root)
        .await
        .map_err(ErrorData::from)?;

    let mut filter = BTreeSet::new();
    for raw in &input.checks {
        let id: CheckId = raw.parse().map_err(|e: String| {
            ErrorData::from(McpToolError::InvalidInput(format!("checks: {e}")))
        })?;
        filter.insert(id);
    }
    // No `baseline` given: the project's settings.baseline; "" turns it off.
    let configured = repo
        .settings()
        .baseline
        .map(|p| p.to_string_lossy().replace('\\', "/"));
    let baseline = match input.baseline.as_ref().or(configured.as_ref()) {
        Some(rel) if !rel.is_empty() => {
            let file = registry
                .resolve_file(&input.project_root, rel)
                .await
                .map_err(ErrorData::from)?;
            let text = tokio::fs::read_to_string(&file)
                .await
                .map_err(McpToolError::Io)
                .map_err(ErrorData::from)?;
            let parsed = Baseline::parse(&text).map_err(|e| {
                ErrorData::from(McpToolError::InvalidInput(format!("baseline {rel}: {e}")))
            })?;
            Some((rel.clone(), parsed))
        }
        _ => None,
    };
    let (base, patterns) = evidence(input.base, input.results, repo.settings(), &filter);
    let result_files = result_files(registry, &input.project_root, &patterns).await?;
    let root_path = repo.root.clone();
    let root = repo.root.to_string_lossy().into_owned();
    let (findings, ran) = tokio::task::spawn_blocking(move || {
        let requested = (!filter.is_empty()).then_some(filter);
        let ran = lid_core::settings::checks_that_ran(
            &repo,
            requested.as_ref(),
            base.is_some(),
            !result_files.is_empty(),
        );
        let mut findings = lid_core::settings::run_checks(&repo, requested.as_ref());
        if let Some(rev) = &base {
            let lost = lid_core::lost_links::lost_links_since(&repo, rev).map_err(|e| {
                McpToolError::InvalidInput(format!("base {rev}: {}", error_chain(&e)))
            })?;
            findings.extend(lost);
        }
        if !result_files.is_empty() {
            let cases = lid_core::junit::read_results(&result_files)
                .map_err(|e| McpToolError::InvalidInput(format!("results: {e}")))?;
            findings.extend(lid_core::proven::proven_coverage(&repo, &cases));
        }
        Ok::<_, McpToolError>((findings, ran))
    })
    .await
    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
    .map_err(ErrorData::from)?;

    let out = report(root, &root_path, findings, &ran, baseline);
    serde_json::to_string_pretty(&out).map_err(|e| ErrorData::internal_error(e.to_string(), None))
}

/// The `lid_check` output for `findings`, less what `baseline` records.
fn report(
    root: String,
    root_path: &Path,
    findings: Vec<lid_core::Finding>,
    ran: &BTreeSet<CheckId>,
    baseline: Option<(String, Baseline)>,
) -> CheckOutput {
    let mut reported = lid_core::baseline::with_ids(findings, root_path);
    let baseline = baseline.map(|(path, b)| {
        let split = b.split_by(std::mem::take(&mut reported), |(_, f)| f, root_path, ran);
        reported = split.new;
        BaselineOutput {
            path,
            baselined: split.baselined,
            resolved: split.resolved,
        }
    });

    let count = |severity: lid_core::Severity| {
        reported
            .iter()
            .filter(|(_, f)| f.severity == severity)
            .count()
    };
    let errors = count(lid_core::Severity::Error);
    let warnings = count(lid_core::Severity::Warning);
    let infos = count(lid_core::Severity::Info);
    let total = reported.len();

    let summaries = reported
        .into_iter()
        .map(|(id, f)| summarize(id, f, root_path))
        .collect();

    CheckOutput {
        root,
        total,
        errors,
        warnings,
        infos,
        baseline,
        findings: summaries,
    }
}

/// The `base` and `results` to use: the given ones, else the project's
/// settings unless `filter` leaves out the check they feed. "" is no base.
fn evidence(
    base: Option<String>,
    results: Option<Vec<String>>,
    settings: lid_core::settings::ProjectSettings,
    filter: &BTreeSet<CheckId>,
) -> (Option<String>, Vec<String>) {
    let wants = |id: CheckId| filter.is_empty() || filter.contains(&id);
    let patterns = match results {
        Some(patterns) => patterns,
        None if wants(CheckId::ProvenCoverage) => settings.results,
        None => Vec::new(),
    };
    let base = match base {
        Some(rev) => Some(rev),
        None if wants(CheckId::LostLinks) => settings.base,
        None => None,
    }
    .filter(|b| !b.is_empty());
    (base, patterns)
}

/// The files the `results` patterns name, sorted and without duplicates.
async fn result_files(
    registry: &RepoRegistry,
    project_root: &str,
    patterns: &[String],
) -> Result<Vec<std::path::PathBuf>, ErrorData> {
    let mut result_files = Vec::new();
    for pattern in patterns {
        let files = registry
            .resolve_glob(project_root, pattern)
            .await
            .map_err(|e| match e {
                McpToolError::Io(io) => {
                    McpToolError::InvalidInput(format!("results {pattern}: {io}"))
                }
                other => other,
            })
            .map_err(ErrorData::from)?;
        result_files.extend(files);
    }
    result_files.sort();
    result_files.dedup();
    Ok(result_files)
}

/// `e` and its sources, joined with `: `.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !out.ends_with(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = s.source();
    }
    out
}

/// `f` with root-relative, `/`-separated paths.
fn summarize(id: String, f: lid_core::Finding, root: &Path) -> FindingSummary {
    let f = f.relative_to(root);
    FindingSummary {
        id,
        check: f.check.to_string(),
        severity: f.severity.to_string(),
        category: f.category.to_string(),
        message: f.message,
        location: f.location.map(|l| LocationSummary {
            path: l.path.to_string_lossy().into_owned(),
            line: l.line,
        }),
        spec: f.spec.map(|s| s.to_string()),
        remediation: f.remediation,
        related: f
            .related
            .into_iter()
            .map(|l| LocationSummary {
                path: l.path.to_string_lossy().into_owned(),
                line: l.line,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, thiserror::Error)]
    #[error("outer: {0}")]
    struct Embeds(#[source] Inner);

    #[derive(Debug, thiserror::Error)]
    #[error("outer")]
    struct Wraps(#[source] Inner);

    #[derive(Debug, thiserror::Error)]
    #[error("inner")]
    struct Inner;

    #[test]
    fn a_source_is_added_unless_the_message_already_ends_with_it() {
        assert_eq!(error_chain(&Wraps(Inner)), "outer: inner");
        assert_eq!(error_chain(&Embeds(Inner)), "outer: inner");
    }
}
