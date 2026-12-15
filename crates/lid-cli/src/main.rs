//! `lidc` — coherence checker for the LID methodology.
//!
//! Subcommands:
//! * `lidc init`      — scaffold a new LID project (index.yaml + stub arrow doc).
//! * `lidc check`     — discover a LID repo, run the registered checks, report
//!   findings, exit 1 when severity crosses `--fail-on` threshold.
//! * `lidc status`    — print a quick health dashboard (segment counts, spec
//!   coverage, drift/next counts); always exits 0.
//! * `lidc decisions` — list standalone decision documents; optionally filter
//!   by scope (project-level or per-node).
//! * `lidc stamp`     — record that implemented specs were reviewed against
//!   their tests, for the `staleness` check.

mod query;
mod report;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow};
use clap::{Args, Parser, Subcommand};
use lid_core::baseline::{Baseline, with_ids};
use lid_core::fix;
use lid_core::model::{DecisionScope, SpecStatus};
use lid_core::stamp;
use lid_core::{CheckId, Finding, LidError, LidRepo, Severity};

use crate::report::{RenderOptions, json, markdown};

#[derive(Parser)]
#[command(name = "lidc", version, about = "LID coherence checker")]
struct Cli {
    /// Directory to start discovery from. Defaults to the current
    /// directory; the search walks upward until `docs/arrows/index.yaml`
    /// is found.
    #[arg(long, global = true)]
    root: Option<PathBuf>,

    /// Emit findings as a stable JSON document instead of the
    /// terminal-friendly grouped format.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scaffold a new LID project at the current (or --root) directory.
    ///
    /// Creates docs/arrows/index.yaml, a stub arrow document, and the
    /// docs/intent/ directory. Fails if a LID project already exists there.
    Init(InitArgs),
    /// Run the coherence checks against a LID repository.
    Check(CheckArgs),
    /// Print a health dashboard: segment counts, spec coverage, drift/next.
    Status,
    /// List standalone decision documents in the project.
    ///
    /// Shows project-level docs (`docs/decisions/`) and per-node docs
    /// (`docs/intent/<node>/decisions/`). Use `--scope` to filter.
    Decisions(DecisionsArgs),
    /// List specs, filtered by segment, prefix, status or ID, with file and line.
    Specs(query::SpecsArgs),
    /// Print the next free spec ID for a segment, without changing any file.
    NextId(query::NextIdArgs),
    /// List the citations of spec IDs, with file, line and kind.
    Refs(query::RefsArgs),
    /// Explain a check: what it guards, its severity and how to fix its findings.
    Explain(query::ExplainArgs),
    /// List, or with --apply write, the spec-marker fixes for current findings.
    ///
    /// Covers the quick fixes lid-lsp offers: an open or deferred spec cited
    /// from code or tests is marked implemented, and an implemented spec
    /// nothing cites is marked open. Without --apply nothing is changed.
    Fix(FixArgs),
    /// Map changed files to the specs, segments and dependent segments they touch.
    Impact(query::ImpactArgs),
    /// Record that implemented specs were reviewed against the tests citing them.
    ///
    /// Writes a hash of each spec's text and its citing test blocks, with a
    /// verdict, to docs/arrows/stamps.yaml. The `staleness` check warns when
    /// either changes afterwards. Without IDs every implemented spec a test
    /// cites is stamped; other entries in the file are kept.
    Stamp(StampArgs),
}

#[derive(Args)]
struct StampArgs {
    /// The specs to stamp. Each must be defined and implemented `[x]`.
    #[arg(value_name = "ID")]
    ids: Vec<String>,

    /// The verdict to record with each stamp.
    #[arg(long, default_value = stamp::DEFAULT_VERDICT)]
    verdict: String,
}

#[derive(Args)]
struct DecisionsArgs {
    /// Filter by scope: `project` (docs/decisions/) or `node` (per-segment decisions/).
    /// Omit to show all decision documents.
    #[arg(long, value_name = "SCOPE")]
    scope: Option<String>,
}

