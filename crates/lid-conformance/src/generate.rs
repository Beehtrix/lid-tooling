//! Generators for whole LID projects.
//!
//! Wider than `lid-core/tests/common`: segment names that are prefixes of
//! each other (`task` / `task-tracker`, `prior-src` / `prior-srch`), a nested
//! segment, `blocks` edges that may form cycles, spec lines under several
//! sections, in fences and comments, near-miss spec lines, declared prefixes
//! that are right, wrong or absent, and citations from every kind of site.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use proptest::prelude::*;

/// A segment the generator can include.
#[derive(Debug, Clone, Copy)]
pub struct SegDef {
    pub id: &'static str,
    /// Folder under `docs/intent/`.
    pub folder: &'static str,
    pub parent: Option<usize>,
}

/// Where a generated project keeps its intent documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// `schema_version: 2`, the `docs/intent/` tree.
    Tree,
    /// `schema_version: 1`: `docs/specs/` and `docs/llds/`, with one segment's
    /// files elsewhere, found only through its arrow doc.
    Flat,
}

pub fn arb_layout() -> impl Strategy<Value = Layout> {
    prop_oneof![Just(Layout::Tree), Just(Layout::Flat)]
}

impl SegDef {
    /// The prefix the folder path implies: `payment/gateway` → `PAYMENT-GATEWAY`.
    pub fn derived_prefix(&self) -> String {
        self.folder.to_uppercase().replace('/', "-")
    }

    pub fn leaf(&self) -> &'static str {
        self.folder.rsplit('/').next().unwrap_or(self.folder)
    }

    pub fn specs_rel(&self) -> String {
        format!("docs/intent/{}/{}-specs.md", self.folder, self.leaf())
    }

    pub fn design_rel(&self) -> String {
        format!("docs/intent/{}/{}-design.md", self.folder, self.leaf())
    }

    /// The specs file's path in `layout`. In the flat layout the nested
    /// segment's files sit outside `docs/specs/` and `docs/llds/`, and
    /// `payment`'s specs file has no `-specs` suffix.
    pub fn specs_rel_in(&self, layout: Layout) -> String {
        match (layout, self.parent) {
            (Layout::Tree, _) => self.specs_rel(),
            (Layout::Flat, Some(_)) => format!("docs/{}/{}-specs.md", self.folder, self.leaf()),
            (Layout::Flat, None) if self.id == "payment" => "docs/specs/payment.md".to_owned(),
            (Layout::Flat, None) => format!("docs/specs/{}-specs.md", self.id),
        }
    }

    pub fn design_rel_in(&self, layout: Layout) -> String {
        match (layout, self.parent) {
            (Layout::Tree, _) => self.design_rel(),
            (Layout::Flat, Some(_)) => format!("docs/{}/{}-design.md", self.folder, self.leaf()),
            (Layout::Flat, None) => format!("docs/llds/{}.md", self.id),
        }
    }
}

