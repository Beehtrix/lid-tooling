//! The query commands: `specs`, `next-id`, `refs`, `explain` and `impact`.
//!
//! Each is a front end over a `lid_core` function that the matching
//! `lid-mcp` tool also calls; this module only parses arguments and renders.
//! JSON output uses the MCP field names, with paths relative to the root.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, anyhow};
use clap::Args;
use lid_core::model::SpecStatus;
use lid_core::query::SpecQuery;
use lid_core::{CheckId, LidRepo, SpecId};
use serde_json::{Value, json};

use crate::discover_repo;

#[derive(Args)]
pub struct SpecsArgs {
    /// Only these spec IDs (each must be defined).
    pub ids: Vec<String>,
    /// Only the specs in this segment's `<segment>-specs.md`.
    #[arg(long)]
    pub segment: Option<String>,
    /// Only IDs whose whole prefix is this: `TASK` matches TASK-001, not TASK-TRACKER-001.
    #[arg(long)]
    pub prefix: Option<String>,
    /// Only specs with this status: open, implemented or deferred.
    #[arg(long)]
    pub status: Option<String>,
    /// Leave out each spec's text.
    #[arg(long)]
    pub no_text: bool,
}

#[derive(Args)]
pub struct NextIdArgs {
    /// The segment to issue an ID for.
    pub segment: String,
}

#[derive(Args)]
pub struct RefsArgs {
    /// The spec IDs whose citations to list (case-insensitive).
    #[arg(required = true)]
    pub ids: Vec<String>,
    /// Only citations of this kind: code, test, spec or other.
    #[arg(long)]
    pub kind: Option<String>,
}

#[derive(Args)]
pub struct ExplainArgs {
    /// The check to explain. Without it, every check is listed.
    pub check: Option<String>,
}

#[derive(Args)]
pub struct ImpactArgs {
    /// Changed files, root-relative or absolute. `-` reads one path per line from stdin.
    #[arg(required = true)]
    pub files: Vec<String>,
    /// Follow dependency edges every hop, not just one.
    #[arg(long)]
    pub transitive: bool,
}

fn rel(repo: &LidRepo, path: &Path) -> String {
    repo.display_path(path)
}

fn print_json(v: &Value) -> Result<ExitCode> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(ExitCode::SUCCESS)
}

fn parse_id(raw: &str) -> Result<SpecId> {
    SpecId::parse(&raw.to_uppercase()).map_err(|e| anyhow!("invalid spec ID `{raw}`: {e}"))
}

fn width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(120)
}