#[derive(Args)]
struct InitArgs {
    /// Name of the first segment to create (default: "core").
    #[arg(long, default_value = "core")]
    segment: String,
    /// Spec-ID prefix for the first segment (e.g. "MYAPP").
    /// Defaults to the uppercased segment name.
    #[arg(long)]
    spec_prefix: Option<String>,
}

#[derive(Args)]
struct CheckArgs {
    /// Only run the listed checks (comma-separated, kebab-case names).
    ///
    /// Example: `--only schema,reference-coherence`. The set of valid
    /// names matches `CheckId::as_str()` in `lid-core`. Without it the
    /// project's `settings.checks` run, or every check that is not opt-in,
    /// plus any listed in `settings.enable`.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,

    /// Severity threshold for non-zero exit. The run "fails" (exit 1)
    /// when at least one finding has severity >= this value.
    ///
    /// One of `error`, `warning`, or `info`. Defaults to the project's
    /// `settings.fail_on`, else `error`.
    #[arg(long)]
    fail_on: Option<String>,

    /// Report, and fail on, only findings not recorded in this baseline
    /// file. The report says how many were baselined, and how many recorded
    /// findings no longer occur. Defaults to the project's
    /// `settings.baseline`.
    #[arg(long, value_name = "FILE", conflicts_with = "write_baseline")]
    baseline: Option<PathBuf>,

    /// Ignore the project's `settings.baseline` and report every finding.
    #[arg(long, conflicts_with = "baseline")]
    no_baseline: bool,

    /// Record the current findings (after `--only`) in this baseline file,
    /// replacing it, and exit 0.
    #[arg(long, value_name = "FILE")]
    write_baseline: Option<PathBuf>,

    /// Compare with the project at this git revision and also report, as
    /// `lost-links` warnings, specs that were implemented and cited there
    /// but have lost their `[x]` marker, or were deleted, along with their
    /// last citation. The revision's files are read from git as committed;
    /// the repository is not changed. Defaults to the project's `settings.base`.
    #[arg(long, value_name = "REV")]
    base: Option<String>,

    /// Ignore the project's `settings.base`.
    #[arg(long, conflicts_with = "base")]
    no_base: bool,

    /// Read these JUnit XML test results (a path or a glob with `*` and
    /// `**`, relative to the working directory; repeatable) and report, as
    /// `proven-coverage` findings, implemented specs whose citing tests
    /// fail (error) or have no passing result (warning). Defaults to the
    /// project's `settings.results`, relative to the project root.
    #[arg(long, value_name = "GLOB")]
    results: Vec<String>,

    /// Ignore the project's `settings.results`.
    #[arg(long, conflicts_with = "results")]
    no_results: bool,
}

#[derive(Args)]
struct FixArgs {
    /// Only fix findings of the listed checks (comma-separated check IDs).
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,

    /// Write the fixes. Without it the fixes are only listed.
    #[arg(long)]
    apply: bool,
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => return usage_error(&e),
    };
    match run(&cli) {
        Ok(exit) => exit,
        Err(e) => {
            if cli.json {
                // One stream for agents: the error is JSON on stdout, as a
                // result would be.
                println!(
                    "{}",
                    serde_json::json!({"error": {"message": error_message(&e)}})
                );
            } else {
                eprintln!("error: {}", error_message(&e));
            }
            ExitCode::from(2)
        }
    }
}

/// A command line clap rejects. Under `--json` it is reported like any other
/// error; help and version output, and everything without `--json`, stay clap's.
fn usage_error(e: &clap::Error) -> ExitCode {
    use clap::error::ErrorKind;
    let is_output = matches!(
        e.kind(),
        ErrorKind::DisplayHelp
            | ErrorKind::DisplayVersion
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    );
    // The parse failed, so `--json` can only be looked for in the raw arguments.
    if is_output || !std::env::args_os().any(|a| a == "--json") {
        e.exit();
    }
    let message = e.render().to_string();
    let message = message.trim_end();
    let message = message.strip_prefix("error: ").unwrap_or(message);
    println!("{}", serde_json::json!({"error": {"message": message}}));
    ExitCode::from(2)
}