pub const POOL: [SegDef; 7] = [
    SegDef {
        id: "core",
        folder: "core",
        parent: None,
    },
    SegDef {
        id: "task",
        folder: "task",
        parent: None,
    },
    SegDef {
        id: "task-tracker",
        folder: "task-tracker",
        parent: None,
    },
    SegDef {
        id: "prior-src",
        folder: "prior-src",
        parent: None,
    },
    SegDef {
        id: "prior-srch",
        folder: "prior-srch",
        parent: None,
    },
    SegDef {
        id: "payment",
        folder: "payment",
        parent: None,
    },
    SegDef {
        id: "gateway",
        folder: "payment/gateway",
        parent: Some(5),
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Implemented,
    Open,
    Deferred,
}

impl Status {
    pub fn marker(self) -> char {
        match self {
            Self::Implemented => 'x',
            Self::Open => ' ',
            Self::Deferred => 'D',
        }
    }
}

/// How a spec is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Proper,
    /// Inside a closed code fence: not a spec.
    Fenced,
    /// Inside a closed `<!-- -->` comment: not a spec.
    Commented,
    /// Meant as a spec but malformed: a `spec-id-format` error.
    Indented,
    StarBullet,
    UpperX,
    ColonInBold,
    LowercaseId,
    /// The ID without the bold: `- [x] AUTH-001: …`.
    Unbolded,
    /// A proper spec with the marker in backticks: ``- `[x]` **AUTH-001**: …``.
    Backticked,
    /// A mixed-case bold label (`**AUTH-001a**`): ordinary text, not a spec.
    MixedCaseLabel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Declared {
    /// `prefix:` equal to the path-derived prefix.
    Derived,
    /// `prefix:` that matches nothing.
    Wrong,
    /// No frontmatter.
    Absent,
}

#[derive(Debug, Clone)]
pub struct GenSpec {
    /// Index into [`POOL`] of the segment whose prefix the ID uses. Usually
    /// the owning segment; sometimes a foreign one.
    pub prefix_of: usize,
    pub number: u16,
    pub status: Status,
    pub section: u8,
    pub form: Form,
}

impl GenSpec {
    pub fn id(&self) -> String {
        spec_id(self.prefix_of, self.number)
    }
}

pub fn spec_id(prefix_of: usize, number: u16) -> String {
    format!("{}-{number:03}", POOL[prefix_of].derived_prefix())
}

/// The shape of a design doc's `## Decisions & Alternatives` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decisions {
    /// No section at all.
    Missing,
    /// The heading, with no table.
    HeadingOnly,
    /// A table with only its header row, as `lidc init` writes it.
    HeaderRow,
    /// A table with rows.
    Rows,
}

#[derive(Debug, Clone)]
pub struct GenSeg {
    pub pool: usize,
    pub declared: Declared,
    pub decisions: Decisions,
    pub specs: Vec<GenSpec>,
}

/// Where a citation is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// `src/cN.rs`, a code citation.
    Code,
    /// `tests/tN.rs`, a test by directory.
    TestDir,
    /// `src/gN_test.go`, a test by file name.
    TestSuffix,
    /// `pytests/test_pN.py`, a test by file-name prefix.
    TestPrefix,
    /// `evals/eN/case.yaml`, YAML under `evals`, a test.
    EvalYaml,
    /// `evals/eN.json` with `spec_ids`, a test.
    EvalJson,
    /// `tests/sN.rs`, the `@spec` inside a string literal: no citation.
    StringLiteral,
    /// `notes/nN.md`, Markdown outside the intent tree: ignored.
    Markdown,
    /// `src/dN.rs`, the `@spec` inside a code span in a doc comment: prose.
    DocCommentProse,
    /// `src/cN.rs` with a trailing comment after code.
    TrailingCode,
    /// `tests/mN.rs`: a `'"'` char literal, then a `"…"` string spanning
    /// lines with an `@spec` line inside (no citation), then a real `@spec`
    /// comment after the string closes (a test citation).
    MultiLineString,
}

#[derive(Debug, Clone)]
pub struct GenCitation {
    pub prefix_of: usize,
    pub number: u16,
    pub site: Site,
    /// A second ID on the same `@spec` line.
    pub also: Option<(usize, u16)>,
}

#[derive(Debug, Clone)]
pub struct GenProject {
    pub segs: Vec<GenSeg>,
    /// `blocks` edges between included segments, as indices into `segs`.
    pub blocks: Vec<(usize, usize)>,
    pub citations: Vec<GenCitation>,
}

impl GenProject {
    pub fn seg_by_pool(&self, pool: usize) -> Option<&GenSeg> {
        self.segs.iter().find(|s| s.pool == pool)
    }
}

fn arb_status() -> impl Strategy<Value = Status> {
    prop_oneof![
        Just(Status::Implemented),
        Just(Status::Open),
        Just(Status::Deferred)
    ]
}

fn arb_form() -> impl Strategy<Value = Form> {
    prop_oneof![
        8 => Just(Form::Proper),
        1 => Just(Form::Fenced),
        1 => Just(Form::Commented),
        1 => Just(Form::Indented),
        1 => Just(Form::StarBullet),
        1 => Just(Form::UpperX),
        1 => Just(Form::ColonInBold),
        1 => Just(Form::LowercaseId),
        1 => Just(Form::Unbolded),
        1 => Just(Form::Backticked),
        1 => Just(Form::MixedCaseLabel),
    ]
}

