# Changelog

All notable changes to lid-tooling are documented here.
lid-tooling follows its own [semantic versioning](https://semver.org/) independent
of the upstream LID project. `PATCH` increments are tooling-only fixes.

## [Unreleased]

### Security

- lid-mcp could return the contents of a file outside the project, or of an in-project hidden file such as `.env`,
  through a symlinked `docs/arrows/index.yaml`, `docs/arrows/stamps.yaml` or `docs/arrows` folder: a target that did
  not parse was quoted in the error every tool call returned, and a valid outside index was served as the project's.
  Both files must now resolve inside the project and not to a hidden file; otherwise loading fails naming only the path.
- lid-mcp's file confinement could be bypassed through symlinks planted in the project (0.5.0). A visible symlink to a
  hidden file or directory (`docs/notes.md -> ../.env`, `docs/gitdir -> ../.git`) made `lid_read_file` and
  `lid_get_decision` return the hidden file; the hidden-component check now runs on the resolved path. A dangling
  symlink let `lid_add_segment` and `lid_init` create files outside the project, and `lid_init` wrote `AGENTS.md`
  and `index.yaml` with no check at all; every scaffold write is now checked and a dangling symlink is refused.
  If you ran 0.5.0 against an untrusted checkout, look for unexpected `AGENTS.md`, `index.yaml` or `overview.md`
  files outside your projects, and rotate secrets kept in in-project hidden files such as `.env`.
- A design doc or specs file that was a symlink to a hidden file (`.env`) let `lid_append_to_design_doc`,
  `lid_update_spec_text` and `lid_update_spec_status` copy the secret into a visible file, which the read
  tools then returned. Such writes are now refused.
- LID discovery could load Markdown from outside the project. A schema-1 arrow-doc reference such as
  `../other/x.md` passed a lexical containment check, and every directory walk followed symlinks, so
  `lid_search`, `lid_list_specs` and `lid_get_segment` returned spec lines of files `lid_read_file` refuses.
  A file or directory is now loaded only when its resolved path is inside the project and not hidden.

### Added

- `path-coherent-prefix` warns when the design docs in one `docs/intent/` folder declare different prefixes, naming
  each doc and its prefix. None of them applied, and the folder path's prefix was used without a word.
- Arrow-doc references written as a table under `## References` (`| LLD | `docs/llds/x.md` |`) are read like the
  bullet lists, by the row's first column (`HLD`, `LLD`/`design`, `EARS`/`spec`, `Tests`/`Eval`, `Code`/`Source`), so
  `orphan` and `reference-coherence` see them and the editor links them. A path after "pending" is not a reference yet.
- `settings.results` (JUnit XML paths or globs, relative to the project root) and `settings.base` (a git revision) in
  `index.yaml`, read by `lidc check`, `lid_check` and `lid-lsp`, so the editor shows failing tests (`proven-coverage`)
  and lost links (`lost-links`) too. Explicit `--results`/`--base` (or `results`/`base` on `lid_check`) win;
  `--no-results` and `--no-base` turn the settings off, as does an `--only` or `checks` that leaves out their check.
  Results or a revision that cannot be read are errors in all three; `lid-lsp` shows the other findings too.
- `schema_version: 1` projects (LID 1.0 and 1.1's flat `docs/specs/` and `docs/llds/` layout) load and are checked
  like version 2 ones, instead of being refused. Adding a segment or creating a design doc still needs version 2.
- `lidc stamp [ID…] [--verdict TEXT]` (and the `lid_stamp` MCP tool) records, in `docs/arrows/stamps.yaml`, a hash
  of each implemented spec's text and of the block of every test citing it, with a verdict. A new `staleness` check
  (on by default, silent without the file) warns when a stamped spec or one of its test blocks has changed since,
  and when a stamp's spec is gone or no longer `[x]`. Moving or re-indenting a test keeps its hash; no git is needed.
  A stamps file that changed while `lidc stamp` ran (another run, say) is not overwritten: the command fails and
  can be run again.
- `lidc check --results GLOB` (and `results` on `lid_check`) reads JUnit XML test results and reports, as
  `proven-coverage` findings, each `[x]` spec whose citing tests fail (error) or have no passing result, being
  skipped or never run (warning). Test cases are joined to cited test files by their `file` attribute, or by
  `classname` when there is none (a cargo-nextest binary ID `CRATE::BIN` names `CRATE/tests/BIN.rs`). A glob searches hidden and ignored directories but not `.git` or `node_modules`
  unless it names them.
- `lidc check --base REV` (and `base` on `lid_check`) compares the project with the same project at a git revision
  and reports, as `lost-links` warnings, specs that were `[x]` and cited there but are now `[ ]`, `[D]` or deleted
  and cited by nothing, so flipping a marker or deleting a spec with its citations no longer silences the checks.
  The revision is read with `git archive`; the repository is not changed.
- Two opt-in checks, which run only when named in `--only`, the `checks` parameter, `settings.checks` or
  `settings.enable`:
  `ears-lint` reports a spec line that is not in an EARS form, states more than one `shall`, or uses a term listed in
  the new `settings.ears_lint.imprecise_terms`; `code-coverage` reports an `[x]` spec that no code cites (a test
  citation alone does not count). Checks that are not opt-in run by default, as before.
- A `settings:` block in `index.yaml` sets the project's default `checks` (and `enable`, to add opt-in ones), `fail_on` level and `baseline` file, read by
  `lidc check`, `lidc fix`, `lid_check`, `lid_fix` and `lid-lsp`, so the editor's diagnostics and status count match
  the CI gate. Flags and tool parameters still override it; `lidc check --no-baseline` ignores the baseline. An entry
  that cannot be used is ignored and reported as a `schema` error.
- `lidc fix` and the `lid_fix` MCP tool list the spec-marker changes that resolve current `spec-status-counts` and
  `coverage` findings, the quick fixes `lid-lsp` offers, and write them with `--apply` / `apply: true`.
- `lidc check --baseline FILE` reports and gates on only the findings a baseline does not record, and
  `--write-baseline FILE` records the current ones, so a project with existing findings can turn the gate on and
  fix them over time. A finding that moves to another line, or whose message is reworded (except an `ears-lint` one),
  stays baselined. `lid_check` takes the same file as `baseline`.
  fix them over time. A finding that moves to another line, or whose message is reworded, stays baselined. `lid_check` takes the same file as
  `baseline`.
- `lid-lsp` shows a `dropped-citation` hint on text in an open file that looks like a citation but is not read as
  one: an `@spec` hidden in a code span by a stray backtick (one whose span text starts or ends with a space), and a
  `spec_ids` entry that is not a valid ID or not a string, which also ends the list. Before, the only sign was the
  spec showing as uncovered.

### Changed

- Discovery now reports what it refuses to load instead of dropping it silently: a visible-named symlink that
  leads outside the project or to a hidden path, and an arrow doc's `### HLD`, `### LLD` or `### EARS` reference
  that leaves the project (`../shared/x-specs.md`), are each a `schema` warning in `lidc check`, `lid_check` and
  the editor. The warning names the link or the reference as written, never its target or content, and
  `reference-coherence` no longer checks whether such a reference exists, so neither reveals what is outside the
  project. Plain hidden files and directories are still skipped without a word.
- lid-core: `LidRepo` has a new public field, `skipped: Vec<Skipped>`, listing those links and references, and
  `lid_core::Skipped` is a new public enum. Code that builds a `LidRepo` with a struct literal must add the field
  (`skipped: Vec::new()`).
- `lid-lsp` answers references, rename and code-action requests, which read every file citing a spec, on a blocking
  thread, so on a large project they no longer hold up the async workers serving other requests.
- A `settings.results` or `settings.base` that `lid-lsp` cannot apply is reported as a `schema` error on its line of
  `index.yaml` (`results:` or `base:`), instead of only in the log, as `lidc check` fails on it: a failing test or a
  lost link no longer looks clean in the editor.
- A `settings.baseline` that `lid-lsp` cannot read is reported as a `schema` error on the `baseline:` line of
  `index.yaml`, instead of only in the log, so the editor says why it shows every finding while `lidc check` fails.
- When `lid-lsp` offers no next spec ID on a new spec line, it logs why at debug level (`RUST_LOG=lid_lsp=debug`):
  no prefix could be found, the prefix is invalid or the numbers in use overflow, or the `next:` value cannot be applied.
- `ears-lint` matches `shall` and the EARS starts (`The`, `When`, `While`, `Where`, `If`) ignoring case, so RFC
  2119-style `The system SHALL …` is in an EARS form and counts as one obligation.
- `lid_add_spec` (and the editor's add-spec) checks a new ID against the specs file's effective prefix, the one
  `lid_next_spec_id` and `spec-id-format` use: its `prefix:`, else its design doc's, else its folder's. A specs file
  with no `prefix:` and no specs accepted any ID, which `spec-id-format` then flagged; an ID that `lid_next_spec_id`
  offers is now always accepted.
- `lid_add_spec` adds an explicit ID below the specs file's `next:` as before, to fill a gap on purpose, but now
  returns a `warning` that the number may be a deleted spec's ID (and the editor's banner says so). `next:` stays
  advisory and opt-in; nothing writes it for you.
- A bold label in a specs file is read as a meant spec ID only when it is all upper or all lower case and ends in an
  all-digit segment (`core-040`) or starts with the file's prefix (`CORE-ABC` in a `CORE` file). Task items such as
  `- [ ] **e2e-tests**: …` or `- [ ] **TODO-NEXT**: …` no longer fail `spec-id-format`, while `**CORE-ABC**` is
  reported however the line is written; the documentation said both and lid-core and the reference model disagreed.
- `lid_append_to_design_doc`'s description and the MCP docs say to start appended content with its own `##` heading:
  content without one joins the doc's last section, which in a new doc is `## Decisions & Alternatives`, where a table
  is read as decision rows.
- `lidc init` reports a kept `AGENTS.md` that already has the LID block (a `## LID` or `## Linked-Intent Development`
  heading, as an earlier init wrote it) as "already has the LID block", not "LID block not added".
- **Breaking for JSON consumers:** `lidc refs --json` prints one `{id, defined, citations}` object per ID, and
  `lid_find_spec_references` returns that object for its ID, so an undefined ID and a defined one nothing cites no
  longer both answer `[]`. `lidc specs --segment` and `lid_list_specs` with `segment_id` fail for a registered segment
  with no specs file, as `lidc next-id` does, instead of listing nothing; MCP reports it as `segment 'x' has no specs
  file` rather than `segment not found`.
- **Breaking for MCP clients:** every `file` and `path` lid-mcp returns (`lid_list_specs`, `lid_find_spec_references`,
  `lid_next_spec_id`, `lid_get_segment`'s `decision_docs`, `lid_search`, `lid_list_decisions`) is relative to the project
  root and `/`-separated, as the `lidc` query commands already gave them, and so is `lidc decisions --json`'s `path`.
  Paths in finding messages are `/`-separated on every OS, so a finding without a spec gets the same `id` on Windows.
- In the editor, `staleness` follows unsaved buffers: editing a stamped spec, or a test block citing it, shows the
  warning before saving, and undoing the edit or closing the buffer unsaved clears it. `lidc` and `lid_check` read the
  files on disk as before.
- `proven-coverage` joins each test citation to its own test: the test the citation sits above (`fn`, `def`,
  `it("…")`, …) and the JUnit cases naming it (`tests::NAME`, `NAME[param]`, …), so a failing test no longer fails
  every spec cited in the same file. A citation above a group (`describe`, `mod`, `class`), or a test no case names,
  counts the whole file as before, and a failure then says "matched by file".
- `lidc check` prints a warning on stderr when `--only`, `settings.checks` or `settings.enable` names `proven-coverage` without
  `--results` or `settings.results`, or `lost-links` without `--base` or `settings.base`, instead of reporting
  nothing as if the check had passed.
- **Breaking for JSON consumers:** `lidc check --json` and `lid_check` report finding paths (`location.path`,
  `related[].path`, and paths in `message`) relative to the project root instead of absolute, so
  reports no longer carry machine paths and diff across machines. `lid_check` still returns the absolute `root`.
  Each finding also has an `id`, a stable hash of what a baseline matches it on, which survives the finding moving
  to another line and is the same from `lidc` and `lid_check`; copies of a finding get `-2`, `-3`, … so IDs are
  unique. A `settings.baseline` is reported as the setting gives it, not joined to the root.
- An `index.yaml` that is YAML but not in LID's format still fails to load (exit 2, with the line), and the error now
  says what LID expects: `arrows` as a map keyed by segment ID rather than a list of `- id:` entries, a
  `schema_version` (and `arrows:` rather than `segments:`), lower-case kebab-case segment IDs, and `detail:` on every
  segment.
- The Intent Navigator page in the VS Code, IntelliJ and Orca releases no longer sets the `window.cy` and
  `window.__lidCy` globals; only the build the real-IDE UI suites drive (`LID_NAVIGATOR_TEST_HOOKS=1`) has them.
- lid-core no longer exports `derive_prefix`, `reference_section`, `frontmatter_value`, `render_spec_line_as`,
  `scan_path_with`, `find_citation_lists_in_line`, `find_citation_lists_in_source_line`,
  `find_citations_in_source_line`, `git::project_at`, `stamp::test_block` or `stamp::normalize_block`: no other crate
  used them; use `scan_path`, `find_citations_in_text` and `find_citation_lists_in_source_text`.

### Fixed

- lid-lsp refreshes diagnostics when any file lid-core reads citations from changes: a file of any extension under a
  `tests`, `test` or `evals` directory, a test-named file, or a path an arrow doc declares under `### Tests` or
  `### Code` (bracketed paths such as `app/[slug]/` included), not only Markdown, YAML, JSON and code files.
- With `settings.base`, lid-lsp also reloads when the base revision moves in a linked worktree, a submodule or a
  workspace below the repository's top, where git keeps `HEAD` and the refs outside the workspace.
- An unreadable `settings.baseline` is reported on its own line of `index.yaml` when the key is quoted or has a
  trailing comment, instead of on line 1.
- The Navigator shows a warning, not a plain success banner, when a command's edit was written but the reload after it
  failed.
- Discovery no longer walks a hidden-named symlink to a visible folder (`docs/intent/.old -> auth`), which loaded its
  specs twice.
- The IntelliJ real-IDE suite (`e2e/run-ui-tests.sh`) waits for the IDE to exit before it deletes the project copy.
  IntelliJ writes the project's `.idea` while it shuts down, so deleting at once could fail with "Directory not
  empty" and turn a passing suite into a failed job. An IDE still running after `UI_IDE_EXIT_TIMEOUT` seconds
  (default 30) is killed, and a copy or log that cannot be removed is reported without changing the exit status.
- `lid-lsp` watches the files of a `settings.results` entry whose literal part holds a `}` (`out}/*.xml`), the files
  of one with `.` components (`r/./*.xml`), and the git refs of `settings.base` in a directory whose name holds `[`,
  `{` or `}`, as it watches the paths arrow docs declare: it no longer registers a watcher glob that matches nothing
  or that a client may reject.
- An `index.yaml` with `schema_version` that lists its segments under `segments:` instead of `arrows:` no longer
  loads silently as a project with no segments: the `schema` check reports it as an error.
- In a schema-1 project, `lidc impact` and `lid_impact` report every segment whose arrow doc lists a changed specs file
  or design doc, and their dependents, instead of only the first segment in ID order. A code file citing a spec in such
  a file touches all of those segments too.
- A baseline no longer renumbers the copies of a finding: `lidc check --json` and `lid_check` number the `-2`, `-3`, …
  suffixes of finding IDs over every finding, before the baseline sets any aside, so a finding has the same ID with or
  without the baseline. In a baselined run, a copy after a baselined one changes its ID once, to the one it has
  without the baseline.
- `lidc check --base` works when run from a git hook. Git exports `GIT_DIR` to hooks, which pointed `git archive` at
  the wrong repository.
- `install.sh` and `install.ps1` download and verify every requested binary before installing any, as documented,
  instead of one at a time: a failed checksum for `lid-mcp` or `lid-lsp` no longer leaves a new `lidc` beside an old
  or missing server. `install.sh` without `--mcp` also exits 0 on success instead of 1.
- The documentation site's page URLs from before the move to MkDocs (`cli.html`, `mcp.html`, …) redirect to the
  pages again, keeping the `#anchor`, instead of answering 404.
- The Orca status item no longer shows the previous workspace's check result after switching to another LID
  workspace: it is hidden until the new workspace's `lid-lsp` reports.
- When loading the project fails inside `lid-lsp` itself, the status bar shows a load error pointing at the log instead
  of waiting for a first check that never comes, and a Navigator command whose edit was written but whose reload
  failed answers with a `warning` and still sends `lid/graphChanged`, instead of reporting plain success. `lid/graph`
  then answers the load error until the next successful reload, instead of the graph from before the edit.
- With `settings.results` or `settings.base`, `lid-lsp` refreshes `proven-coverage` and `lost-links` when the tests are
  re-run or the base branch moves: it watches the JUnit files `settings.results` names and the git refs, and extracts
  the base revision with `git archive` only when the commit it names has moved, not on every reload.
- `lid-lsp` reloads when any file a finding can come from changes on disk: YAML eval cases under an `evals`
  directory, JSON, `docs/arrows/stamps.yaml` and code in every language `lidc` reads (`.kt`, `.cs`, `.rb`, `.sh`, …),
  not only Markdown, `index.yaml` and nine code extensions. VS Code also sends YAML eval cases to `lid-lsp`, so unknown
  citations in them are reported as you type.
- `lidc explain`, the `lid://checks/<id>` resources and `docs/checks.md` say how to fix the findings of every
  check: `implementing-artifacts`, `spec-id-format`, `lld-decisions`, `decisions-structure` and `arrow-doc-structure`
  had no **Fix:** guidance.
- A `schema` finding for an `index.yaml` entry the loader repaired (an unknown `status`, a bad `taxonomy` cluster or
  `settings` value) carries the line of the entry, instead of none. The docs now say that `--only` or `checks`
  without `schema` leaves these reports out while the repaired values are still used.
- A specs file's `next:` that is not a whole number (`next: 43 # keep`) is a `spec-id-format` error at its line, and
  `lidc next-id` and `lid_next_spec_id` fail naming the value and completion offers no ID. They read it as no mark at
  all, so an ID below the user's mark was offered.
- The editor's quick fix that adds an undefined ID to its spec file ends the new line with `\r\n` in a CRLF file,
  instead of leaving it with mixed line endings.
- An arrow-doc reference bullet with nested sub-bullets keeps its own path, instead of being replaced by the last
  sub-bullet's text, which `reference-coherence`, the editor links and schema 1 spec discovery then missed. Each
  sub-bullet counts on its own: a prose note is ignored and a path is a reference.
- `lidc fix --apply` and `lid_fix` with `apply` that fail to write a fix name it and the fixes already written, which
  stay written, instead of only the write error; `lid_fix` also says when the project no longer loads after them.
- lid-mcp reports a `docs/arrows/index.yaml` that exists but does not load (a YAML error, or `arrows` written as a
  list) as `invalid index: …` instead of `not a LID repository: …`, so a client fixes the file rather than looking for
  another project root.
- In a `schema_version: 1` project, `lidc impact` and `lid_impact` map a design doc under `docs/llds/` or a specs file
  without the `-specs` suffix to the segment whose arrow doc lists it under `### LLD` or `### EARS`, instead of
  reporting it unmapped.
- An arrow-doc reference with a note after a bare path (`docs/high-level-design.md (System Design)`) resolves to
  the path, instead of being reported as missing by `reference-coherence`.
- A spec line whose ID is not in bold (`- [x] AUTH-001: …`) is reported by `spec-id-format`, instead of being dropped
  silently, which left every citation of it an orphan.
- An implementing-artifacts bullet that is labelled or lists several files (`- UI: `a.tsx`, `b.tsx``) names each
  file, instead of being read as one path that does not exist.
- A `@spec` on a line inside a string that spans lines (`"""…"""`, a Rust raw string, a `"…"` string left open where
  the language allows it, a Go or JavaScript `` `…` `` string, following `${…}` and regex literals) is no longer read
  as a citation. A `# @spec` line in a Python docstring still cites, as before, and every line of a `/* … */`
  comment counts whether or not it starts with `*`. Editor highlighting follows the same rule.
- IntelliJ: **Initialize LID Project** shows `lidc`'s output as text. A project path with `<` or `&` in it lost part
  of the message to HTML, and the output's line breaks collapsed.
- IntelliJ: closing the LID Navigator while it was syncing with the server could leave a keep-alive lease on it, so
  LSP4IJ never stopped the idle server until the project closed. A Navigator request whose answer could not be
  built now gets an error instead of no answer.
- IntelliJ: with `lid.serverPath` set to a bare command name (`lid-lsp`), **Initialize LID Project** runs `lidc` from
  `PATH`, instead of an executable `lidc` in the IDE's working directory.
- IntelliJ: changing `lid.serverPath` restarts the server even when no file is open, instead of leaving the project
  without one until a file was opened. **Initialize LID Project** starts the
  server and shows the status bar widget, which before needed the project to be reopened.
- A spec on the first line of a specs file saved with a UTF-8 byte-order mark is now seen by everything that reads the
  file's text, not only by discovery: `lid_update_spec_status`, `lid_update_spec_text`, `lidc fix --apply` and the
  Navigator no longer report it missing (and keep the mark when they rewrite the line), and lid-lsp's rename, hover,
  references, diagnostics, code lenses, symbols, highlighting and quick fixes include it.
- VS Code's "LID: Initialize Project" keeps an existing specs file, design doc or arrow doc, as `lidc init` does,
  instead of overwriting it, says which files it kept, and writes `index.yaml` last.
- VS Code: the rule that highlights `@spec` in Rust and C# `//` comments now applies only to Rust and C#, and only
  outside strings and block comments. A `//` inside `/* … */` (a URL, say) no longer leaves the block comment
  unclosed, and Python's `//` operator is no longer coloured as a comment.
- The "Add ID" quick fix is no longer offered again (appending a duplicate line) after it was applied to a specs file
  that is open and not yet saved.
- A line of code that starts with `*` (a dereference such as `*s = "@spec X-1"`) is no longer read as a block-comment
  line, so a `@spec` in a string on it is not a citation.
- Code after the `*/` that ends a block comment, whether the comment spans lines or closes on the same line, is no
  longer read as comment, so a `@spec` mention in a string there is not a citation.
- A line with many `/* */` comments no longer crashes lidc or the language server with a stack overflow.
- `@spec` citations after a shell or PowerShell string with a backslash (`'C:\'`, `\"`), a PowerShell backtick escape,
  or a SQL string ending in `\` are no longer missed.
- A Clojure `\"` character literal no longer opens a string that hides the citations after it.
- Rust C raw strings (`cr"…"`, `cr#"…"#`) are now treated as string literals, so an `@spec` inside one is no longer
  cited.
- A `@spec` line inside a multi-line C# verbatim string (`@"…"`) or C/C++ raw string (`R"(…)"`) is no longer read as a
  citation, and a lone backtick in Java, Kotlin, Scala, Swift, C# or C/C++ no longer hides the citations after it.
- A JSX/TSX closing tag (`<b>x</b>`) no longer hides a `// @spec` or `{/* @spec */}` comment after it on the same
  line.
- A nested template literal inside a `${…}` that spans lines no longer hides every later citation in a
  JavaScript/TypeScript file.
- Prefixed Python docstrings (`r"""`, `u"""`, `f"""`) keep their `# @spec` lines as citations, like plain docstrings.
- A stray unclosed code fence or `<!--` no longer exposes the example spec lines in later, properly closed code blocks
  and comments.
- A Markdown file with many unclosed `<!--` or code-fence lines no longer takes quadratic time to parse.
- Editor rename, find-references and hover no longer act on example spec lines inside code fences or HTML comments.
- Arrow-doc reference paths written with a Markdown escape or entity (`docs/my\_file.md`, `&amp;`) are now clickable
  links in the editor.
- A references-table cell's code span with a space in it (`GET /health`) is no longer read as a path, so
  reference-coherence stops reporting it missing.
- Tabled `Tests`/`Code` rows also declare which files count as tests and code.
- A backtick-form spec line with a bad marker or a lower-case ID (``- `[X]` **AUTH-001**: ``) is now reported as a
  malformed spec instead of silently ignored.
- `index.yaml` with a tagged status or taxonomy value (`status: !x OK`) or `taxonomy: ~` loads again, the tagged
  entries reported as repairs instead of refusing the whole index.
- An index.yaml whose `schema_version:` has no value now gets the hint on how LID indexes start, not just serde's raw
  message.
- An unknown `settings` key in index.yaml (such as `fail-on` for `fail_on`) is now reported as a schema finding
  instead of being silently ignored, and a wrong-shaped value (such as `checks: coverage`) is ignored and reported
  instead of stopping the project from loading. Problems in the `settings` block are reported even when
  `settings.checks` leaves the `schema` check out.
- The misplaced-ears warning for a spec line in the root high-level design now names where the requirement belongs
  instead of printing a literal `{node}` placeholder.
- `lidc check --baseline` and `lid_check` no longer count the entries of checks that did not run (left out by
  `--only`/`checks`, or lost-links/proven-coverage without `--base`/`--results`) as resolved, so the "shrink it" hint
  no longer drops findings that return on the next full run.
- A baseline no longer counts a new `ears-lint` finding as recorded just because another finding about the same spec
  was recorded; rewording an `ears-lint` message makes its finding new.
- `lidc check`'s "run `lidc check --write-baseline …` to shrink it" hint names the project's settings.baseline by its
  full path again, so following it from another directory rewrites the real baseline.
- Finding messages and baseline keys no longer lose part of a path that merely contains the project root, such as
  `/backup/repo/x.md` for root `/repo`.
- `lidc --json check --write-baseline` no longer panics on a baseline path that is not UTF-8.
- `lidc check --base` and `lid_check`'s base read the revision's files as committed: `export-ignore` no longer drops
  tests (or whole docs) from the base, which hid lost links, and `export-subst` no longer rewrites file contents.
- `lidc check --base` now honours `.gitignore` at the base revision, including `.gitignore`/`.ignore` files above the
  project, as discovery does at HEAD; git-ignored citations no longer produce false lost-links findings.
- `--results` globs now work with a `./` prefix, under a directory whose name holds glob characters, and through
  symbolic links, and `--results` / `settings.results` patterns no longer fail on a dangling symlink or a symlink loop
  under the searched folder; a directory the search cannot read is an error instead of silently giving fewer reports.
- `proven-coverage` matches a classname that names a class inside the test file (a nested Java class such as
  `AuthTest$Inner`, a pytest test class such as `tests.test_auth.TestLogin`) and an empty `file` attribute falls back
  to the classname, so those failing tests are errors instead of being dropped or reported as missing.
- `proven-coverage` reports a cited test's failure when a passing test of the same name sits in another
  `describe`/module, and joins a trailing `// @spec` on a one-line test to that test rather than the next one.
- `lidc stamp` / staleness: a test block no longer ends early at a nested block's closer, a multi-line signature or
  attribute, or an `@spec` inside a string, so edits there are now noticed; stamps recorded before this may report
  stale once and need a re-stamp.
- `lidc impact` and `lid_impact` read relative paths as root-relative even when run from a subdirectory, and report a
  path that climbs out of the root as unmapped instead of mapping it to a file in the repo.
- In schema_version 1 projects, `lidc impact` and `lid_impact` again map a `<segment>-specs.md` or
  `<segment>-design.md` file, and an unlisted `docs/specs/<seg>.md` or `docs/llds/<seg>.md`, to its segment by name
  when its arrow doc does not list it, as the write commands do, and a bare listed path ends at its first space
  (`docs/specs/login.md see the flow`).
- `lidc init` keeps every description in one column for segment names longer than 12 characters.
- A failed `lidc init` no longer leaves `docs/arrows/index.yaml` behind, so it can be retried like `lid_init`.
- `lidc init` and `lid_init` keep an existing `CLAUDE.md`, `AGENTS.md` or arrow doc that is a dangling symlink instead
  of failing on every run.
- `lidc init` and `lid_init` now blame the segment, not `--spec-prefix`, when a segment such as `a--b` gives an
  invalid default spec prefix.
- `lidc --json` now reports command-line usage errors (unknown flag or subcommand, missing value) as `{"error":
  {"message": …}}` on stdout, exit 2, like other errors.
- `lidc --json init` reports `root` as the canonical absolute path, as `lid_init` does, instead of the `--root` value
  as typed.
- `lidc fix --json` reports fix paths with `/` separators on Windows too, as `lid_fix` does.
- `lidc add` and `lid_add_spec` write the new spec in the backtick form (``- `[ ]` **ID**: ``) when the specs file
  uses it.
- `lid_add_spec` with a section now places the new spec after the section's last backtick-form spec, and ignores
  headings and spec lines inside code fences and HTML comments instead of writing into a code block.
- `lid_add_spec` rejecting an ID that belongs to another specs file now names that file and its prefix, instead of
  claiming the ID does not start with it.
- `lid_add_spec` now raises the `next:` mark in a specs file that starts with a byte-order mark, and refuses (writing
  nothing) when `next:` is not a whole number instead of overwriting it with a lower one.
- `lid_add_spec` on a schema-1 project adds to the segment's flat spec file (`docs/specs/<segment>.md` or the one its
  arrow doc lists), and refuses rather than writing an unread `docs/intent/` file when the segment has none;
  `lid_append_to_design_doc` appends to a schema-1 segment's `docs/llds/` design doc instead of refusing.
- lid_next_spec_id on a registered segment with no specs file now says "segment '<id>' has no specs file" instead of
  "segment not found".
- MCP: `lid_update_segment` with `children` now sets each new child's `parent` (detaching it from its old parent),
  clears `parent` on removed children, and refuses an unknown child, the segment itself, or a child that is also the
  parent; with `parent` it keeps the old and new parent's `children` in step and refuses a `parent` that is not a
  segment.
- The LSP "Add ID" quick fix now raises the specs file's `next:` mark like `lid_add_spec`, so an ID it adds is not
  offered again after deletion.
- lid-lsp next-ID completion now also triggers after the backticked markers `` - `[ ]` ** ``, `` - `[x]` ** ``
  and `` - `[D]` ** ``, and uses the design doc's `prefix:` when the specs file declares none, as lidc does.
- lid-lsp next-ID and arrow-doc section completions now work when the editor opens the project through a symlinked
  path, such as /tmp on macOS.
- Diagnostics in open files respect `settings.checks`, `settings.enable` and the baseline, and carry the same message
  and `Fix:` text as closed files.
- Open Markdown docs no longer show `reverse-orphan` errors for `@spec` examples in prose, matching `lidc check`.
- The language server no longer reports reverse-orphan errors for citations in files `lidc check` does not scan: files
  of a nested LID project (a test fixture with its own docs/arrows/index.yaml), and open hidden or ignored files.
- lid-lsp: a first `@spec` citation typed into a saved test file now shows staleness before saving, and an unsaved
  file in an ignored folder or nested project no longer makes a spec stale, including one ignored by a `.gitignore`
  above the project folder, `.git/info/exclude` or the global excludes, as lidc does.
- lid-lsp: an edit made while a reload was running no longer republishes diagnostics from the repo the reload replaced
  or dropped.
- lid-lsp no longer reloads the project when a JSON file it does not read changes (build output, hidden editor
  settings).
- `lid-lsp` no longer reloads when a build or a package install writes code under an ignored directory (`target/`,
  `node_modules/`).
- VS Code and IntelliJ now open JSON files with lid-lsp, so `"spec_ids"` entries in eval files get hover, go to
  definition, diagnostics, the add-spec quick fix and highlighting.
- Intent Navigator: the graph re-fits when the panel is resized until you pan or zoom (Orca sized its panel after
  drawing, which left the graph off-screen), and the toolbar wraps instead of clipping its controls in a narrow panel.
- Intent Navigator: resizing the panel no longer throws away the view after you jump to a linked segment from the side
  panel.
- scripts/hunt.sh reports a layer that failed to build or run as "FAILED TO RUN" instead of an empty section, and
  exits non-zero.

## [0.5.0]

### Security

- `lid_read_file` and `lid_get_decision` read only files inside the LID project. An absolute path, a symlink or an
  arbitrary `project_root` could read any file the user can; hidden path components such as `.env` are refused too.
  The write tools no longer follow a symlinked `docs/intent` or segment folder out of the project.
  Users of `lid-mcp` 0.4.0 or 0.4.1 in a client that auto-approves `lid_read_file` or `lid_get_decision` should
  upgrade, or remove those two tools from auto-approval.

### Added

- `lidc specs`: list specs by segment, whole ID prefix, status or ID, with file and line.
- `lidc next-id <segment>`: print the next free spec ID, honouring the `next:` high-water mark, without changing any file.
- `lidc refs <ID>…`: list the citations of spec IDs with file, line and kind, and whether each ID is defined.
- `lidc explain [<check>]`: what each check guards and how to fix it, also served by `lid-mcp` as `lid://checks/<id>` resources.
- `lidc impact` and the `lid_impact` MCP tool: map changed files to the specs, segments and dependent segments they touch.
- `lid_list_specs` takes `prefix` and `ids`, matching `lidc specs`.
- `lid_next_spec_id`: the next free spec ID of a segment, without changing any file.
- A specs file can record `next: <n>` in its frontmatter. The next ID offered by `lidc next-id`, `lid_next_spec_id`
  and editor completion never goes below it, and `lid_add_spec` moves it past the number it adds, so a deleted spec's
  ID is not issued again.
- A design doc can declare `prefix:` in its frontmatter, as LID 1.4 does, and it may differ from the folder name. It
  is used when the specs file declares none, and `path-coherent-prefix` compares the specs file's prefix with it.
- `index.yaml` accepts `standalone` as a `taxonomy` cluster value (upstream LID's form for a one-segment cluster).
- Spec lines with the status marker in backticks (``- `[x]` **AUTH-001**: …``), the form upstream LID's own specs
  use, are read as specs, and edits keep the backticks.
- `lid_add_spec` takes an optional `section`: the heading to add the spec under, after its last spec.
- `lid_list_specs` gives each spec's `line` and takes a `status` filter and `include_text`.
- `lid_check` gives each finding a `{path, line}` location and returns an `infos` count.
- Findings carry related locations: a duplicate spec ID points at its first definition, in `lidc --json`,
  `lid_check` and as related information on `lid-lsp` diagnostics.
- `spec-id-format` warns when a spec ID belongs to another spec file, the one whose prefix is the longest match
  (`TASK-TRACKER-001` in the `TASK` file when a `TASK-TRACKER` file exists).

### Changed

- A `schema_version: 1` project is still refused, and the error now says why (the old `docs/llds/` and
  `docs/specs/` layout) and how to migrate (LID's `/update-lid`), in `lidc`, `lid-mcp` and `lid-lsp`.
- `lid_find_spec_references` rejects an invalid spec ID instead of returning no citations.
- `lid_next_spec_id` requires the segment to be registered in `index.yaml`.
- An `index.yaml` with a bad value still loads. An unknown or missing segment `status` is read as `UNMAPPED` and a
  malformed `taxonomy` cluster is dropped; each is reported as a `schema` error, so the rest of the project is still
  checked on every surface. Only structural errors (YAML that does not parse, a field of the wrong shape, a segment
  ID that is not kebab-case, an unsupported `schema_version`) stop the load, and they keep their line number.
- `lld-decisions` reports a `## Decisions & Alternatives` table with only its header row, as `lidc init` scaffolds
  it, as an info instead of a warning, so a fresh project passes `lidc check --fail-on warning`.
- `lidc --json init` prints the same shape as `lid_init`, and `lidc --json` prints errors as a JSON object on stdout
  (exit code 2, as before).
- Failed `lid-mcp` tool calls set `isError`; the `error: …` text is unchanged.
- `lid_check` rejects an unknown check ID, as `lidc check --only` does, instead of running nothing, counts info
  findings in `total`, and reports the discovered root rather than the path passed in.
- `lid_add_spec` fails when the segment is not in `index.yaml`, when the ID does not use the prefix the file's specs
  use, or when the ID belongs to another spec file.
- `lidc init` and `lid_init` refuse a segment ID or spec prefix that would scaffold a project that does not load.

### Fixed

- `lid_list_specs` and `lid_get_segment` select a segment's specs by its specs file, so `prior-src` no longer lists
  `PRIOR-SRCH-*` specs and `task` no longer claims `TASK-TRACKER-*`. An unknown segment is an error.
- The design doc `lid_append_to_design_doc` creates ends in a `## Decisions & Alternatives` table, like the one
  `lidc init` writes. The server instructions no longer tell agents to register a project with `lid_discover`.
- `@spec` inside a Rust raw string (`r#"…"#`) with an inner quote is no longer read as a citation.
- `@spec` inside a code span in a comment (``/// write `@spec AUTH-001` ``) is prose, not a citation.
- Citations inside a nested LID project (a directory with its own `docs/arrows/index.yaml`, such as a test fixture)
  are no longer checked against the outer project's specs.
- `lid-lsp` could store and publish an older reload's snapshot over a newer one, for example after a Navigator edit.
  The generation check, store and publish of a reload now happen under one lock.
- `lid_next_spec_id` failures set `isError`, like the other tools, instead of returning `error: …` as a result.
- `lid_append_to_design_doc` writes through the same uniquely named temp file as the other write tools, not a fixed
  `<name>.tmp` beside the design doc.
- `lidc` load errors no longer print the YAML parser's message twice.
- A load error names the structural error, not an earlier bad `status` that loading repairs.
- A blank `prefix:` in a specs file's frontmatter is treated as no prefix.
- The VS Code **Initialize Project** prompt rejects segment names ending in `-`, which would not load.
- The minimum supported Rust version is 1.88 (`rust-version` said 1.85, but the code uses let-chains).

## [0.4.1]

### Changed

- `install.sh` and `install.ps1` check each binary against the `.sha256` file
  published beside it in the release, and verify and install one binary at a
  time: a mismatch, a missing checksum file, or (for `install.sh`) neither
  `sha256sum` nor `shasum` being available stops before that binary is
  installed, but binaries installed earlier in the same run stay. `install.ps1`
  now downloads to a temporary folder, so a failed download no longer replaces a
  working `lidc.exe`.

### Fixed

- MCP `lid_append_to_design_doc` appends to the segment's existing
  `<segment>-design.md` wherever it sits under `docs/intent/`. It used to work
  the path out from `index.yaml`, so after a segment was re-parented, or with
  deeper nesting, it created a second design doc. It now fails instead of
  guessing when a segment has more than one design doc, and rejects a
  `segment_id` that is not a valid segment name, which could write outside
  `docs/intent/`.
- MCP `lid_init` keeps an existing arrow doc instead of failing with "arrow
  doc already exists" after it had already written `index.yaml`, which left a
  project that could be neither used nor initialised again. It now writes
  `index.yaml` last, so a failed init can be retried, and lists the scaffold
  files it left untouched in a new `files_kept` field.
- The Orca plugin manifest follows the release version. It still said 0.2.3 in 0.4.0, so Orca showed
  the wrong version. CI now fails when the Orca, VS Code or IntelliJ version
  differs from `Cargo.toml`.
- `lidc init` lists only the files it wrote under **Created**. Files that already
  existed, which it leaves untouched, go under **Kept (already existed)**; it
  used to list all six as created. `CLAUDE.md` is described as importing
  `AGENTS.md` on systems where it is not a symlink, the "edit AGENTS.md" hint is
  shown only when `AGENTS.md` was created, and the arrow doc row lines up with
  the others.
- The design doc that `lidc init`, `lid_init`, `lid_add_segment` and the VS Code
  "Initialize Project" command scaffold now ends in a `## Decisions & Alternatives`
  table, the heading the `lld-decisions` check reads. Rows added under the old
  `## Decisions` heading were never read, so the warning stayed after you filled it in.
- `lid-mcp` reads the project from disk on every tool call. It used to load a
  project once and reload it only after its own write tools, so after an agent
  edited specs, design docs or code with its own file tools, `lid_check`,
  `lid_status` and the other read tools answered from the old files until the
  server restarted, and the write tools could not find specs added by hand. A
  project that no longer loads is now reported as an error, not answered from
  the last good copy.
- IntelliJ: the plugin finds its bundled `lid-lsp` on Linux arm64 and in the
  per-platform zips attached to the GitHub release. On Linux arm64 it picked the
  x86_64 binary, which cannot run there, and the release zips bundled the binary
  under a name it never looked for, so it fell back to `lid-lsp` on `PATH`.

## [0.4.0]

### Added

- JSON files cite specs with a `spec_ids` array, the per-assertion field LID's
  eval suites use: `{ "text": "…", "spec_ids": ["AUTH-001"] }`. The key is
  read at any depth and an array may span lines. Entries in a test file such
  as `evals/evals.json` cover their specs, and an undefined ID there is a
  `reverse-orphan` error. `lid-lsp` handles the entries like `@spec`
  citations: rename, references, diagnostics, hover, go to definition, the
  add-spec quick fix and highlighting. `lid-core` gains
  `parse::source::find_citations_in_text`, `find_spec_ids_citations` and
  `TextCitation`.
- An arrow doc's `### Tests` and `### Code` reference lists now decide which
  files count as tests and code, for layouts the built-in conventions miss
  (`checks/smoke.sh`, `scenarios/`, `deploy/k8s.yaml`). An entry covers the
  file or directory it names. Listed tests win over everything, and a
  directory listed as code keeps the tests inside it. `lid-core` gains
  `parse::source::PathClassifier` and `scan_path_with`; `scan_path` keeps
  its signature and applies the conventions alone.
- The Intent Navigator's protocol in `lid-lsp`, for any client that draws
  the project graph. `lid/graph` (request, params `{ "root"?: <file URI> }`,
  always an object) returns `{ version, statuses, nodes, edges, clusters }`,
  or a JSON-RPC error with the load error's message when there is no LID
  project. Edits go through `workspace/executeCommand` with one object
  argument: `lid.navigator.addSegment`, `lid.navigator.updateSegment`,
  `lid.navigator.removeConnection`, `lid.navigator.addSpec` and
  `lid.navigator.setSpecStatus`. They follow `lidc`'s rules, keep
  `index.yaml` comments, and return `{ "message": … }`; a validation failure
  is `InvalidParams` and a failed write `InternalError`. After every reload
  of the repo (startup, a save, a file changed on disk) and every command,
  the server sends a `lid/graphChanged` notification with `{}` params;
  re-request `lid/graph`. `initialize` advertises the commands and
  `capabilities.experimental.lidNavigator.version` (`1`).
- The findings count in the status bar, in VS Code and IntelliJ: the
  result of the last full `lidc check`, such as `LID: 2 errors, 2 warnings`,
  or a check mark when clean, updated on save rather than as you type. A
  project that fails to load shows `LID: load error`. In VS Code a click
  opens the Problems panel (it opened the output channel, which stays the
  click target while the server is starting, stopped or failed), and the
  item no longer shows a check mark merely because the server is running.
  In IntelliJ the new **LID Check Summary** widget lists the files with
  findings on click, and the language server now starts when a LID project
  opens. `lid-lsp` sends the totals and per-file counts as a
  `lid/checkSummary` notification after each load of the repo, only to
  clients that pass `initializationOptions.checkSummary: true`.
- Every `lidc check` finding as an editor diagnostic: after each load of the
  repo (startup, a save, a file changed on disk) `lid-lsp` runs the full
  check suite and publishes each finding on its file, open or not, with the
  check's name as `code`, its severity, and its remediation appended
  (`Fix: …`). Findings without a line sit on line 1 of their file; findings
  without a file on `docs/arrows/index.yaml`. The repo now loads at startup
  from the workspace root, so the problem list fills before a file is
  opened. When the repo fails to load (malformed YAML, an unsupported
  `schema_version`), one `load` error on the file at fault replaces the
  findings, as `lidc check` reports only the error; it used to be logged
  and hidden. Saves and file events are debounced (300 ms) into one reload,
  and an older reload can no longer overwrite a newer one. Open files keep
  their as-you-type diagnostics for unknown citations, coverage and status
  drift, which replace the saved file's findings of those three checks.
  `lid-core`: new `LidError::location` and `LidRepo::find_root`.
- Navigation in `docs/arrows/index.yaml` and arrow docs: `lid-lsp` serves
  `textDocument/documentLink` for `detail:` paths (resolved against
  `docs/arrows/`) and for the paths under an arrow doc's `## References`
  (resolved against the repo root; existing files only). Segment IDs in the
  index (keys and mentions in `blocks`, `blockedBy`, `children`, `parent`,
  `merged_into` and `taxonomy`) support go to definition, find references
  and a hover with the segment's status, its `<id>-specs.md` counts
  (`2 implemented · 1 open · 1 deferred`) and its `next:`/`drift:` notes.
  `textDocument/documentSymbol` outlines spec files (one entry per spec)
  and the index (one per segment, with its status). IntelliJ shows the
  spec outline in the structure view of `*-specs.md` files. Positions come
  from the open buffer, so unsaved edits work. `lid-core`: new
  `parse::index_spans`, `parse::markdown::{arrow_ref_path,
  arrow_reference_spans}` (the reference checks now extract paths through
  `arrow_ref_path`), `LidRepo::segment_spec_file` and
  `SpecFile::status_counts`.
- `@spec` highlighting from the language server: `lid-lsp` serves
  `textDocument/semanticTokens/{full,range}` built from `lid-core`'s own
  citation and spec-line parsers, so highlighting matches what the checks
  count (whitespace-separated lists included) and editors that rely only on
  the server get it too. Tokens use standard types (`keyword`, `type`,
  `enumMember`, `declaration` for spec-line IDs) plus a `lidSpec` modifier.
  VS Code maps them onto the existing TextMate scopes and keeps its grammar
  as the fallback. IntelliJ colours them with the existing `LID_SPEC_*` keys
  and drops its regex annotator; shell, Objective-C and any `*.yaml`/`*.yml`
  file in a LID project are now mapped to the server so they stay
  highlighted. `lid-core`: new `parse::source::{CitationList,
  find_citation_lists_in_line}`, which `find_citations_in_line` now
  flattens.
- Quick fixes for `lid-lsp` diagnostics (`textDocument/codeAction`): on
  an unknown `@spec` ID, "Add AUTH-999 to docs/intent/auth/auth-specs.md"
  appends an open spec line to each spec file whose prefix owns the ID
  (frontmatter `prefix:`, else the path; the longest prefix wins); on a
  cited open or deferred spec, "Mark AUTH-002 implemented"; on an uncited
  implemented spec, "Mark AUTH-004 open". Each fix is a workspace edit the
  editor previews and can undo. `lid-core` gains `render_spec_line`,
  `append_spec_line_edit`, a public `status_marker` and `derive_prefix`,
  `SpecLineMatch::marker_byte_range`, and
  `LidRepo::{effective_prefix, spec_files_owning}`; MCP's `lid_add_spec`
  writes its line through the same renderer.
- Citation counts on spec lines: `lid-lsp` serves `textDocument/codeLens`
  for `*-specs.md` files. Each spec line shows e.g. `3 citations · 1 test`,
  or `no citations`, counting code and test citations as `lidc check`
  coverage does (mentions in docs prose do not count). Clicking it lists
  those citations. Lenses refresh after a save or an external change when
  the client supports `workspace/codeLens/refresh`. VS Code maps the lens
  command to the editor's references view; IntelliJ shows them as Code
  Vision through LSP4IJ.
- `lid-lsp` completes the next free spec ID on a new spec line: after
  `- [ ] **` (or `[x]`, `[D]`) in a `docs/intent/**/*-specs.md` file it
  offers e.g. `AUTH-005**: The system shall `, as a snippet when the editor
  accepts snippets. The prefix comes from the file's `prefix:` frontmatter,
  else its most frequent ID prefix, else its path. The number is the highest
  in use across the project and the unsaved buffer plus one (IDs are never
  reused), padded like the existing IDs. `*` is a new completion trigger
  character. `lid-core`: new `spec_ids::{infer_file_prefix, next_spec_id}`
  and `parse::markdown::frontmatter_prefix`.
- Orca plugin (`extensions/orca`): offers `lid-mcp` to every agent
  [Orca](https://github.com/stablyai/orca) launches, and adds an Intent
  Navigator panel and a status bar item with the `lidc check` result. Both come
  from `lid-lsp`, which the plugin runs for the focused workspace: the panel is
  the shared page VS Code and IntelliJ host, with the same edit mode, and the
  status item shows `lid-lsp`'s `lid/checkSummary`. The plugin tells `lid-lsp`
  to reload on save, after agent tool calls and turns, and when LID files
  change. Pressing the item runs `lidc check` in a terminal, replacing the one
  it opened before in that workspace, and focuses it.
  `lid-mcp`, `lid-lsp` and `lidc` must be on `PATH`; `install.sh --lsp` and
  `install.ps1 -Lsp` install `lid-lsp`. The plugin runs a worker and asks
  for `workspace:read`, `workspace:write`, `terminal:send` and `agent:read`.
  Language-server features and highlighting are not available in Orca, see
  `docs/orca.md`. CI builds, tests and validates it with the CLI from a
  pinned Orca release.
- IntelliJ: the documented `lid.serverPath` setting now exists, under
  **Settings → Tools → LID**. It takes precedence over the bundled `lid-lsp`
  and `PATH`, and changing it restarts the server. **Initialize LID Project**
  runs the `lidc` beside it, else `lidc` on `PATH`.
- End-to-end suites that run the VS Code extension and the IntelliJ plugin in
  real IDEs against `extensions/test-fixtures/lid-project`, run on every pull
  request by `.github/workflows/ide-e2e.yml`.
- `misplaced-ears` check (LID 1.4 audit checklist §6): an EARS spec line
  (`- [x] **ID**: …`) in a design doc or in `docs/high-level-design.md` is
  reported as a warning naming the specs file it should move to. Examples in
  fenced code blocks or HTML comments are ignored. It runs by default; as a warning it does
  not change the exit code under the default `--fail-on error`. `lid-core`: new fields
  `LidRepo::root_hld` and `LldDoc::spec_lines`.

### Changed

- `@spec` text in a `.json` file is no longer a citation: JSON has no
  comments, so it was always text inside a string, such as an eval prompt or
  fixture. JSON cites with `spec_ids` instead. A project that cited from JSON
  with `@spec` inside a string value should move those IDs to a `spec_ids`
  array; until then a spec cited only that way is reported by `coverage` as
  uncovered, and an undefined ID written that way is no longer reported by
  `reverse-orphan`. `find_citation_lists_in_source_line` and
  `find_citations_in_source_line` return nothing for a `.json` path.
- The messages of `coverage`, `reverse-orphan` and `spec-status-counts` (and
  their `lid-lsp` diagnostics) no longer assume the citation is an `@spec`
  comment: `` `AUTH-999` is cited here but is not defined in any spec file ``,
  `` spec `AUTH-001` is marked [x] (implemented) but no test file cites it ``,
  and "is cited from code or tests". Codes, severities and locations are
  unchanged.
- Files listed under an arrow doc's `### Tests` or `### Code` are now read
  as tests or code, so `reverse-orphan` reports an undefined ID cited there,
  and a spec cited only from a listed test is covered.
- A directory named `evals` now marks test files, like `tests` and `test`,
  and YAML eval cases under it count as tests too (Markdown there is still
  prose). A spec cited from `evals/c1/case.yaml` is covered, and an undefined
  ID cited there is now a `reverse-orphan` error. Paths listed in `.ignore`
  are not scanned, which `docs/project-layout.md` now documents.
- The editors send every file extension `lidc check` treats as code to
  `lid-lsp`, so shell, PowerShell, SQL, Terraform, Protocol Buffers, PHP,
  Elixir, Haskell, Dart, Lua, Zig, Clojure, Swift, Kotlin and Scala files get
  live diagnostics, hover, navigation, rename and highlighting while being
  edited. VS Code matches them by extension, whatever their language ID
  (plain VS Code has no Scala or Kotlin language); IntelliJ maps them by
  file name too, so a language plugin that claims one no longer hides it.
- `lid-core`: `SpecFile` has a new public `malformed` field, so struct
  literals need `malformed: vec![]`, and `parse_spec_file` now returns
  `SpecFile` rather than `Result<SpecFile>`.
- Editor diagnostics now match `lidc check` exactly. `coverage` on a spec
  line is a warning (was an error) and counts only test citations (was code
  or test), with the check's own message; the status-drift code is
  `spec-status-counts` (was `spec-status`). The "Mark … open" quick fix is
  offered only for an implemented spec nothing cites, since one cited from
  code is implemented and only lacks a test.
- `lidc init` and MCP `lid_init` scaffold `AGENTS.md` from the upstream LID
  1.4.7 instruction-file template (was a lidc-specific 1.3.0 text). It now
  carries the markers `/update-lid` looks for, so running it on a new
  project no longer appends a second directives block, and its
  `## LID Tooling` section declares `lidc check` as the coherence check.
  Existing `AGENTS.md` files are not touched.
- One Intent Navigator for VS Code and IntelliJ, served by `lid-lsp`. Both
  IDEs host the same page, `extensions/navigator-ui`; IntelliJ drops its own
  page, project reader and `index.yaml` writer and takes the VS Code look
  and toolbar. The page reads the graph with `lid/graph` and sends every
  edit as a `lid.navigator.*` command, so it follows `lidc`'s rules: spec
  lines inside code fences or HTML comments are no longer counted, a
  segment's `blockedBy` entries are drawn as edges, and the server's
  validation errors show in the panel's banner (the page no longer checks
  ID formats itself). Status, next and drift edits keep `index.yaml`'s
  comments and formatting (VS Code rewrote the whole file), and removing a
  connection also updates the other segment's `blocks`/`blockedBy`.
  "Open Arrow Doc" opens the segment's arrow doc and is offered only when
  it exists; VS Code no longer scaffolds missing files, and IntelliJ no
  longer offers a doc it cannot open. Live reload follows the server's
  `lid/graphChanged` (IntelliJ's VFS listener is gone), and the status
  lists come from the server. The Navigator needs a running `lid-lsp`;
  with an older one at `lid.serverPath` it says so instead of drawing the
  graph. Building the IntelliJ plugin now needs Node: Gradle's
  `buildNavigatorUi` task builds the shared page with npm.

### Fixed

- An arrow doc's `## References` heading such as `### Tests / Evals`,
  `### Tests / Build checks` or `### Code (owned artifacts)` (upstream LID
  uses these in most of its arrow docs) had every bullet under it dropped and
  an `arrow-doc-structure` info finding. A heading that starts with `HLD`,
  `LLD`, `EARS`, `Tests` or `Code` now counts as that section, whatever
  description follows; case still matters, and a heading that names two
  sections (`### Tests / Code`) is still unrecognised. Files listed under
  these headings are now checked by `reference-coherence`, so a listed path
  that does not exist becomes an error, and the info findings for them go
  away. `lid_core::model::reference_section` gives the section a heading
  names.
- A line in a `*-specs.md` file that is meant as a spec but misses the
  `- [x] **ID**: text` form (indented, a `*` or `+` bullet, `-[x]`, `[X]` or
  another unknown marker, a lower-case ID, the colon inside the bold, text
  between the ID and the colon) used to be dropped without a word, so
  `status`, `coverage` and duplicate detection never saw it, and inside an
  `**Implementing artifacts**:` list it was read as an artifact path. It is
  now a `spec-id-format` error at its line, naming what is wrong. A project
  with such lines starts failing `lidc check` until they are fixed.
  `MalformedSpecReason` gains a variant for each case.
- Crate metadata pointed `repository` at a URL that does not exist; it is now
  `https://github.com/EtaCassiopeia/lid-tooling`. The in-repo version files
  (`Cargo.toml`, the VS Code and IntelliJ extensions) are synced to `0.3.0`,
  so source builds report the latest release instead of `0.2.1`. Releases
  still take their version from the tag.
- A spec line whose ID is invalid (`- [ ] **CORE-ABC**: …`, no digit) no
  longer stops `lidc check` with exit 2, or leaves the language server and
  MCP server without a repo. The line is not loaded as a spec; the
  `spec-id-format` check reports it as an error at its file and line, and
  every other check still runs.
- `@spec` citations in shell scripts, ES modules, SQL, Terraform/HCL,
  Protocol Buffers, PHP, Elixir, Haskell, Dart, Lua, Scala scripts and
  sbt, Kotlin scripts, Groovy/Gradle, Clojure and Zig are now checked.
  Files with these extensions were not treated as code, so `reverse-orphan`
  never reported a stale or mistyped ID in them. Each uses its own comment
  syntax (`#`, `//`, `--`, `;`); see `docs/project-layout.md`. Existing
  repos may get new `reverse-orphan` errors for IDs in these files that
  were never valid. Under test paths these files were already read, with
  no comment rule; their `@spec` must now be in a comment to count
  toward `coverage`.
- A `@spec` inside a string literal in source code is no longer a
  citation. In code files the keyword must be in a comment (`//`, `#`,
  `/* … */` or a `*` continuation line, by file type), outside quotes;
  trailing comments still count. A test fixture such as
  `s = "# @spec CORE-001"` counted the spec as tested, or raised a
  `reverse-orphan` error for a made-up ID. The editor (diagnostics, hover,
  go to definition, references, rename, highlighting, quick fixes) follows
  the same rule. Markdown and YAML are unchanged. Each line is judged on
  its own, so a citation on a block-comment line that does not start with
  `*`, or a bare `@spec` line in a Python docstring, no longer counts.
- A citation's kind (test, code, spec) no longer depends on where the
  repo is checked out. Directories above the repo root counted, so in a
  checkout under a `test` or `tests` directory (`~/test/project`, a CI
  workspace such as `/builds/tests/…`) every citation was a test citation
  and `coverage` passed `[x]` specs that no test cites. Markdown under a
  `docs/specs` parent was likewise read as a spec file.
- MCP: `lid_add_segment` with `children` keeps the comments and layout of
  `index.yaml` when it back-fills `parent:` on the children; it rewrote the
  whole file. It also no longer overwrites an existing `*-specs.md` or
  `*-design.md` when it scaffolds a segment's intent files.
- MCP: segment edits no longer report success for a change they did not
  make. `lid_add_segment` with an unknown `parent` or child, and a
  connection removal where neither side lists the other, are now errors.
  Edits work on `index.yaml` files with CRLF line endings, block-form
  lists and multi-line `next`/`drift` values, and a `detail` that points
  outside the repo is refused.
- IntelliJ: diagnostics no longer stay stale after an edit is reverted.
  LSP4IJ 0.9.0 showed a publish by restarting highlighting, and IntelliJ
  2024.3 can lose that restart, so the editor kept the previous highlights
  although `lid-lsp` had published the right ones. The plugin now builds
  against LSP4IJ 0.30.3, which applies each publish to the editor directly.
- Find references returns the spec ID's own range instead of its whole
  line, read from the open buffer or the file on disk. LSP4IJ 0.30.3 drops
  a usage whose range contains another usage's range, so whole lines made
  citations on a longer line (`// @spec AUTH-001, AUTH-002`) disappear from
  IntelliJ's usage view.
- `lid-mcp` now exposes its tools. Since 0.2.0 `tools/list` returned an
  empty list and every `tools/call` was rejected as an unknown method, so
  agents saw the server but could not use it. The server also reports
  itself as `lid-mcp` with the release version in `serverInfo` instead of
  the MCP library's name.
- Editor positions from `lid-lsp` are now UTF-16 columns, as LSP requires, instead of UTF-8 byte offsets. On lines with non-ASCII text before a `@spec` citation (an accented word, an em dash), squiggles, hover ranges and rename edits now land on the spec ID, and hover, go to definition, references and rename find the ID under the cursor. Completion no longer crashes the server when the cursor follows a multi-byte character.

- Intent Navigator (VS Code and IntelliJ): status dropdowns, filters, badges and
  colours offer all nine statuses. A `PARTIAL`, `BROKEN`, `STALE` or
  `OBSOLETE` segment used to open in edit mode as `UNMAPPED`, and could be
  saved as such.
- VS Code: `@spec` citations in Rust and C# `//` comments are highlighted.
- VS Code: **LID: Initialize Project** writes the intent files `lidc init`
  does: `docs/intent/<seg>/<seg>-specs.md` and `-design.md`, with the arrow
  doc's References pointing at them. Unlike `lidc init`, it does not write
  `AGENTS.md` or `CLAUDE.md`.
- IntelliJ: citations are highlighted in files the IDE opens as TextMate or
  plain text, and in C#, C/C++, Ruby and ECMAScript files. This covers Rust,
  Go, Python and similar in IntelliJ IDEA Community, where highlighting was
  limited to Java, Kotlin and Markdown. Highlighting is off outside LID
  projects.
- IntelliJ: every ID of a citation list (`@spec A-001, A-002`) is highlighted,
  not only the first.
- IntelliJ: **Initialize LID Project** reports a failing `lidc init` with its
  output, and a missing `lidc` with where it looked, instead of failing
  silently.
- IntelliJ: the Navigator's result banner no longer swallows clicks on the
  edit panel's **Save** button.
- `lid-lsp` accepts `"params": null` on parameterless requests and
  notifications, as the LSP spec allows. IntelliJ's shutdown request used to
  be rejected on every IDE close.
- `@spec` citations: only the ID list directly after the keyword counts.
  ID-shaped prose before the keyword or after the list (`SHA-256`, `UTF-8`,
  `RFC-7231`) is no longer read as a citation, so it no longer raises false
  `reverse-orphan` errors or gives false coverage credit. A line such as
  `// @spec A-001 — see also A-002` now cites only `A-001`; write
  `// @spec A-001, A-002` to cite both. `@spec:A-001` (no whitespace after the
  keyword) is no longer a citation. An ID-shaped word separated from the list
  by whitespace alone (`// @spec A-001 SHA-256`) is still read as part of the
  list.
- Spec files: spec-shaped lines inside fenced code blocks or HTML comments are
  no longer loaded as specs. They no longer raise `coverage`/`spec-status`
  findings or editor diagnostics, MCP `write_spec` no longer rewrites a fenced
  example instead of the real definition, and rename leaves them alone. A
  fence or comment that is never closed hides nothing.
- A UTF-8 byte-order mark at the start of `index.yaml` or a Markdown file
  (spec file, arrow doc, LLD, decision doc) is now ignored. It used to abort
  discovery for `index.yaml`, hide a spec file's frontmatter (and its
  declared `prefix:`) or its first-line spec, and blank a decision doc's title.
- Findings tied to individual citations (`reverse-orphan`, `decisions-structure`)
  and MCP `lid_find_spec_references` / LSP references results now come out in
  `(file, line)` order, so `lidc check --json` output no longer depends on the
  filesystem's directory-walk order.
- `spec-status-counts` and the editor's `spec-status` / `coverage` diagnostics
  count only `@spec` citations from code and tests, like `reverse-orphan`. A
  mention of a spec ID in Markdown or YAML documentation no longer reports an
  open or deferred spec as implemented, and no longer satisfies the editor's
  coverage diagnostic.

## [0.3.0]

### Added

- `lidc init` and `lid_init` (MCP) now create `AGENTS.md` (primary instruction
  file) and `CLAUDE.md` (symlink alias on Unix; one-line `@AGENTS.md` import on
  Windows) when scaffolding a new project, tracking LID 1.3.0
  ([jszmajda/lid#28](https://github.com/jszmajda/lid/pull/28))
- `AGENTS.md` template includes the *Memory vs. intent* directive from LID 1.3.0:
  durable project knowledge is recorded in the arrow (HLD / LLD / EARS / decision
  doc) rather than in private per-tool agent memory
- Cursor is now a first-class LID plugin host — see upstream
  [LID 1.3.0 release notes](https://github.com/jszmajda/lid/releases/tag/v1.3.0)
  for setup details

### Changed

- Scaffold instruction-file template updated from LID 1.2.0 → 1.3.0

## [0.2.0]

### Added

- Support for LID `schema_version: 2` (`docs/intent/` recursive tree layout,
  introduced in [jszmajda/lid#12](https://github.com/jszmajda/lid/pull/12))
- `SUPPORTED_SCHEMA_VERSIONS` constant in `lid-core` — explicit compatibility
  surface; hard error with migration hint on unsupported schema versions
- `load_md_tree` — recursive markdown walker for `docs/intent/` and nested
  `docs/arrows/` subdirectories
- `lid-core::scaffold` module — `suggest_prefix`, `scaffold_intent_dir`, `scaffold_arrow_doc`
  pure helpers shared by all write surfaces
- `lidc init` now scaffolds a complete segment skeleton: `docs/arrows/<seg>/overview.md`
  (with `## References` bullets), `docs/intent/<seg>/<seg>-specs.md` (with `prefix:`
  frontmatter), and `docs/intent/<seg>/<seg>-design.md`; accepts `--spec-prefix` flag
- MCP `lid_init` and `lid_add_segment` scaffold the same intent files; both accept an
  optional `spec_prefix` field — omitting it triggers majority-namespace inference from
  existing prefixes (e.g. if most prefixes start with `USH-`, a new `billing` segment gets
  prefix `USH-BILLING`)
- VS Code and IntelliJ Intent Navigator "Add Segment" overlay: new **Spec Prefix** field,
  pre-filled by majority-namespace inference and updated live as the segment ID is typed;
  adding a segment now creates all three scaffold files
- `prefix:` YAML frontmatter in `*-specs.md` files: the `spec-id-format` check warns when a
  spec ID's prefix does not match the declared `prefix:` value

### Changed

- Minimum supported `schema_version`: **2** (schema v1 projects must migrate)

### Supported schema versions

| `schema_version` | Layout | Status |
|-----------------|--------|--------|
| 1 | `docs/specs/` + `docs/llds/` (flat) | ❌ Not supported — migrate to v2 |
| 2 | `docs/intent/` recursive tree | ✅ Supported |
