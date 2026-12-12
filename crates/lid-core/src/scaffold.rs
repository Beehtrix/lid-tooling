use std::path::{Path, PathBuf};

/// Derive the canonical spec-ID prefix from a segment's position in the design tree.
///
/// Following the LID 1.2.0 path-coherent convention: a spec at
/// `docs/intent/{parent}/{seg}/` should declare `prefix: PARENT-SEG`.
/// When there is no parent the prefix is simply the uppercased segment name.
///
/// This is the default used by all scaffolding code when no explicit prefix is
/// supplied.
#[must_use]
pub fn path_derived_prefix(parent: Option<&str>, segment_id: &str) -> String {
    match parent {
        None => segment_id.to_uppercase(),
        Some(p) => format!("{}-{}", p.to_uppercase(), segment_id.to_uppercase()),
    }
}

/// Suggest a spec-ID prefix by inferring the project's existing namespace.
///
/// Strategy:
/// 1. Collect the first hyphen-delimited component of every existing prefix
///    (e.g. `USH` from `USH-AUTH`).
/// 2. If one namespace accounts for a strict majority of the existing
///    prefixes, return `{NAMESPACE}-{SEGMENT_UPPER}`.
/// 3. Otherwise return `{SEGMENT_UPPER}` (uppercase segment name).
///
/// This is a utility for callers that want to mirror a project's established
/// namespace convention (e.g. `USH-*`). Scaffolding uses [`path_derived_prefix`]
/// instead, which is coherent with the path-coherent-prefix check.
#[must_use]
pub fn suggest_prefix(segment_id: &str, existing_prefixes: &[&str]) -> String {
    let segment_upper = segment_id.to_uppercase();

    if existing_prefixes.is_empty() {
        return segment_upper;
    }

    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for p in existing_prefixes {
        if let Some(ns) = p.split('-').next()
            && !ns.is_empty()
        {
            *counts.entry(ns).or_insert(0) += 1;
        }
    }

    if let Some((ns, &cnt)) = counts.iter().max_by_key(|(_, c)| *c)
        && cnt * 2 > existing_prefixes.len()
    {
        return format!("{ns}-{segment_upper}");
    }

    segment_upper
}