fn arb_declared() -> impl Strategy<Value = Declared> {
    prop_oneof![4 => Just(Declared::Derived), 1 => Just(Declared::Wrong), 2 => Just(Declared::Absent)]
}

fn arb_site() -> impl Strategy<Value = Site> {
    prop_oneof![
        3 => Just(Site::Code),
        3 => Just(Site::TestDir),
        1 => Just(Site::TestSuffix),
        1 => Just(Site::TestPrefix),
        1 => Just(Site::EvalYaml),
        1 => Just(Site::EvalJson),
        1 => Just(Site::StringLiteral),
        1 => Just(Site::Markdown),
        1 => Just(Site::DocCommentProse),
        1 => Just(Site::TrailingCode),
        1 => Just(Site::MultiLineString),
    ]
}

/// The segments to include, as a sorted list of pool indices, with a nested
/// segment always accompanied by its parent.
fn arb_members() -> impl Strategy<Value = Vec<usize>> {
    prop::collection::btree_set(0..POOL.len(), 1..=POOL.len()).prop_map(|set| {
        let mut v: Vec<usize> = set.into_iter().collect();
        for i in v.clone() {
            if let Some(p) = POOL[i].parent
                && !v.contains(&p)
            {
                v.push(p);
            }
        }
        v.sort_unstable();
        v
    })
}

pub fn arb_project() -> impl Strategy<Value = GenProject> {
    arb_members().prop_flat_map(|members| {
        let n = members.len();
        let segs = members
            .iter()
            .map(|&pool| {
                let spec = (
                    prop_oneof![6 => Just(pool), 1 => 0..POOL.len()],
                    1u16..6,
                    arb_status(),
                    0u8..3,
                    arb_form(),
                )
                    .prop_map(|(prefix_of, number, status, section, form)| GenSpec {
                        prefix_of,
                        number,
                        status,
                        section,
                        form,
                    });
                (
                    arb_declared(),
                    prop_oneof![
                        Just(Decisions::Missing),
                        Just(Decisions::HeadingOnly),
                        Just(Decisions::HeaderRow),
                        Just(Decisions::Rows),
                    ],
                    prop::collection::vec(spec, 0..6),
                )
                    .prop_map(move |(declared, decisions, specs)| GenSeg {
                        pool,
                        declared,
                        decisions,
                        specs,
                    })
            })
            .collect::<Vec<_>>();
        let pick = prop::sample::select(members.clone());
        let citation = (
            pick.clone(),
            1u16..7,
            arb_site(),
            prop::option::weighted(0.2, (pick, 1u16..7)),
        )
            .prop_map(|(prefix_of, number, site, also)| GenCitation {
                prefix_of,
                number,
                site,
                also,
            });
        (
            segs,
            prop::collection::vec((0..n, 0..n), 0..3),
            prop::collection::vec(citation, 0..10),
        )
            .prop_map(|(segs, blocks, citations)| GenProject {
                segs,
                blocks,
                citations,
            })
    })
}

// ── Writing ───────────────────────────────────────────────────────────

pub fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn spec_body(s: &GenSpec) -> String {
    let id = s.id();
    let m = s.status.marker();
    let text = format!("The system shall do thing {}.", s.number);
    match s.form {
        Form::Proper => format!("- [{m}] **{id}**: {text}\n"),
        Form::Fenced => format!("```markdown\n- [{m}] **{id}**: {text}\n```\n"),
        Form::Commented => format!("<!--\n- [{m}] **{id}**: {text}\n-->\n"),
        Form::Indented => format!("  - [{m}] **{id}**: {text}\n"),
        Form::StarBullet => format!("* [{m}] **{id}**: {text}\n"),
        Form::UpperX => format!("- [X] **{id}**: {text}\n"),
        Form::ColonInBold => format!("- [{m}] **{id}:** {text}\n"),
        Form::LowercaseId => format!("- [{m}] **{}**: {text}\n", id.to_lowercase()),
        Form::Unbolded => format!("- [{m}] {id}: {text}\n"),
        Form::Backticked => format!("- `[{m}]` **{id}**: {text}\n"),
        Form::MixedCaseLabel => format!("- [{m}] **{id}a** — {text}\n"),
    }
}