/// The error and its causes, skipping a cause whose text its parent already
/// ends with: `LidError` messages embed their source.
fn error_message(e: &anyhow::Error) -> String {
    let mut out = String::new();
    for cause in e.chain() {
        let text = cause.to_string();
        if out.ends_with(&text) {
            continue;
        }
        if !out.is_empty() {
            out.push_str(": ");
        }
        out.push_str(&text);
    }
    out
}

fn run(cli: &Cli) -> Result<ExitCode> {
    match &cli.cmd {
        Cmd::Init(args) => cmd_init(cli.root.as_deref(), cli.json, args),
        Cmd::Check(args) => cmd_check(cli.root.as_deref(), cli.json, args),
        Cmd::Status => cmd_status(cli.root.as_deref(), cli.json),
        Cmd::Decisions(args) => cmd_decisions(cli.root.as_deref(), cli.json, args),
        Cmd::Specs(args) => query::cmd_specs(cli.root.as_deref(), cli.json, args),
        Cmd::NextId(args) => query::cmd_next_id(cli.root.as_deref(), cli.json, args),
        Cmd::Refs(args) => query::cmd_refs(cli.root.as_deref(), cli.json, args),
        Cmd::Explain(args) => query::cmd_explain(cli.json, args),
        Cmd::Fix(args) => cmd_fix(cli.root.as_deref(), cli.json, args),
        Cmd::Impact(args) => query::cmd_impact(cli.root.as_deref(), cli.json, args),
        Cmd::Stamp(args) => cmd_stamp(cli.root.as_deref(), cli.json, args),
    }
}