/// `s` cut to `max` characters, with `…` when it was longer.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn cmd_specs(root: Option<&Path>, as_json: bool, args: &SpecsArgs) -> Result<ExitCode> {
    let repo = discover_repo(root)?;
    let status = args
        .status
        .as_deref()
        .map(str::parse::<SpecStatus>)
        .transpose()
        .map_err(|e| anyhow!(e))?;
    let query = SpecQuery {
        segment: args.segment.clone(),
        prefix: args.prefix.as_deref().map(str::to_uppercase),
        status,
        ids: args
            .ids
            .iter()
            .map(|i| parse_id(i))
            .collect::<Result<_>>()?,
    };
    let hits = repo.specs_matching(&query)?;
    if as_json {
        let entries: Vec<Value> = hits
            .iter()
            .map(|h| {
                let mut e = json!({
                    "id": h.spec.id.as_str(),
                    "status": h.spec.status.as_str(),
                    "file": rel(&repo, &h.file.path),
                    "line": h.spec.line,
                });
                if let Some(p) = &h.file.prefix {
                    e["prefix"] = json!(p);
                }
                if !args.no_text {
                    e["text"] = json!(h.spec.text);
                }
                e
            })
            .collect();
        return print_json(&Value::Array(entries));
    }
    for h in &hits {
        let row = format!(
            "{:<20} {:<11} {}:{}",
            h.spec.id.as_str(),
            h.spec.status.as_str(),
            rel(&repo, &h.file.path),
            h.spec.line
        );
        if args.no_text {
            println!("{row}");
        } else {
            let space = width().saturating_sub(row.chars().count() + 2).max(20);
            println!("{row}  {}", clip(&h.spec.text, space));
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn cmd_next_id(root: Option<&Path>, as_json: bool, args: &NextIdArgs) -> Result<ExitCode> {
    let repo = discover_repo(root)?;
    let (id, file) = repo.next_spec_id_for(&args.segment)?;
    if as_json {
        return print_json(&json!({"spec_id": id.as_str(), "file": rel(&repo, &file.path)}));
    }
    println!("{id}");
    Ok(ExitCode::SUCCESS)
}

pub fn cmd_refs(root: Option<&Path>, as_json: bool, args: &RefsArgs) -> Result<ExitCode> {
    let repo = discover_repo(root)?;
    if let Some(k) = args.kind.as_deref()
        && !matches!(k, "code" | "test" | "spec" | "other")
    {
        return Err(anyhow!(
            "unknown kind `{k}`: expected code, test, spec or other"
        ));
    }
    let ids: Vec<SpecId> = args
        .ids
        .iter()
        .map(|i| parse_id(i))
        .collect::<Result<_>>()?;
    let mut entries = Vec::new();
    for id in &ids {
        let defined = repo.is_defined(id);
        let refs = repo.references(std::slice::from_ref(id));
        let refs: Vec<_> = refs
            .into_iter()
            .filter(|c| args.kind.as_deref().is_none_or(|k| c.kind.as_str() == k))
            .collect();
        if as_json {
            let citations: Vec<Value> = refs
                .iter()
                .map(|c| json!({"file": rel(&repo, &c.file), "line": c.line, "kind": c.kind.as_str()}))
                .collect();
            entries.push(json!({"id": id.as_str(), "defined": defined, "citations": citations}));
            continue;
        }
        let note = if defined {
            ""
        } else {
            "  (not defined in any spec file)"
        };
        println!("{id}{note}");
        if refs.is_empty() {
            println!("  no citations");
        }
        for c in refs {
            println!(
                "  {:<6} {}:{}",
                c.kind.as_str(),
                rel(&repo, &c.file),
                c.line
            );
        }
    }
    if as_json {
        return print_json(&Value::Array(entries));
    }
    Ok(ExitCode::SUCCESS)
}

pub fn cmd_explain(as_json: bool, args: &ExplainArgs) -> Result<ExitCode> {
    let Some(raw) = args.check.as_deref() else {
        if as_json {
            let all: Vec<Value> = CheckId::ALL
                .iter()
                .map(|id| {
                    let e = id.explain();
                    json!({"id": id.as_str(), "severity": e.severity, "summary": e.summary})
                })
                .collect();
            return print_json(&Value::Array(all));
        }
        for id in CheckId::ALL {
            let e = id.explain();
            println!("{:<24} {:<15} {}", id.as_str(), e.severity, e.summary);
        }
        return Ok(ExitCode::SUCCESS);
    };
    let id: CheckId = raw.parse().map_err(|e: String| {
        let valid: Vec<&str> = CheckId::ALL.iter().map(|c| c.as_str()).collect();
        anyhow!("{e}; valid checks: {}", valid.join(", "))
    })?;
    let e = id.explain();
    if as_json {
        return print_json(&json!({"id": id.as_str(), "severity": e.severity,
                                  "summary": e.summary, "details": e.details}));
    }
    println!(
        "{}  ({})\n\n{}\n\n{}",
        id.as_str(),
        e.severity,
        e.summary,
        e.details
    );
    Ok(ExitCode::SUCCESS)
}

pub fn cmd_impact(root: Option<&Path>, as_json: bool, args: &ImpactArgs) -> Result<ExitCode> {
    let repo = discover_repo(root)?;
    let mut files = Vec::new();
    for f in &args.files {
        if f == "-" {
            for line in std::io::stdin().lock().lines() {
                let line = line?;
                let line = line.trim();
                if !line.is_empty() {
                    files.push(PathBuf::from(line));
                }
            }
        } else {
            files.push(PathBuf::from(f));
        }
    }
    let impact = repo.impact(&files, args.transitive);
    if as_json {
        return print_json(&serde_json::to_value(&impact)?);
    }
    let join = |items: Vec<String>| {
        if items.is_empty() {
            "-".to_owned()
        } else {
            items.join(", ")
        }
    };
    for f in &impact.files {
        println!("{}", f.path.display());
        println!(
            "  specs:    {}",
            join(f.specs.iter().map(ToString::to_string).collect())
        );
        println!(
            "  segments: {}",
            join(f.segments.iter().map(ToString::to_string).collect())
        );
    }
    println!(
        "dependents: {}",
        join(impact.dependents.iter().map(ToString::to_string).collect())
    );
    if !impact.unmapped.is_empty() {
        println!(
            "unmapped:   {}",
            join(
                impact
                    .unmapped
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect()
            )
        );
    }
    Ok(ExitCode::SUCCESS)
}
