---
prefix: CORE
---

# core specs

**LLD**: docs/intent/core/core-design.md

## Grammar and checks (checked against the reference model)

- [x] **CORE-001**: The system shall load as specs exactly the lines that match the spec-line grammar of docs/project-layout.md, skipping closed fences and HTML comments.
- [x] **CORE-002**: When a spec-shaped line does not match the grammar, the system shall report one spec-id-format error at that line.
- [x] **CORE-003**: When an ID is defined more than once, the system shall report one spec-id-format error per extra definition.
- [x] **CORE-004**: When an implemented spec has no test citation, the system shall report a coverage warning at the spec line.
- [x] **CORE-005**: When a test or code file cites an undefined ID, the system shall report a reverse-orphan error at the citation.
- [x] **CORE-006**: When the blocks graph has a cycle or a self-loop, the system shall report one dag error per cycle.
- [x] **CORE-035**: If the bold label of a spec-shaped line is not a valid spec line and neither ends in an all-digit segment nor starts with the file's prefix and a hyphen, then the system shall read the line as ordinary text and report no spec-id-format error for it.

## LID 1.4 alignment

- [x] **CORE-010**: Where a design doc declares `prefix:`, the system shall use it as the segment's effective spec prefix.
- [x] **CORE-011**: When the next spec ID of a specs file is requested, the system shall return an unused ID with the file's whole prefix, numbered at least the `next:` value its frontmatter records.
- [x] **CORE-012**: If a `@spec` mention sits inside a single-line Rust raw string, then the system shall not read it as a citation.
- [x] **CORE-018**: If a `@spec` mention sits on a line inside a string literal that spans lines, then the system shall not read it as a citation.
- [x] **CORE-013**: Where a subdirectory holds its own docs/arrows/index.yaml, the system shall not scan it as part of the enclosing project.
- [x] **CORE-014**: When an ID's longest-prefix owner is another spec file, the system shall report a spec-id-format warning at the ID.
- [x] **CORE-015**: If a `@spec` mention sits inside a code span in a comment, then the system shall not read it as a citation.
- [x] **CORE-036**: If a specs file's frontmatter `next:` is not a whole number, then the system shall report a spec-id-format error at that line, offer no next spec ID for the file, and refuse to add a spec to it.
- [x] **CORE-037**: When a spec is added with an ID numbered below its specs file's `next:` value, the system shall add it, leave `next:` unchanged, and return a warning naming the ID and the value.
- [x] **CORE-038**: When a spec is added to an existing specs file, the system shall refuse an ID that does not start with the file's effective prefix, the one the next spec ID uses.
- [x] **CORE-039**: When the system loads index.yaml with an entry it has to repair, the schema check shall report the repair at the line of the entry's key, or of its nearest enclosing key when the entry is missing.
- [x] **CORE-016**: While a specs file records `next:`, editor completion shall not offer a spec ID below it.
- [x] **CORE-017**: When a design doc's decisions table has only its header row, the system shall report an lld-decisions info, not a warning.
- [x] **CORE-019**: If a settings entry in index.yaml names an unknown check, an invalid severity or a baseline path outside the project, then the system shall ignore it and report it as a schema finding.

## Opt-in checks

- [x] **CORE-020**: Where a check is opt-in, the system shall run it only when `--only`, the `checks` parameter, `settings.checks` or `settings.enable` names it.
- [x] **CORE-021**: When ears-lint runs and a spec line does not start with The, When, While, Where or If, or has no obligation keyword, each matched ignoring case, the system shall report an ears-lint warning at the spec line.
- [x] **CORE-022**: When ears-lint runs and a spec line states more than one obligation, the system shall report an ears-lint warning that counts them at the spec line.
- [x] **CORE-023**: When ears-lint runs and a spec line uses a term listed in `settings.ears_lint.imprecise_terms`, ignoring case and trailing markers, the system shall report an ears-lint warning at the spec line.
- [x] **CORE-025**: Where settings.enable lists a check, the system shall run it in addition to the project's other checks, unless specific checks are requested.
- [x] **CORE-024**: When code-coverage runs and an implemented spec has no code citation, the system shall report a code-coverage warning at the spec line.
- [x] **CORE-026**: When the system compares a project with the project at a base revision, it shall report a lost-links warning for each spec implemented and cited by tests or code at the base that is now cited by neither and is either open, deferred or no longer defined, at its spec line or, when deleted, at the spec file that defined it.
- [x] **CORE-027**: When the system reads JUnit XML test results, it shall take every test case, in nested suites and across files, with its name, classname and file attributes unescaped, as failed when it holds a failure or error, skipped when it holds a skipped element, and passed otherwise, and shall report a file with no test case as an error.
- [x] **CORE-028**: When the system is given test results, it shall report a proven-coverage error for each implemented spec with a failing test case in a file that cites it, and a proven-coverage warning for each implemented, test-cited spec with no passing or failing test case in those files, at the spec line.
- [x] **CORE-029**: When the system stamps an implemented spec, it shall record in docs/arrows/stamps.yaml the spec's ID, a verdict and a hash of the spec's text with whitespace collapsed and of the block of each test citing it with each line trimmed and blank lines dropped, keeping the file's entries for other specs.
- [x] **CORE-030**: While docs/arrows/stamps.yaml exists, when a stamped spec is implemented and its hash differs from the recorded one, the system shall report a staleness warning at the spec line, and when a stamped spec is no longer defined or no longer implemented, a staleness warning at its stamp.
- [x] **CORE-031**: If docs/arrows/stamps.yaml cannot be read or parsed, or records an unsupported version, then the system shall report one staleness error located at the file.
- [x] **CORE-032**: Where index.yaml has schema_version 1, the system shall read spec files from docs/specs/ and design docs from docs/llds/, and check them as it checks a schema_version 2 project.
- [x] **CORE-033**: If settings.results in index.yaml names an absolute path or one with `..`, or settings.base is empty or starts with `-`, then the system shall ignore it and report it as a schema finding.
- [x] **CORE-034**: When a test citation sits above a test that a JUnit case of the same file names, proven-coverage shall judge the spec by that test's cases only, and otherwise by every case of the file, saying in a failure that it was matched by file.
