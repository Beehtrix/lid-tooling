# Development

This page is for people working on lid-tooling itself: how the repository is laid out, how to build and test each part, how the docs site is built, and how releases are made.

## Repository layout

| Path | What it is |
|---|---|
| `crates/lid-core` | The library every tool uses: the data model, parsers, discovery, checks and edits. |
| `crates/lid-cli` | `lidc`, the [command-line checker](cli.md). The package is `lid-cli`, the binary `lidc`. |
| `crates/lid-lsp` | `lid-lsp`, the language server used by the editor extensions and the Intent Navigator. |
| `crates/lid-mcp` | `lid-mcp`, the [MCP server](mcp.md). |
| `crates/lid-conformance` | The conformance harness: a reference model, project generators, and drivers that check `lidc`, `lid-mcp` and `lid-lsp` against one contract. Not published. |
| `extensions/vscode` | The [VS Code extension](vscode.md). |
| `extensions/intellij` | The [IntelliJ plugin](intellij.md). |
| `extensions/orca` | The [Orca plugin](orca.md). |
| `extensions/navigator-ui` | The [Intent Navigator](navigator.md) page, shared by all three editor hosts. |
| `extensions/test-fixtures` | The sample LID project the end-to-end suites open. |
| `docs/` | This site. `docs/arrows/` and `docs/intent/` are lid-tooling's own LID project, the agent-contract specs the harness tests; they are excluded from the site. |
| `formal/lid-lsp` | A TLA+ model of `lid-lsp`'s reload (`LspReload.tla`) and its TLC configurations. |
| `scripts/` | `hunt.sh` and `mutants-vs-harness.sh` (below); `test-install.sh` and `test-install.ps1`, the offline tests of `install.sh` and `install.ps1`; `check-jetbrains-token.sh`, the JetBrains token check (below), and its test. |

[Architecture](architecture.md) explains how the parts fit together.

## Prerequisites