#[allow(clippy::too_many_lines)] // one linear scaffold sequence
fn cmd_init(root: Option<&Path>, json: bool, args: &InitArgs) -> Result<ExitCode> {
    let dir = match root {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("reading the current directory")?,
    };

    let index_path = dir.join("docs").join("arrows").join("index.yaml");
    if index_path.exists() {
        anyhow::bail!(
            "docs/arrows/index.yaml already exists; {} looks like an existing LID project",
            dir.display()
        );
    }

    let seg = &args.segment;
    let spec_prefix = args
        .spec_prefix
        .clone()
        .unwrap_or_else(|| seg.to_uppercase());
    validate_init_ids(seg, &spec_prefix, args.spec_prefix.is_some())?;
    let detail = format!("{seg}/overview.md");

    fs::create_dir_all(dir.join("docs").join("arrows").join(seg))
        .with_context(|| format!("creating docs/arrows/{seg}/"))?;

    let arrow_created = lid_core::scaffold::scaffold_arrow_doc(&dir, &detail, seg, None)
        .with_context(|| format!("writing docs/arrows/{detail}"))?
        .is_some();
    let intent_written = lid_core::scaffold::scaffold_intent_dir(&dir, None, seg, &spec_prefix)
        .with_context(|| format!("scaffolding docs/intent/{seg}/"))?;
    let instructions_written = lid_core::scaffold::scaffold_instruction_files(&dir)
        .context("writing AGENTS.md / CLAUDE.md")?;

    // index.yaml is written last: every step before it skips existing files,
    // so a failed init can simply be retried.
    fs::write(
        &index_path,
        format!(
            "schema_version: 2\narrows:\n  {seg}:\n    status: UNMAPPED\n    detail: {detail}\n"
        ),
    )
    .context("writing docs/arrows/index.yaml")?;

    let intent_dir = dir.join("docs").join("intent").join(seg);
    let specs_created = intent_written.contains(&intent_dir.join(format!("{seg}-specs.md")));
    let design_created = intent_written.contains(&intent_dir.join(format!("{seg}-design.md")));
    let agents_created = instructions_written.contains(&dir.join("AGENTS.md"));
    let claude_created = instructions_written.contains(&dir.join("CLAUDE.md"));

    let claude_link = if cfg!(unix) {
        "symlink → AGENTS.md"
    } else {
        "imports AGENTS.md"
    };
    let lid_block = format!("LID v{} instruction file", lid_core::scaffold::LID_VERSION);
    // Only the note depends on it: an AGENTS.md that cannot be read is
    // reported as having no LID block, which this run did not add either.
    let has_block = !agents_created
        && fs::read_to_string(dir.join("AGENTS.md"))
            .is_ok_and(|text| lid_core::scaffold::has_lid_block(&text));
    let agents_kept_note = if has_block {
        "left unchanged; already has the LID block"
    } else {
        "left unchanged; LID block not added"
    };
    let rows = [
        InitRow::new(
            "docs/arrows/index.yaml".to_owned(),
            true,
            format!("schema v2, segment '{seg}'"),
            String::new(),
        ),
        InitRow::new(
            format!("docs/arrows/{detail}"),
            arrow_created,
            "stub arrow document".to_owned(),
            String::new(),
        ),
        InitRow::new(
            format!("docs/intent/{seg}/{seg}-specs.md"),
            specs_created,
            String::new(),
            String::new(),
        ),
        InitRow::new(
            format!("docs/intent/{seg}/{seg}-design.md"),
            design_created,
            String::new(),
            String::new(),
        ),
        InitRow::new(
            "AGENTS.md".to_owned(),
            agents_created,
            lid_block,
            agents_kept_note.to_owned(),
        ),
        InitRow::new(
            "CLAUDE.md".to_owned(),
            claude_created,
            claude_link.to_owned(),
            String::new(),
        ),
    ];

    if json {
        let paths = |created: bool| -> Vec<&str> {
            rows.iter()
                .filter(|r| r.created == created)
                .map(|r| r.path.as_str())
                .collect()
        };
        // lid_init reports the canonical path, not the --root value as typed.
        let root =
            fs::canonicalize(&dir).with_context(|| format!("resolving {}", dir.display()))?;
        let out = serde_json::json!({
            "root": root.display().to_string(),
            "segment": seg,
            "files_created": paths(true),
            "files_kept": paths(false),
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        print_init_summary(&dir, &rows, agents_created);
    }

    Ok(ExitCode::SUCCESS)
}

/// Refuse before writing anything: a scaffold with an invalid segment ID or
/// prefix would not load, and `lidc check` would fail on it.
fn validate_init_ids(seg: &str, spec_prefix: &str, prefix_given: bool) -> Result<()> {
    lid_core::SegmentId::parse(seg).map_err(|e| {
        anyhow!("invalid --segment '{seg}': {e} (lowercase kebab-case, such as `core` or `payment-gateway`)")
    })?;
    if !lid_core::spec_ids::is_valid_prefix(spec_prefix) {
        // A segment such as `a--b` is a valid segment ID, but its upper-cased
        // default prefix is not.
        if !prefix_given {
            anyhow::bail!(
                "invalid --segment '{seg}': it gives the spec prefix '{spec_prefix}', which cannot start spec IDs; pass --spec-prefix, such as AUTH or PAYMENT-GATEWAY"
            );
        }
        anyhow::bail!(
            "invalid --spec-prefix '{spec_prefix}': spec IDs need upper-case groups, such as AUTH or PAYMENT-GATEWAY"
        );
    }
    Ok(())
}

fn print_init_summary(dir: &Path, rows: &[InitRow], agents_created: bool) {
    // Rows without a description do not need to line up, so a long
    // specs/design path does not push every description to the right.
    let width = rows
        .iter()
        .filter(|r| !r.note.is_empty())
        .map(|r| r.path.chars().count())
        .max()
        .unwrap_or(0)
        .max(36);
    println!("Initialized LID project at {}", dir.display());
    println!();
    println!("Created:");
    for row in rows.iter().filter(|r| r.created) {
        println!("{}", row.line(width));
    }
    if rows.iter().any(|r| !r.created) {
        println!();
        println!("Kept (already existed):");
        for row in rows.iter().filter(|r| !r.created) {
            println!("{}", row.line(width));
        }
    }
    println!();
    println!("Next:");
    if agents_created {
        println!("  edit AGENTS.md                    add project context above the LID block");
    }
    println!("  lidc check                        verify coherence");
    println!("  lidc status                       segment and spec summary");
}

/// One file in the `lidc init` summary.
struct InitRow {
    path: String,
    created: bool,
    note: String,
}

impl InitRow {
    fn new(path: String, created: bool, created_note: String, kept_note: String) -> Self {
        let note = if created { created_note } else { kept_note };
        Self {
            path,
            created,
            note,
        }
    }

    fn line(&self, width: usize) -> String {
        format!("  {:<width$} {}", self.path, self.note)
            .trim_end()
            .to_owned()
    }
}

fn discover_repo(root: Option<&Path>) -> Result<LidRepo> {
    let start = match root {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("reading the current directory")?,
    };
    LidRepo::discover(&start).map_err(|e| match e {
        e @ LidError::UnsupportedSchemaVersion { .. } => anyhow::Error::from(e),
        other => anyhow::Error::from(other).context(format!(
            "discovering a LID repo at or above {}",
            start.display()
        )),
    })
}

/// Warn when `lost-links` or `proven-coverage` is named in `--only` (`only`)
/// or `settings.checks` without its input: it reports nothing, which would
/// read as a pass.
fn warn_on_missing_evidence(
    only: Option<&BTreeSet<CheckId>>,
    settings: &lid_core::settings::ProjectSettings,
    args: &CheckArgs,
) {
    let named = |id: CheckId| match only {
        Some(only) => only.contains(&id),
        None => {
            settings.enable.contains(&id)
                || settings.checks.as_ref().is_some_and(|c| c.contains(&id))
        }
    };
    let has_base = args.base.is_some() || (!args.no_base && settings.base.is_some());
    if named(CheckId::LostLinks) && !has_base {
        eprintln!("warning: lost-links reports nothing without --base or settings.base");
    }
    let has_results =
        !args.results.is_empty() || (!args.no_results && !settings.results.is_empty());
    if named(CheckId::ProvenCoverage) && !has_results {
        eprintln!("warning: proven-coverage reports nothing without --results or settings.results");
    }
}

fn cmd_check(root: Option<&Path>, as_json: bool, args: &CheckArgs) -> Result<ExitCode> {
    let only = parse_only(&args.only)?;
    let repo = discover_repo(root)?;
    let settings = repo.settings();
    let fail_threshold: Severity = match &args.fail_on {
        Some(v) => v
            .parse()
            .map_err(|e: String| anyhow!("invalid --fail-on value: {e}"))?,
        None => settings.fail_on.unwrap_or(Severity::Error),
    };

    let mut findings = lid_core::settings::run_checks(&repo, only.as_ref());
    // settings.base and settings.results apply unless --only leaves their check out.
    let wants = |id: CheckId| only.as_ref().is_none_or(|o| o.contains(&id));
    let with_base = args.base.is_some()
        || (!args.no_base && wants(CheckId::LostLinks) && settings.base.is_some());
    let with_results = !args.results.is_empty()
        || (!args.no_results && wants(CheckId::ProvenCoverage) && !settings.results.is_empty());
    if let Some(rev) = &args.base {
        let lost = lid_core::lost_links::lost_links_since(&repo, rev)
            .with_context(|| format!("comparing with --base {rev}"))?;
        findings.extend(lost);
    } else if !args.no_base && wants(CheckId::LostLinks) {
        findings.extend(lid_core::settings::base_findings(&repo)?);
    }
    warn_on_missing_evidence(only.as_ref(), &settings, args);
    if args.results.is_empty() {
        if !args.no_results && wants(CheckId::ProvenCoverage) {
            findings.extend(lid_core::settings::results_findings(&repo)?);
        }
    } else {
        let cwd = std::env::current_dir().context("reading the working directory")?;
        findings.extend(
            lid_core::settings::results_from(&repo, &cwd, &args.results)
                .context("reading --results")?,
        );
    }

    if let Some(path) = &args.write_baseline {
        let baseline = Baseline::from_findings(&findings, &repo.root);
        let text = baseline.to_json().context("rendering the baseline")?;
        lid_core::edit::atomic_write(path, &text)
            .with_context(|| format!("writing baseline {}", path.display()))?;
        if as_json {
            println!("{}", written_baseline_json(path, findings.len()));
        } else {
            println!(
                "Wrote a baseline of {} findings to {}",
                findings.len(),
                path.display()
            );
        }
        return Ok(ExitCode::SUCCESS);
    }

    let mut reported = with_ids(findings, &repo.root);
    let mut summary = None;
    // An explicit --baseline is read from the working directory; the
    // project's settings.baseline from the project root.
    // `shown` is the path as given, so the report carries no root.
    let baseline_path = match (&args.baseline, args.no_baseline) {
        (Some(path), _) => Some((path.clone(), path.clone())),
        (None, false) => settings.baseline.map(|p| (repo.root.join(&p), p)),
        (None, true) => None,
    };
    if let Some((path, shown)) = &baseline_path {
        let baseline = read_baseline(path)?;
        let ran =
            lid_core::settings::checks_that_ran(&repo, only.as_ref(), with_base, with_results);
        let split = baseline.split_by(reported, |(_, f)| f, &repo.root, &ran);
        reported = split.new;
        summary = Some(json::BaselineSummary {
            path: shown.clone(),
            baselined: split.baselined,
            resolved: split.resolved,
        });
    }

    let any_at_or_above = reported.iter().any(|(_, f)| f.severity >= fail_threshold);
    if as_json {
        let rendered = json::render(&reported, &repo.root, summary.as_ref())
            .context("rendering JSON report")?;
        println!("{rendered}");
    } else {
        let findings: Vec<Finding> = reported.into_iter().map(|(_, f)| f).collect();
        let opts = RenderOptions::from_stdout();
        let rendered = markdown::render(&repo, &findings, opts);
        print!("{rendered}");
        // The resolved path, not `shown`: --write-baseline reads its path
        // from the working directory, which need not be the project root.
        if let (Some(b), Some((path, _))) = (&summary, &baseline_path) {
            println!(
                "baseline {}: {} findings baselined, {} recorded findings no longer occur",
                path.display(),
                b.baselined,
                b.resolved
            );
            if b.resolved > 0 {
                println!(
                    "run `lidc check --write-baseline {}` to shrink it",
                    path.display()
                );
            }
        }
    }

    Ok(if any_at_or_above {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn read_baseline(path: &Path) -> Result<Baseline> {
    let context = || format!("reading baseline {}", path.display());
    let text = fs::read_to_string(path).with_context(context)?;
    Baseline::parse(&text).with_context(context)
}

fn cmd_fix(root: Option<&Path>, as_json: bool, args: &FixArgs) -> Result<ExitCode> {
    let only = parse_only(&args.only)?;
    let repo = discover_repo(root)?;
    let findings = lid_core::settings::run_checks(&repo, only.as_ref());
    let planned = fix::fixes(&repo, &findings);
    if args.apply {
        // The error names the fixes written before the one that failed.
        fix::apply(&repo, &planned).context("writing fixes")?;
    }

    if as_json {
        let items: Vec<_> = planned
            .iter()
            .map(|f| {
                serde_json::json!({
                    "check": f.check.as_str(),
                    "spec": f.spec.as_str(),
                    "path": f.path_str(),
                    "line": f.line,
                    "from": fix::status_word(f.from),
                    "to": fix::status_word(f.to),
                    "title": f.title(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(
                &serde_json::json!({"applied": args.apply, "fixes": items})
            )?
        );
    } else if planned.is_empty() {
        println!("no fixes");
    } else {
        for f in &planned {
            println!(
                "{}:{}  {}  ({})",
                f.path.display(),
                f.line,
                f.title(),
                f.check
            );
        }
        if args.apply {
            println!("applied {} fixes", planned.len());
        } else {
            println!(
                "{} fixes; run `lidc fix --apply` to write them",
                planned.len()
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_stamp(root: Option<&Path>, as_json: bool, args: &StampArgs) -> Result<ExitCode> {
    let ids = args
        .ids
        .iter()
        .map(|raw| lid_core::SpecId::parse(raw).map_err(|e| anyhow!("{e}")))
        .collect::<Result<Vec<_>>>()?;
    let repo = discover_repo(root)?;
    let stamped = stamp::stamp(
        &repo,
        (!ids.is_empty()).then_some(ids.as_slice()),
        &args.verdict,
    )
    .context("stamping specs")?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&stamped)?);
    } else if stamped.stamped.is_empty() {
        println!("no specs to stamp; {} written", stamped.path.display());
    } else {
        for s in &stamped.stamped {
            println!("{}  {}  {}", s.id, s.hash, s.verdict);
        }
        println!(
            "stamped {} specs in {}",
            stamped.stamped.len(),
            stamped.path.display()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_status(root: Option<&Path>, as_json: bool) -> Result<ExitCode> {
    let repo = discover_repo(root)?;

    let mut by_status: BTreeMap<String, usize> = BTreeMap::new();
    for seg in repo.index.arrows.values() {
        let key = seg.status.as_str().to_owned();
        *by_status.entry(key).or_default() += 1;
    }
    let total_segments = repo.index.arrows.len();

    let all_specs: Vec<_> = repo.specs.iter().flat_map(|f| f.specs.iter()).collect();
    let total_specs = all_specs.len();
    let implemented = all_specs
        .iter()
        .filter(|s| s.status == SpecStatus::Implemented)
        .count();
    let open = all_specs
        .iter()
        .filter(|s| s.status == SpecStatus::Open)
        .count();
    let deferred = all_specs
        .iter()
        .filter(|s| s.status == SpecStatus::Deferred)
        .count();

    let drift_count = repo
        .index
        .arrows
        .values()
        .filter(|s| s.drift.is_some())
        .count();
    let next_count = repo
        .index
        .arrows
        .values()
        .filter(|s| s.next.is_some())
        .count();

    if as_json {
        let json = serde_json::json!({
            "root": repo.root,
            "schema_version": repo.index.schema_version,
            "segments": {
                "total": total_segments,
                "by_status": by_status,
            },
            "specs": {
                "total": total_specs,
                "implemented": implemented,
                "open": open,
                "deferred": deferred,
            },
            "drift_count": drift_count,
            "next_count": next_count,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&json).context("serialising status JSON")?
        );
    } else {
        println!(
            "LID repo: {}   schema v{}",
            repo.root.display(),
            repo.index.schema_version
        );
        println!();
        println!("Segments   {total_segments} total");
        for (status, count) in &by_status {
            println!("  {status:<12} {count}");
        }
        println!();
        let pct = (implemented * 100).checked_div(total_specs).unwrap_or(0);
        println!("Specs      {total_specs} total");
        println!(
            "  [x] {implemented} implemented   [ ] {open} open   [D] {deferred} deferred   ({pct} % covered)"
        );
        println!();
        println!(
            "Drift       {drift_count} segment{} {} drift notes",
            if drift_count == 1 { "" } else { "s" },
            if drift_count == 1 { "has" } else { "have" }
        );
        println!(
            "Next        {next_count} segment{} {} active next-work entries",
            if next_count == 1 { "" } else { "s" },
            if next_count == 1 { "has" } else { "have" }
        );
        println!();
        println!("Run `lidc check` for full coherence findings.");
    }

    Ok(ExitCode::SUCCESS)
}

fn cmd_decisions(root: Option<&Path>, as_json: bool, args: &DecisionsArgs) -> Result<ExitCode> {
    let repo = discover_repo(root)?;

    let scope_filter = args.scope.as_deref();
    if let Some(s) = scope_filter
        && s != "project"
        && s != "node"
    {
        anyhow::bail!("invalid --scope value '{s}': expected 'project' or 'node'");
    }

    let docs: Vec<_> = repo
        .decision_docs
        .iter()
        .filter(|d| match scope_filter {
            Some("project") => matches!(d.scope, DecisionScope::Project),
            Some("node") => matches!(d.scope, DecisionScope::Node { .. }),
            _ => true,
        })
        .collect();

    if as_json {
        let json = serde_json::json!(
            docs.iter()
                .map(|d| {
                    let (scope, segment) = match &d.scope {
                        DecisionScope::Project => ("project", None),
                        DecisionScope::Node { segment } => ("node", Some(segment.as_str())),
                    };
                    let mut obj = serde_json::json!({
                        "path": repo.display_path(&d.path),
                        "scope": scope,
                        "title": d.title,
                    });
                    if let Some(seg) = segment {
                        obj["segment"] = serde_json::json!(seg);
                    }
                    obj
                })
                .collect::<Vec<_>>()
        );
        println!(
            "{}",
            serde_json::to_string_pretty(&json).context("serialising decisions JSON")?
        );
        return Ok(ExitCode::SUCCESS);
    }

    let total = docs.len();
    println!("Decision documents   {total} total");
    println!();

    // Project-level first
    let project_docs: Vec<_> = docs
        .iter()
        .filter(|d| matches!(d.scope, DecisionScope::Project))
        .collect();
    if !project_docs.is_empty() {
        println!("Project  (docs/decisions/)");
        for d in &project_docs {
            let rel = d.path.strip_prefix(&repo.root).unwrap_or(&d.path);
            if d.title.is_empty() {
                println!("  {}", rel.display());
            } else {
                println!("  {:<48}  {}", rel.display().to_string(), d.title);
            }
        }
        println!();
    }

    // Per-node, grouped by segment
    let mut by_segment: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for d in docs
        .iter()
        .filter(|d| matches!(d.scope, DecisionScope::Node { .. }))
    {
        if let DecisionScope::Node { segment } = &d.scope {
            by_segment.entry(segment.as_str()).or_default().push(*d);
        }
    }
    for (segment, seg_docs) in &by_segment {
        println!("{segment}");
        for d in seg_docs {
            let rel = d.path.strip_prefix(&repo.root).unwrap_or(&d.path);
            if d.title.is_empty() {
                println!("  {}", rel.display());
            } else {
                println!("  {:<48}  {}", rel.display().to_string(), d.title);
            }
        }
        println!();
    }

    if total == 0 {
        println!("No decision documents found.");
        println!();
        println!(
            "Add docs to docs/decisions/ (project-level) or docs/intent/<node>/decisions/ (per-node)."
        );
    }

    Ok(ExitCode::SUCCESS)
}

/// What `--json --write-baseline` prints.
fn written_baseline_json(path: &Path, findings: usize) -> serde_json::Value {
    serde_json::json!({"baseline": {"path": path.to_string_lossy(), "findings": findings}})
}

fn parse_only(values: &[String]) -> Result<Option<BTreeSet<CheckId>>> {
    if values.is_empty() {
        return Ok(None);
    }
    let mut set = BTreeSet::new();
    for raw in values {
        let id: CheckId = raw
            .parse()
            .map_err(|e: String| anyhow!("invalid --only value: {e}"))?;
        set.insert(id);
    }
    Ok(Some(set))
}

// Its one test needs a non-UTF-8 path, which only Unix can build from bytes.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_non_utf8_baseline_path_is_printed_lossily() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"b\xff.json"));

        let v = written_baseline_json(path, 2);

        assert_eq!(v["baseline"]["path"], "b\u{fffd}.json");
        assert_eq!(v["baseline"]["findings"], 2);
    }
}