/// The arrow doc of `p.segs[i]` in `layout`.
fn arrow_doc(p: &GenProject, i: usize, layout: Layout) -> String {
    let flat = layout == Layout::Flat;
    let seg = &p.segs[i];
    let def = POOL[seg.pool];
    // The flat layout writes bare bullets with a note or a section
    // after the path, which must not become part of it, or for every
    // other pool segment (the nested one included, whose files only
    // its arrow doc finds) a references table with a header row, a
    // pending path, and a label naming two sections.
    if flat && seg.pool.is_multiple_of(2) {
        format!(
            "# {}\n\n## Overview\n\n## References\n\n| Artifact | Location |\n|---|---|\n| HLD sections | `docs/high-level-design.md` |\n| LLD | `{}` |\n| EARS specs | `{}` §Specs, pending `docs/specs/later-specs.md` |\n| Design spec | `docs/notes.md` |\n| Tests | (none yet) |\n",
            def.id,
            def.design_rel_in(layout),
            def.specs_rel_in(layout)
        )
    } else if flat {
        // After the first segment, a bullet-list arrow doc also lists
        // the previous segment's files, which then belong to both.
        let (shared_lld, shared_ears) = match i.checked_sub(1) {
            Some(j) => {
                let prev = POOL[p.segs[j].pool];
                (
                    format!("- `{}`\n", prev.design_rel_in(layout)),
                    format!("- `{}`\n", prev.specs_rel_in(layout)),
                )
            }
            None => (String::new(), String::new()),
        };
        format!(
            "# {}\n\n## Overview\n\n## References\n\n### LLD\n- {} (the design)\n{}\n### EARS\n- {} §Specs\n{}",
            def.id,
            def.design_rel_in(layout),
            shared_lld,
            def.specs_rel_in(layout),
            shared_ears
        )
    } else {
        format!(
            "# {}\n\n## Overview\n\n## References\n\n### LLD\n- `{}`\n\n### EARS\n- `{}`\n",
            def.id,
            def.design_rel_in(layout),
            def.specs_rel_in(layout)
        )
    }
}

pub fn write_project(root: &Path, p: &GenProject) {
    write_project_in(root, p, Layout::Tree);
}

pub fn write_project_in(root: &Path, p: &GenProject, layout: Layout) {
    let flat = layout == Layout::Flat;
    let mut index = format!("schema_version: {}\narrows:\n", if flat { 1 } else { 2 });
    for (i, seg) in p.segs.iter().enumerate() {
        let def = POOL[seg.pool];
        let blocks: Vec<&str> = p
            .blocks
            .iter()
            .filter(|(a, _)| *a == i)
            .map(|(_, b)| POOL[p.segs[*b].pool].id)
            .collect();
        let children: Vec<&str> = p
            .segs
            .iter()
            .filter(|s| POOL[s.pool].parent == Some(seg.pool))
            .map(|s| POOL[s.pool].id)
            .collect();
        writeln!(
            index,
            "  {}:\n    status: MAPPED\n    detail: {}/overview.md",
            def.id, def.id
        )
        .unwrap();
        if !blocks.is_empty() {
            writeln!(index, "    blocks: [{}]", blocks.join(", ")).unwrap();
        }
        // Schema 1 has no `parent` / `children`.
        if !children.is_empty() && !flat {
            writeln!(index, "    children: [{}]", children.join(", ")).unwrap();
        }
        if let Some(parent) = def.parent.filter(|_| !flat) {
            writeln!(index, "    parent: {}", POOL[parent].id).unwrap();
        }
        write(
            root,
            &format!("docs/arrows/{}/overview.md", def.id),
            &arrow_doc(p, i, layout),
        );
        let section = match seg.decisions {
            Decisions::Missing => "",
            Decisions::HeadingOnly => "## Decisions & Alternatives\n",
            Decisions::HeaderRow => {
                "## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n"
            }
            Decisions::Rows => {
                "## Decisions & Alternatives\n\n| Decision | Chosen | Alternatives | Rationale |\n| --- | --- | --- | --- |\n| Storage | Files | A database | Simple |\n"
            }
        };
        write(
            root,
            &def.design_rel_in(layout),
            &format!("# {} design\n\n## Overview\n\n{section}", def.id),
        );

        let mut specs = match seg.declared {
            Declared::Derived => format!("---\nprefix: {}\n---\n\n", def.derived_prefix()),
            Declared::Wrong => "---\nprefix: ZZ\n---\n\n".to_owned(),
            Declared::Absent => String::new(),
        };
        writeln!(specs, "# {} specs\n", def.id).unwrap();
        for section in 0..3u8 {
            let in_section: Vec<&GenSpec> =
                seg.specs.iter().filter(|s| s.section == section).collect();
            if in_section.is_empty() {
                continue;
            }
            writeln!(specs, "## Section {section}\n").unwrap();
            for s in in_section {
                specs.push_str(&spec_body(s));
            }
            specs.push('\n');
        }
        write(root, &def.specs_rel_in(layout), &specs);
    }
    write(root, "docs/arrows/index.yaml", &index);

    for (n, c) in p.citations.iter().enumerate() {
        write_citation(root, n, c);
    }
}

