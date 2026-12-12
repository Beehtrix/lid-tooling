# Installation

This page covers every way to install the LID tools: the editor extensions, the command-line tools (`lidc`, `lid-mcp`, `lid-lsp`) and the Orca plugin. Current version: 0.5.0.

## Which do I need

| You want to | Install |
|-------------|---------|
| Work in VS Code or a VS Code-based editor | The [VS Code extension](#vs-code). It bundles `lid-lsp`. |
| Work in IntelliJ IDEA or another JetBrains IDE | The [JetBrains plugin](#jetbrains-ides). It bundles `lid-lsp`. Add `lidc` if you want **Initialize LID Project**. |
| Run checks in CI or a terminal | [`lidc`](#command-line-tools) |
| Give AI coding agents the LID tools | [`lid-mcp`](#command-line-tools), then configure your client in [MCP server](mcp.md) |
| Use LID in Orca | `lidc`, `lid-mcp` and `lid-lsp` from [Command-line tools](#command-line-tools), then the [Orca plugin](#orca) |

## VS Code

Requires VS Code 1.85 or later.

### From the Marketplace

Search **LID** in the Extensions panel and click **Install**, or open the [VS Code Marketplace page](https://marketplace.visualstudio.com/items?itemName=lid-tools.lid). The extension id is `lid-tools.lid`.

```sh
code --install-extension lid-tools.lid
```

!!! note
    `code --install-extension` can fail with a certificate error on machines with SSL inspection. The Extensions panel works behind such proxies; so does installing a VSIX (below).

The Marketplace publishes one build per platform, and each bundles the matching `lid-lsp`, so nothing else is needed. The extension looks for `lid-lsp` in this order: the `lid.serverPath` setting, the bundled binary, then `lid-lsp` on `PATH`.

### Other VS Code-based editors (VSIX)

The extension is **not** published to Open VSX, so Cursor, Windsurf, VSCodium and Positron will not find it by searching. Install the VSIX from a GitHub release instead:

1. Download `lid-vscode-<platform>.vsix` from the [latest release](https://github.com/EtaCassiopeia/lid-tooling/releases/latest). `<platform>` is one of `darwin-arm64`, `darwin-x64`, `linux-x64`, `linux-arm64`, `win32-x64`.
2. In the Extensions panel, choose **⋯ → Install from VSIX…** and select the file. Or use the editor's command line, the equivalent of `code --install-extension lid-vscode-darwin-arm64.vsix`.

The VSIX bundles `lid-lsp` for its platform. The same file works in VS Code itself.

!!! tip
    Cursor and Windsurf can also run `lid-mcp` through their own MCP support. See [MCP server](mcp.md).

See [VS Code](vscode.md) for what the extension does.

## JetBrains IDEs

Requires a JetBrains IDE at version 2024.3 or later (build 243+): IntelliJ IDEA, GoLand, PyCharm, RustRover, WebStorm and the others. The plugin depends on the **LSP4IJ** plugin.

### From the Marketplace

Open **Settings → Plugins → Marketplace**, search **LID** and click **Install**, or use the [JetBrains Marketplace page](https://plugins.jetbrains.com/plugin/32047-lid--linked-intent-development). The IDE installs LSP4IJ along with it.

The Marketplace plugin bundles `lid-lsp` for all five [supported platforms](#supported-platforms) and picks the one for your machine.

### From disk

1. Install **LSP4IJ** from the Marketplace first; a disk install does not fetch it.
2. Download `lid-intellij-<platform>.zip` from the [latest release](https://github.com/EtaCassiopeia/lid-tooling/releases/latest), for example `lid-intellij-darwin-arm64.zip`. `<platform>` uses the same names as the VSIX.
3. Open **Settings → Plugins → ⚙ → Install Plugin from Disk…**, select the zip and restart when prompted.

Each zip bundles `lid-lsp` for its platform as `server/lid-lsp-<target-triple>`.

The plugin looks for `lid-lsp` in this order: the `lid.serverPath` setting (**Settings → Tools → LID**), the bundled binary, then `lid-lsp` on `PATH`. To build the plugin yourself, see [Development](contributing.md).

See [IntelliJ IDEA](intellij.md) for what the plugin does.

## Command-line tools

Three binaries:

| Binary | Purpose |
|--------|---------|
| `lidc` | The checker and scaffolder. See [lidc CLI](cli.md). |
| `lid-mcp` | MCP server for AI coding agents. See [MCP server](mcp.md). |
| `lid-lsp` | Language server. The editor extensions bundle it; Orca needs it on `PATH`. |

=== "Homebrew"

    macOS (Apple silicon and Intel) and Linux (x86_64 and ARM64):

    ```sh
    brew tap EtaCassiopeia/lid
    brew install lid-tooling
    ```

    Installs `lidc`, `lid-mcp` and `lid-lsp` on `PATH`.

=== "install.sh"

    macOS (Apple silicon and Intel) and Linux (x86_64 and ARM64). The script installs `lidc`, plus `lid-mcp` and `lid-lsp` when asked:

    ```sh
    # lidc only
    curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash

    # lidc + lid-mcp
    curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash -s -- --mcp

    # lidc + lid-mcp + lid-lsp (what the Orca plugin needs)
    curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash -s -- --mcp --lsp

    # a given version, into a directory you own
    curl -fsSL https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.sh | bash -s -- --version v0.5.0 --dir "$HOME/.local/bin"
    ```

    | Flag | Effect |
    |------|--------|
    | `--mcp` | Also install `lid-mcp` |
    | `--lsp` | Also install `lid-lsp` |
    | `--dir DIR` | Install into `DIR` instead of `/usr/local/bin`. The directory is created if missing; `sudo` is used when it is not writable. |
    | `--version vX.Y.Z` | Install that release tag instead of the latest |

=== "Windows"

    Windows x64 only. Run in PowerShell:

    ```powershell
    # lidc only
    irm https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.ps1 | iex

    # lidc + lid-mcp
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.ps1))) -Mcp

    # lidc + lid-mcp + lid-lsp
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.ps1))) -Mcp -Lsp
    ```

    | Parameter | Effect |
    |-----------|--------|
    | `-Mcp` | Also install `lid-mcp` |
    | `-Lsp` | Also install `lid-lsp` |
    | `-Dir <path>` | Install into `<path>` instead of `$env:LOCALAPPDATA\lid-tooling\bin` |
    | `-Version vX.Y.Z` | Install that release tag instead of the latest |

    The script adds the install directory to your user `PATH`. Open a new terminal to pick it up.

=== "Cargo"

    Builds from source. Requires Rust 1.88 or later.

    ```sh
    cargo install --git https://github.com/EtaCassiopeia/lid-tooling lid-cli lid-mcp lid-lsp
    ```

    The package for `lidc` is `lid-cli`. Drop `lid-mcp` or `lid-lsp` from the list if you don't need them.

=== "From a release archive"

    Each [release](https://github.com/EtaCassiopeia/lid-tooling/releases/latest) has an archive per platform with all three binaries, the README and the licenses: `lid-vX.Y.Z-<target-triple>.tar.gz` (`.zip` on Windows). For example:

    ```sh
    tar -xzf lid-v0.5.0-aarch64-apple-darwin.tar.gz
    sudo install lid-v0.5.0-aarch64-apple-darwin/lidc lid-v0.5.0-aarch64-apple-darwin/lid-mcp lid-v0.5.0-aarch64-apple-darwin/lid-lsp /usr/local/bin/
    ```

    Each binary is also attached on its own as `lidc-<target-triple>`, `lid-mcp-<target-triple>` and `lid-lsp-<target-triple>` (with `.exe` on Windows). These are the files the install scripts download.

Check the install:

```sh
lidc --version
```

### Verifying downloads

`install.sh` and `install.ps1` check every binary they download against the `.sha256` file published beside it, and stop without installing anything on a mismatch or a missing checksum file. Every requested binary is checked before any is installed, so with `--mcp` a bad `lid-mcp` checksum leaves `lidc` as it was too. `install.sh` uses `sha256sum`, or `shasum` on macOS, and stops if neither is installed.

To check a file you downloaded yourself, fetch its `.sha256` too. Every archive and standalone binary in a release has one:

=== "macOS"

    ```sh
    shasum -a 256 -c lidc-aarch64-apple-darwin.sha256
    ```

=== "Linux"

    ```sh
    sha256sum -c lidc-x86_64-unknown-linux-gnu.sha256
    ```

=== "Windows"

    ```powershell
    (Get-FileHash lidc-x86_64-pc-windows-msvc.exe -Algorithm SHA256).Hash
    Get-Content lidc-x86_64-pc-windows-msvc.exe.sha256
    ```

    Compare the two hashes; `Get-FileHash` prints upper case.

The VSIX and JetBrains zips have no `.sha256` file.

## Supported platforms

Release binaries, the VSIX and the plugin zips are built for these five targets. Homebrew and `install.sh` cover the four macOS and Linux targets, `install.ps1` the Windows one.

| Platform | Target triple | VSIX / plugin zip name |
|----------|---------------|------------------------|
| macOS, Apple silicon | `aarch64-apple-darwin` | `darwin-arm64` |
| macOS, Intel | `x86_64-apple-darwin` | `darwin-x64` |
| Linux x86_64 | `x86_64-unknown-linux-gnu` | `linux-x64` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` | `linux-arm64` |
| Windows x64 | `x86_64-pc-windows-msvc` | `win32-x64` |

There are no Windows ARM or musl (Alpine) builds. On other platforms, build from source with Cargo.

## Orca

The Orca plugin is installed from a checkout of this repository and needs `lidc`, `lid-mcp` and `lid-lsp` on `PATH`. See [Orca](orca.md#install).