- Rust stable, 1.88 or later (via [rustup](https://rustup.rs/)).
- Node.js and npm for the extensions and the Navigator page. CI uses Node 24.
- JDK 21 for the IntelliJ plugin.
- Python 3 for the docs site.

## Rust workspace

CI runs these on every push and pull request (`.github/workflows/ci.yml`). Run them before pushing:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
```

Build the binaries with `cargo build --release`; they land in `target/release/`. The repository's `.mcp.json` registers this checkout's `lid-mcp` with MCP clients that read project config, such as Claude Code: it runs `cargo run --quiet --release --package lid-mcp` from the repository root, so it works on any machine with Rust and always serves the current sources (the first start compiles; run `cargo build --release --package lid-mcp` once beforehand so the client does not time out waiting for it). To try a local `lid-mcp` in another client, point its `command` at `target/release/lid-mcp`.

### Conformance harness

`crates/lid-conformance` runs as part of `cargo test --workspace`. Its tests spawn `lidc`, `lid-mcp` and `lid-lsp`, building them from the current sources first; set `LID_BIN_DIR` to test prebuilt binaries instead.

```sh
cargo test -p lid-conformance                 # contract, cross-surface, differential and state-machine tests
cargo test -p lid-conformance -- --ignored --skip real_projects   # known gaps: each fails until its fix lands
LID_CORPUS=<dir> cargo test -p lid-conformance --test corpus -- --ignored --nocapture
```

- `LID_CASES` (default 256) sets the number of generated projects for the differential test against the reference model, and `LID_SURFACE_CASES` the number for the tests that drive the binaries.
- A test marked `#[ignore = "gap …"]` reproduces an open finding. When it starts passing, remove the `#[ignore]` and mark its spec `[x]`.
- The corpus field test loads every project under `LID_CORPUS` (each directory with a `docs/arrows/index.yaml`). It fails when `lidc` cannot load a project, when the surfaces disagree, or when a query command disagrees with its MCP twin, and lists differences from the reference model for triage. The report is `target/corpus-report.md`.
- A project `lidc` refuses for a `schema_version` older than 2 is listed as skipped, not failed. So is a project named in `LID_CORPUS/.lid-corpus-skip`, one `name  reason` per line (the name is the project's `/`-separated path under `LID_CORPUS`), for an index known to break the format. A `` `code span` `` in the reason pins the error: the project is skipped only while its load error contains that text, and fails the test when it is refused for something else. An entry that no refused project used (a typo, or a project that loads now) fails the test too, so the list stays current, as does a name listed twice or a skip file that exists but cannot be read. Any other load error fails the test: a project that stops loading is a regression. The test also fails when every project was skipped.

`scripts/hunt.sh` runs every layer and writes `target/hunt/report.md`: the must-pass tests, the known gaps, and `lidc check` on this repository. `scripts/hunt.sh --deep` uses more generated cases and adds [cargo-mutants](https://mutants.rs/) over the scope in `.cargo/mutants.toml` (the parser, the checks, the spec-ID logic, discovery, the MCP tools, and the baseline, settings, fix, lost-links, test-results, stamp and git modules). `scripts/mutants-vs-harness.sh [missed.txt]` re-tests the mutants a first pass missed (default `mutants.out/missed.txt`) against the harness alone, to measure what it adds over each crate's own tests.

`formal/lid-lsp/LspReload.tla` models `lid-lsp`'s live reload. Check it with TLC: `MC_fixed.cfg` and `MC_fixed5.cfg` model the code as it is and must pass; `MC_current.cfg` (the code before the fix) and `MC_mutant_no_gen_check.cfg` (the fix without its generation check) must report a violation; `tlc-current-counterexample.txt` is the trace TLC finds for the first.

## Navigator page

The Intent Navigator is built once and bundled by each host:

```sh
cd extensions/navigator-ui
npm ci
npm run build       # type-checks, then writes dist/navigator.js
npm run typecheck   # type-check only
```

The VS Code and IntelliJ builds run this for you.

## VS Code extension

```sh
cd extensions/vscode
npm ci
npm run compile     # type-check, bundle the extension, build and copy the Navigator page
npm test            # Jest unit tests
npm run test:e2e    # end-to-end suite in a real VS Code
npm run test:ui     # UI suite that drives the Navigator in a real VS Code window
npx @vscode/vsce package --skip-license
```

- The Jest tests cover the helpers in `src/lib/`: the check summary, code extensions, the document selector, the init scaffold, the Navigator shell and relay, and semantic tokens; and the TextMate grammar contributions.
- `test:e2e` and `test:ui` open `extensions/test-fixtures` against a real `lid-lsp`. They use `LID_LSP_PATH`, or `target/debug/lid-lsp` when it is unset, so run `cargo build -p lid-lsp -p lid-cli` first. Both download a VS Code build on first run; `test:ui` keeps it, with that VS Code's user data, in `$TMPDIR/lid-extest-<hash of the checkout>` (`EXTEST_STORAGE` overrides it), so runs from two checkouts do not share settings. On Linux without a display, run them under `xvfb-run -a`.
- A local `vsce package` has no bundled `lid-lsp`: the release workflow copies the platform binary into `server/` before packaging. A locally built VSIX uses `lid.serverPath`, or `lid-lsp` on `PATH`.

## IntelliJ plugin

The Gradle build needs JDK 21 and npm, because it builds the Navigator page from `extensions/navigator-ui`.

```sh
# Bundle lid-lsp under the name the plugin looks for (optional: without it the plugin uses lid-lsp on PATH)
cargo build --release --bin lid-lsp
mkdir -p extensions/intellij/server
cp target/release/lid-lsp extensions/intellij/server/lid-lsp-aarch64-apple-darwin   # use your platform's triple

cd extensions/intellij
./gradlew test           # JUnit unit tests
./gradlew buildPlugin    # → build/distributions/lid-intellij-<version>.zip
./gradlew runIde         # sandboxed IDE with the plugin installed
./gradlew verifyPlugin   # compatibility check against recommended IDE versions
```

The bundled binary must be named `lid-lsp-<triple>`: `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` or `x86_64-pc-windows-msvc.exe`.

The real-IDE UI suite is `e2e/run-ui-tests.sh`. It starts IntelliJ with the plugin on a copy of `extensions/test-fixtures`, runs the `uiTest` task against it, and shuts the IDE down, waiting for it to exit (it is killed after `UI_IDE_EXIT_TIMEOUT` seconds, default 30). The tests reach the IDE on ports 8082 (Remote Robot) and 9222 (the Navigator's DevTools), so the script refuses to start while anything listens on either. A passing run deletes the project copy and the IDE log (unless `UI_IDE_LOG` names it); a failing one keeps them and prints where they are. The script's exit status is the suite's. It needs `lid-lsp` and `lidc` built (`LID_BIN_DIR`, default `target/debug`). CI runs it, and the VS Code suites, in `.github/workflows/ide-e2e.yml`.

## Orca plugin

See [Orca: Develop](orca.md#develop). Its `dist/` is committed, and CI fails if it is out of date.

## Docs site

The site is MkDocs with the Material theme. Its configuration is `mkdocs.yml`, and the pages are in `docs/`.

```sh
pip install -r requirements-docs.txt && mkdocs serve
```

`mkdocs serve` rebuilds on every change at <http://127.0.0.1:8000/>. Check a change with `mkdocs build --strict`, which fails on a broken link, a broken anchor or a page missing from the nav.

The Docs workflow (`.github/workflows/docs.yml`) builds the site with `--strict` on every pull request and push to `main`, and deploys it to GitHub Pages from `main` only.

## Versioning

lid-tooling is versioned independently of the LID methodology.

| lid-tooling | `schema_version` |
|---|---|
| 0.4.x | 2 |
| 0.5.x | 1, 2 |

Patch releases are tooling fixes with no schema change. All crates, the VS Code extension, the IntelliJ plugin and the Orca plugin share one version. CI fails when the version in `orca-plugin.json`, `extensions/vscode/package.json` or `build.gradle.kts` differs from `Cargo.toml`.

## Releasing

1. Bump the version in:
    - `Cargo.toml` (`[workspace.package]`) and `Cargo.lock` (run `cargo build` to update it);
    - `extensions/intellij/build.gradle.kts`;
    - `extensions/vscode/package.json` and `extensions/vscode/package-lock.json`;
    - `extensions/orca/orca-plugin.json`.
2. Add a section for the version to `CHANGELOG.md`.
3. Merge that to `main`.
4. Tag the merge commit and push the tag:

    ```sh
    git tag v0.5.0
    git push origin v0.5.0
    ```

The tag drives everything else. The workflow also stamps the tag's version into `Cargo.toml`, `package.json` and `build.gradle.kts` before building, so the artifacts carry the tag's version even if a bump was missed; the committed files should still match. The Orca manifest is not stamped: the plugin is installed from the repository, not from a release artifact, so its committed version is the one Orca shows.

### Release pipeline

`.github/workflows/release.yml` runs on every pushed `v*` tag:

```mermaid
flowchart LR
    tag["push tag vX.Y.Z"] --> build["build<br/>5 targets"]
    tag --> creds["credentials<br/>Check release credentials"]
    build --> release["release<br/>GitHub release"]
    creds --> release
    release --> vscode["publish-extension<br/>VS Code Marketplace"]
    release --> intellij["publish-intellij<br/>JetBrains Marketplace"]
    release --> brew["update-homebrew-tap"]
```

1. **build** compiles the three binaries for each target and packages them, in parallel with **credentials**, which runs the credential check below.

    | Target triple | VS Code target | Runner |
    |---|---|---|
    | `aarch64-apple-darwin` | `darwin-arm64` | macos-15 |
    | `x86_64-apple-darwin` | `darwin-x64` | macos-15, cross-compiled |
    | `x86_64-unknown-linux-gnu` | `linux-x64` | ubuntu |
    | `aarch64-unknown-linux-gnu` | `linux-arm64` | ubuntu, via `cross` |
    | `x86_64-pc-windows-msvc` | `win32-x64` | windows-2025 |

2. **release** needs both. It creates the GitHub release with all assets and generated notes. If a credential is broken, it does not run and nothing is published.
3. Then, in parallel:
    - **publish-extension** publishes the five platform VSIXs to the VS Code Marketplace, and to Open VSX only when `OVSX_PAT` is set. It is not set, so the extension is not on Open VSX.
    - **publish-intellij** builds one plugin zip that bundles all five `lid-lsp` binaries, signs it and publishes it to the JetBrains Marketplace.
    - **update-homebrew-tap** writes `Formula/lid-tooling.rb` with the new checksums and pushes it to `EtaCassiopeia/homebrew-lid` as `Update lid-tooling to vX.Y.Z`.

Re-running a release whose version is already published is safe: "already exists" answers from the marketplaces are not treated as failures.

When the release workflow succeeds, **Install scripts** (`.github/workflows/install.yml`) installs the new release with `install.sh` on Linux and macOS and with `install.ps1` under Windows PowerShell 5.1 and PowerShell 7, and checks `lidc --version`. The same workflow runs on any pull request that changes either script. It also runs `scripts/test-install.sh` and `scripts/test-install.ps1`, which replace the downloads with local files to check that a mismatched, malformed or missing checksum for any requested binary stops the install and leaves the install directory as it was, with an existing `lidc` in place.

### Release assets

For each of the five targets:

- `lid-vX.Y.Z-<triple>.tar.gz` (`.zip` on Windows) with `lidc`, `lid-lsp`, `lid-mcp`, the README and the licenses, plus a `.sha256`;
- the standalone binaries `lidc-<triple>`, `lid-lsp-<triple>` and `lid-mcp-<triple>` (`.exe` on Windows), each with a `.sha256`;
- `lid-vscode-<vscode-target>.vsix`;
- `lid-intellij-<vscode-target>.zip`.

The VSIX and IntelliJ zips have no `.sha256`.

### Secrets

| Secret | Used for |
|---|---|
| `VSCE_PAT` | Publishing to the VS Code Marketplace as `lid-tools`. |
| `OVSX_PAT` | Publishing to Open VSX. Optional, and currently not set. |
| `JETBRAINS_MARKETPLACE_TOKEN` | Publishing to the JetBrains Marketplace. Create it at [plugins.jetbrains.com](https://plugins.jetbrains.com) → your account → Tokens. |
| `CERTIFICATE_CHAIN` | Signing the IntelliJ plugin: the contents of `chain.crt`. |
| `PRIVATE_KEY` | Signing the IntelliJ plugin: the contents of `private.pem`. |
| `PRIVATE_KEY_PASSWORD` | The key's passphrase, or an empty string if it has none. |
| `HOMEBREW_TAP_DEPLOY_KEY` | Pushing the formula: the private half of a deploy key with write access on `EtaCassiopeia/homebrew-lid`. |

Set them under **Settings → Secrets and variables → Actions**, or with `gh secret set`.

#### Plugin signing key

The JetBrains Marketplace requires a signed plugin. Generate the key pair once:

```sh
# 1. An RSA private key, encrypted
openssl genpkey -aes-256-cbc -algorithm RSA \
  -out private_encrypted.pem -pkeyopt rsa_keygen_bits:4096

# 2. Strip the passphrase (or keep it and set PRIVATE_KEY_PASSWORD)
openssl rsa -in private_encrypted.pem -out private.pem

# 3. A self-signed certificate, valid for 10 years
openssl req -key private.pem -new -x509 -days 3650 -out chain.crt
```

Store `chain.crt` as `CERTIFICATE_CHAIN`, `private.pem` as `PRIVATE_KEY`, and the passphrase (empty if stripped) as `PRIVATE_KEY_PASSWORD`.

#### Homebrew tap deploy key

The tap is pushed with a deploy key rather than a personal access token, so it does not expire. To create or replace it:

```sh
ssh-keygen -t ed25519 -N "" -C "lid-tooling release workflow" -f tap_key
gh repo deploy-key add tap_key.pub -R EtaCassiopeia/homebrew-lid --allow-write --title "lid-tooling release workflow"
gh secret set HOMEBREW_TAP_DEPLOY_KEY -R EtaCassiopeia/lid-tooling < tap_key
rm tap_key tap_key.pub
```

### Check release credentials

The **Check release credentials** workflow (`.github/workflows/release-credentials.yml`) checks that each secret still works, without publishing anything or printing the secret:

| Job | Check |
|---|---|
| `VSCE_PAT` | `vsce verify-pat lid-tools` succeeds. |
| `OVSX_PAT` | The token can publish as `lid-tools`. Passes with a warning when the secret is unset. |
| `JETBRAINS_MARKETPLACE_TOKEN` | The upload endpoint accepts the token: a request without a plugin file is refused for the missing file (400, 415 or 422). A 401 or 403, any other status, or no answer fails (`scripts/check-jetbrains-token.sh`). |
| `CERTIFICATE_CHAIN` / `PRIVATE_KEY` / `PRIVATE_KEY_PASSWORD` | The certificate has not expired (with a warning within 30 days of expiry) and the key matches it. |
| `HOMEBREW_TAP_DEPLOY_KEY` | The key can clone the tap and `git push --dry-run` to it. |

It runs:

- every Monday at 06:17 UTC;
- as the first step of every release, where a failure stops the release before anything is published;
- by hand: `gh workflow run release-credentials.yml`.

A failed job is named after the secret to renew.