fn write_citation(root: &Path, n: usize, c: &GenCitation) {
    let mut ids = spec_id(c.prefix_of, c.number);
    if let Some((pre, num)) = c.also {
        ids = format!("{ids}, {}", spec_id(pre, num));
    }
    let (rel, body) = match c.site {
        Site::Code => (
            format!("src/c{n}.rs"),
            format!("// @spec {ids}\nfn f{n}() {{}}\n"),
        ),
        Site::TrailingCode => (
            format!("src/c{n}.rs"),
            format!("fn f{n}() {{}} // @spec {ids} — prose after the list\n"),
        ),
        Site::TestDir => (
            format!("tests/t{n}.rs"),
            format!("// @spec {ids}\n#[test]\nfn t{n}() {{}}\n"),
        ),
        Site::TestSuffix => (
            format!("src/g{n}_test.go"),
            format!("// @spec {ids}\nfunc TestG{n}() {{}}\n"),
        ),
        Site::TestPrefix => (
            format!("pytests/test_p{n}.py"),
            format!("# @spec {ids}\ndef test_p{n}():\n    pass\n"),
        ),
        Site::EvalYaml => (
            format!("evals/e{n}/case.yaml"),
            format!("# @spec {ids}\nprompt: do it\n"),
        ),
        Site::EvalJson => {
            let arr = ids
                .split(", ")
                .map(|i| format!("\"{i}\""))
                .collect::<Vec<_>>()
                .join(", ");
            (
                format!("evals/e{n}.json"),
                format!("{{\n  \"evals\": [\n    {{ \"spec_ids\": [{arr}] }}\n  ]\n}}\n"),
            )
        }
        Site::StringLiteral => (
            format!("tests/s{n}.rs"),
            format!(
                "#[test]\nfn s{n}() {{\n    let fixture = \"// @spec {ids}\";\n    assert!(!fixture.is_empty());\n}}\n"
            ),
        ),
        Site::MultiLineString => (
            format!("tests/m{n}.rs"),
            format!(
                "#[test]\nfn m{n}() {{\n    let quote = '\"';\n    let fixture = \"a string\n// @spec {ids}\n\";\n    // @spec {ids}\n    assert!(!fixture.contains(quote));\n}}\n"
            ),
        ),
        Site::Markdown => (format!("notes/n{n}.md"), format!("See @spec {ids}.\n")),
        Site::DocCommentProse => (
            format!("src/d{n}.rs"),
            format!("/// Cite a spec by writing `@spec {ids}` above it.\nfn d{n}() {{}}\n"),
        ),
    };
    write(root, &rel, &body);
}