/// Create the intent-directory scaffold for a new segment.
///
/// When `parent` is provided the files are created under the parent's intent
/// folder: `docs/intent/{parent}/{seg}/`. Otherwise they go at the flat
/// top-level location: `docs/intent/{seg}/`.
///
/// Creates, when missing:
/// - `docs/intent/[{parent}/]{seg}/`
/// - `…/{seg}-specs.md`  — empty spec list with `prefix:` frontmatter
/// - `…/{seg}-design.md` — design stub with an empty `Decisions & Alternatives` table
///
/// Existing files are never overwritten, so hand-written specs survive a
/// re-scaffold. Returns only the paths it wrote (empty when both existed).
///
/// # Errors
///
/// Returns an I/O error if any directory or file operation fails.
pub fn scaffold_intent_dir(
    root: &Path,
    parent: Option<&str>,
    segment_id: &str,
    spec_prefix: &str,
) -> Result<Vec<PathBuf>, std::io::Error> {
    let intent_dir = match parent {
        Some(p) => root.join("docs").join("intent").join(p).join(segment_id),
        None => root.join("docs").join("intent").join(segment_id),
    };
    crate::edit::ensure_within(root, &intent_dir)?;
    std::fs::create_dir_all(&intent_dir)?;

    let files = [
        (
            intent_dir.join(format!("{segment_id}-specs.md")),
            specs_stub(segment_id, spec_prefix),
        ),
        (
            intent_dir.join(format!("{segment_id}-design.md")),
            design_stub(segment_id),
        ),
    ];

    let mut written = Vec::new();
    for (path, content) in files {
        // create_new makes "skip if present" atomic rather than check-then-write.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                std::io::Write::write_all(&mut f, content.as_bytes())?;
                written.push(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(written)
}

/// Whether anything — a file, a directory, or a symlink, even a dangling
/// one — already sits at `path`. `Path::exists` follows links, so it calls a
/// dangling link absent and the write or symlink that follows then fails.
fn entry_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Create a stub arrow doc at `docs/arrows/{detail}` if it does not already exist.
///
/// The stub includes `## References` bullets pointing at the intent files so
/// that `lidc check` does not flag the design doc as an orphan.
///
/// When `parent` is provided, the intent-file paths in the stub use the nested
/// layout (`docs/intent/{parent}/{seg}/`) instead of the flat layout.
///
/// Returns `Some(path)` when the file was created, `None` when it already existed.
///
/// # Errors
///
/// Returns an I/O error if any directory or file operation fails.
pub fn scaffold_arrow_doc(
    root: &Path,
    detail: &str,
    segment_id: &str,
    parent: Option<&str>,
) -> Result<Option<PathBuf>, std::io::Error> {
    let arrow_path = root.join("docs").join("arrows").join(detail);
    if entry_exists(&arrow_path) {
        return Ok(None);
    }
    crate::edit::ensure_within(root, &arrow_path)?;
    if let Some(arrow_parent) = arrow_path.parent() {
        std::fs::create_dir_all(arrow_parent)?;
    }
    std::fs::write(&arrow_path, arrow_doc_stub(segment_id, parent))?;
    Ok(Some(arrow_path))
}

// The stub texts below are the one copy every Rust front end scaffolds from
// (`lidc init`, `lid_init`, `lid_add_segment`, `lid_append_to_design_doc`).
// VS Code's Initialize Project keeps a TypeScript copy; both are compared
// with `tests/fixtures/scaffold-stubs.json`.

/// A new segment's `{seg}-specs.md`: the `prefix:` frontmatter and a title.
#[must_use]
pub fn specs_stub(segment_id: &str, spec_prefix: &str) -> String {
    format!("---\nprefix: {spec_prefix}\n---\n\n# {segment_id} specs\n")
}

/// A new segment's `{seg}-design.md`: an Overview to fill in and the
/// `Decisions & Alternatives` table `lld-decisions` reads, header only.
#[must_use]
pub fn design_stub(segment_id: &str) -> String {
    format!(
        "# {segment_id} design\n\n\
         ## Overview\n\n\
         <!-- Describe the design for {segment_id} here. -->\n\n\
         ## Decisions & Alternatives\n\n\
         | Decision | Chosen | Alternatives | Rationale |\n\
         | --- | --- | --- | --- |\n"
    )
}

/// A new segment's arrow doc, whose `## References` point at its intent
/// files under `docs/intent/[{parent}/]{seg}/`.
#[must_use]
pub fn arrow_doc_stub(segment_id: &str, parent: Option<&str>) -> String {
    let title = segment_id.replace('-', " ");
    let intent_prefix = match parent {
        Some(p) => format!("docs/intent/{p}/{segment_id}/{segment_id}"),
        None => format!("docs/intent/{segment_id}/{segment_id}"),
    };
    format!(
        "# {title}\n\n\
         ## Overview\n\n\
         <!-- Describe the {segment_id} segment here. -->\n\n\
         ## References\n\n\
         ### LLD\n\
         - `{intent_prefix}-design.md`\n\n\
         ### EARS\n\
         - `{intent_prefix}-specs.md`\n"
    )
}

/// The `linked-intent-dev` plugin version the scaffolded instruction file
/// conforms to, stamped into its `## LID` block.
pub const LID_VERSION: &str = "1.4.7";

/// The upstream LID instruction-file template (`agents-md-template.md` at
/// the version above), rendered for Full mode with no workflow-doc decline.
/// `@LID_VERSION@` and `@ARROWS_ROW@` are filled in by
/// [`scaffold_instruction_files`].
const AGENTS_MD_TEMPLATE: &str = include_str!("../templates/agents-md-template.md");

/// Navigation row included only when `docs/arrows/` exists.
const ARROWS_ROW: &str = "| Arrow of intent overlay | `docs/arrows/index.yaml` and per-segment docs in `docs/arrows/` |\n";

/// Whether an instruction file's `text` already holds the LID block: the
/// `## LID` heading the upstream template opens it with, or its
/// `## Linked-Intent Development` section.
#[must_use]
pub fn has_lid_block(text: &str) -> bool {
    text.lines()
        .map(str::trim_end)
        .any(|l| l == "## LID" || l.starts_with("## Linked-Intent Development"))
}

/// Render the instruction file for the project at `root`.
fn render_agents_md(root: &Path) -> String {
    let arrows_row = if root.join("docs").join("arrows").is_dir() {
        ARROWS_ROW
    } else {
        ""
    };
    AGENTS_MD_TEMPLATE
        .replace("@LID_VERSION@", LID_VERSION)
        .replace("@ARROWS_ROW@", arrows_row)
}

/// Create `AGENTS.md` and `CLAUDE.md` instruction files at `root`.
///
/// `AGENTS.md` follows the upstream LID instruction-file template
/// (`linked-intent-dev` [`LID_VERSION`]), declaring `lidc check` as the
/// project's coherence check.
///
/// On Unix `CLAUDE.md` is a symlink pointing at `AGENTS.md`; on other
/// platforms it is a one-line `@AGENTS.md` import file. Both files are
/// skipped if they already exist (idempotent).
///
/// Returns the paths of files actually written (0–2 entries).
///
/// # Errors
///
/// Returns an I/O error if any file or symlink operation fails.
pub fn scaffold_instruction_files(root: &Path) -> Result<Vec<PathBuf>, std::io::Error> {
    let agents_path = root.join("AGENTS.md");
    let claude_path = root.join("CLAUDE.md");
    let mut created = Vec::new();

    if !entry_exists(&agents_path) {
        crate::edit::ensure_within(root, &agents_path)?;
        std::fs::write(&agents_path, render_agents_md(root))?;
        created.push(agents_path.clone());
    }

    if !entry_exists(&claude_path) {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("AGENTS.md", &claude_path)?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&claude_path, "@AGENTS.md\n")?;
        }
        created.push(claude_path);
    }

    Ok(created)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn path_derived_prefix_no_parent_uppercases_segment() {
        assert_eq!(path_derived_prefix(None, "auth"), "AUTH");
        assert_eq!(
            path_derived_prefix(None, "shortener-core"),
            "SHORTENER-CORE"
        );
    }

    #[test]
    fn path_derived_prefix_with_parent_joins_with_hyphen() {
        assert_eq!(path_derived_prefix(Some("peval"), "run"), "PEVAL-RUN");
        assert_eq!(
            path_derived_prefix(Some("checkout"), "payment"),
            "CHECKOUT-PAYMENT"
        );
    }

    #[test]
    fn suggest_prefix_no_existing_returns_segment_upper() {
        assert_eq!(suggest_prefix("auth", &[]), "AUTH");
        assert_eq!(suggest_prefix("store-interface", &[]), "STORE-INTERFACE");
    }

    #[test]
    fn suggest_prefix_majority_namespace_prepended() {
        let existing = ["USH-AUTH", "USH-API", "USH-ANLY", "USH-CORE"];
        assert_eq!(suggest_prefix("billing", &existing), "USH-BILLING");
        assert_eq!(
            suggest_prefix("rate-limiter", &existing),
            "USH-RATE-LIMITER"
        );
    }

    #[test]
    fn suggest_prefix_no_majority_falls_back_to_upper() {
        let existing = ["USH-AUTH", "FOO-BAR", "BAZ-QUX"];
        assert_eq!(suggest_prefix("billing", &existing), "BILLING");
    }

    #[test]
    fn suggest_prefix_single_existing_uses_its_namespace() {
        assert_eq!(suggest_prefix("payments", &["USH-AUTH"]), "USH-PAYMENTS");
    }

    #[test]
    fn scaffold_intent_dir_creates_files() {
        let dir = tempfile::tempdir().unwrap();
        let written = scaffold_intent_dir(dir.path(), None, "auth", "USH-AUTH").unwrap();
        assert_eq!(written.len(), 2, "{written:?}");
        let (specs, design) = (&written[0], &written[1]);
        assert!(specs.exists());
        assert!(design.exists());
        let specs_content = std::fs::read_to_string(specs).unwrap();
        assert!(specs_content.contains("prefix: USH-AUTH"));
        let design_content = std::fs::read_to_string(design).unwrap();
        assert_eq!(
            design_content,
            "# auth design\n\n\
             ## Overview\n\n\
             <!-- Describe the design for auth here. -->\n\n\
             ## Decisions & Alternatives\n\n\
             | Decision | Chosen | Alternatives | Rationale |\n\
             | --- | --- | --- | --- |\n"
        );
    }

    #[test]
    fn scaffolded_decisions_table_takes_rows_appended_below_it() {
        let dir = tempfile::tempdir().unwrap();
        let written = scaffold_intent_dir(dir.path(), None, "auth", "AUTH").unwrap();
        let design = &written[1];
        let scaffolded = std::fs::read_to_string(design).unwrap();
        assert_eq!(
            crate::parse::markdown::parse_lld(&scaffolded, design)
                .decisions
                .len(),
            0
        );

        let filled = format!("{scaffolded}| Store | Redis | Postgres | latency |\n");
        let lld = crate::parse::markdown::parse_lld(&filled, design);
        assert_eq!(lld.decisions.len(), 1);
        assert_eq!(lld.decisions[0].decision, "Store");
        assert_eq!(lld.decisions[0].chosen, "Redis");
    }

    #[test]
    fn scaffold_intent_dir_keeps_existing_files_and_returns_only_new_ones() {
        let dir = tempfile::tempdir().unwrap();
        let intent = dir.path().join("docs/intent/auth");
        std::fs::create_dir_all(&intent).unwrap();
        std::fs::write(intent.join("auth-specs.md"), "hand written\n").unwrap();

        let written = scaffold_intent_dir(dir.path(), None, "auth", "AUTH").unwrap();

        assert_eq!(written, vec![intent.join("auth-design.md")]);
        assert_eq!(
            std::fs::read_to_string(intent.join("auth-specs.md")).unwrap(),
            "hand written\n"
        );
        assert_eq!(
            scaffold_intent_dir(dir.path(), None, "auth", "AUTH").unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn scaffold_arrow_doc_creates_file_with_references() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
        let created = scaffold_arrow_doc(dir.path(), "auth/overview.md", "auth", None).unwrap();
        assert!(created.is_some());
        let content = std::fs::read_to_string(created.unwrap()).unwrap();
        assert!(content.contains("docs/intent/auth/auth-design.md"));
        assert!(content.contains("docs/intent/auth/auth-specs.md"));
    }

    #[test]
    fn scaffold_instruction_files_creates_both() {
        let dir = tempfile::tempdir().unwrap();
        let created = scaffold_instruction_files(dir.path()).unwrap();
        assert_eq!(created.len(), 2);
        let agents = dir.path().join("AGENTS.md");
        assert!(agents.exists());
        let content = std::fs::read_to_string(&agents).unwrap();
        assert!(content.contains("Memory vs. intent."));
        assert!(content.contains("Version: 1.4.7"));
        assert!(dir.path().join("CLAUDE.md").exists());
    }

    /// The stubs match `tests/fixtures/scaffold-stubs.json`, which VS Code's
    /// copy of them is tested against too (`init-scaffold.test.ts`), so the
    /// two front ends scaffold the same files.
    #[test]
    fn the_stubs_match_the_shared_fixture() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scaffold-stubs.json");
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let seg = fixture["segment"].as_str().unwrap();
        let prefix = fixture["prefix"].as_str().unwrap();
        assert_eq!(specs_stub(seg, prefix), fixture["specs"].as_str().unwrap());
        assert_eq!(design_stub(seg), fixture["design"].as_str().unwrap());
        assert_eq!(
            arrow_doc_stub(seg, None),
            fixture["arrow"].as_str().unwrap()
        );
    }

    #[test]
    fn the_scaffolded_instruction_file_has_the_lid_block() {
        let dir = tempfile::tempdir().unwrap();
        assert!(has_lid_block(&render_agents_md(dir.path())));
        assert!(has_lid_block(
            "# Project\n\nNotes.\n\n## LID\n- Mode: Full\n"
        ));
        assert!(!has_lid_block("# Project\n\nWe use LID here.\n### LID\n"));
    }

    fn scaffolded_agents_md(with_arrows: bool) -> String {
        let dir = tempfile::tempdir().unwrap();
        if with_arrows {
            std::fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
        }
        scaffold_instruction_files(dir.path()).unwrap();
        std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap()
    }

    #[test]
    fn scaffold_instruction_files_has_update_lid_markers() {
        let content = scaffolded_agents_md(true);
        assert!(content.contains("## Linked-Intent Development (MANDATORY)"));
        assert!(content.contains("`linked-intent-dev` skill"));
        assert!(content.contains(
            "https://raw.githubusercontent.com/jszmajda/lid/v1.4.7/plugins/linked-intent-dev/skills/update-lid/references/workflow-doc.md"
        ));
    }

    #[test]
    fn lid_block_is_full_mode_at_lid_version_without_scope_or_decline() {
        let content = scaffolded_agents_md(true);
        assert!(
            content.starts_with("## LID\n- Mode: Full\n- Version: 1.4.7\n\n## Linked-Intent"),
            "{content}"
        );
        assert!(!content.contains("- Workflow doc: declined\n"));
        assert!(!content.contains("## LID Scope"));
    }

    #[test]
    fn template_placeholders_are_all_substituted() {
        for content in [scaffolded_agents_md(true), scaffolded_agents_md(false)] {
            for leftover in [
                "@LID_VERSION@",
                "@ARROWS_ROW@",
                "{Full|Scoped}",
                "{Version}",
                "{linked-intent-dev plugin version}",
                "## LID Directives",
            ] {
                assert!(!content.contains(leftover), "found `{leftover}`");
            }
        }
    }

    #[test]
    fn arrows_row_follows_presence_of_docs_arrows() {
        let row = "| Arrow of intent overlay | `docs/arrows/index.yaml` and per-segment docs in `docs/arrows/` |\n\n### Terminology";
        assert!(scaffolded_agents_md(true).contains(row));
        let without = scaffolded_agents_md(false);
        assert!(!without.contains("Arrow of intent overlay"));
        assert!(without.contains("`docs/intent/<segment>/decisions/` |\n\n### Terminology"));
    }

    #[test]
    fn tooling_section_declares_lidc_check() {
        let content = scaffolded_agents_md(true);
        let tooling = content.split("## LID Tooling").nth(1).unwrap();
        assert!(tooling.contains("- **Coherence check**: `lidc check`"));
        assert!(!content.contains("coherence-check.mjs"));
    }

    #[cfg(unix)]
    #[test]
    fn scaffold_instruction_files_claude_is_symlink() {
        let dir = tempfile::tempdir().unwrap();
        scaffold_instruction_files(dir.path()).unwrap();
        let meta = std::fs::symlink_metadata(dir.path().join("CLAUDE.md")).unwrap();
        assert!(meta.file_type().is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn scaffold_instruction_files_does_not_write_through_a_dangling_agents_md_link() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let agents = dir.path().join("AGENTS.md");
        std::os::unix::fs::symlink(outside.path().join("AGENTS.md"), &agents).unwrap();
        let created = scaffold_instruction_files(dir.path()).unwrap();
        assert!(!created.contains(&agents));
        assert!(
            std::fs::symlink_metadata(&agents)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[test]
    fn scaffold_instruction_files_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let first = scaffold_instruction_files(dir.path()).unwrap();
        assert_eq!(first.len(), 2);
        let second = scaffold_instruction_files(dir.path()).unwrap();
        assert_eq!(second.len(), 0);
    }

    #[test]
    fn scaffold_arrow_doc_skips_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs/arrows")).unwrap();
        let path = dir.path().join("docs/arrows/existing.md");
        std::fs::write(&path, "existing content").unwrap();
        let result = scaffold_arrow_doc(dir.path(), "existing.md", "seg", None).unwrap();
        assert!(result.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing content");
    }
}
