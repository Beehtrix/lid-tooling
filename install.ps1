# Install lidc, and optionally lid-mcp and lid-lsp, from the latest GitHub release.
#
# Usage (from PowerShell):
#   irm https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.ps1 | iex
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.ps1))) -Mcp
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/EtaCassiopeia/lid-tooling/main/install.ps1))) -Mcp -Lsp
#
# Parameters:
#   -Mcp        Also install lid-mcp
#   -Lsp        Also install lid-lsp (language server, used by the Orca plugin)
#   -Dir        Install directory (default: $env:LOCALAPPDATA\lid-tooling\bin)
#   -Version    Specific version tag (e.g. v0.2.3)
#
# Each binary is checked against the .sha256 file published next to it in the
# release. Every requested binary is downloaded and checked before any is
# installed: a missing or mismatched checksum for any of them stops the install
# before anything is copied into the install directory.

param(
    [switch]$Mcp,
    [switch]$Lsp,
    [string]$Dir = "$env:LOCALAPPDATA\lid-tooling\bin",
    [string]$Version = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Target = "x86_64-pc-windows-msvc"

# ── Resolve version ──────────────────────────────────────────────────────────

if (-not $Version) {
    $latest = Invoke-RestMethod "https://api.github.com/repos/EtaCassiopeia/lid-tooling/releases/latest"
    $Version = $latest.tag_name
}

Write-Host "Installing lid-tooling $Version for Windows x64"

$BaseUrl = "https://github.com/EtaCassiopeia/lid-tooling/releases/download/$Version"

# ── Install directory ────────────────────────────────────────────────────────

if (-not (Test-Path $Dir)) {
    New-Item -ItemType Directory -Path $Dir | Out-Null
}

# Add to PATH for the current session and persistently for the user
$userPath = [Environment]::GetEnvironmentVariable("PATH", "User")
if ($userPath -notlike "*$Dir*") {
    [Environment]::SetEnvironmentVariable("PATH", "$userPath;$Dir", "User")
    $env:PATH = "$env:PATH;$Dir"
    Write-Host "  Added $Dir to PATH"
}

# ── Download helper ──────────────────────────────────────────────────────────

$Tmp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid())
New-Item -ItemType Directory -Path $Tmp | Out-Null

# Downloads $Name into $Tmp and checks it; nothing is installed yet.
function Get-Bin {
    param([string]$Name)
    Write-Host "  -> $Name"
    $asset   = "$Name-$Target.exe"
    $exe     = Join-Path $Tmp $asset
    $sumFile = "$exe.sha256"
    Invoke-WebRequest -Uri "$BaseUrl/$asset" -OutFile $exe -UseBasicParsing
    # Read from a file: Windows PowerShell 5.1 returns an octet-stream body as bytes.
    Invoke-WebRequest -Uri "$BaseUrl/$asset.sha256" -OutFile $sumFile -UseBasicParsing

    # sha256sum format: "<hex>  <name>", or "<hex> *<name>" in binary mode.
    $expected = ((Get-Content -Raw $sumFile).Trim() -split '\s+')[0]
    if ($expected -notmatch '^[0-9a-fA-F]{64}$') {
        throw "Malformed checksum file for $asset"
    }
    $actual = (Get-FileHash -Algorithm SHA256 $exe).Hash
    if ($actual -ne $expected) {
        throw "Checksum mismatch for ${asset}: expected $expected, got $actual"
    }
}

$Bins = @("lidc")
if ($Mcp) { $Bins += "lid-mcp" }
if ($Lsp) { $Bins += "lid-lsp" }

# All or nothing: every binary is downloaded and verified before any is
# installed, so a failed check never leaves a new lidc beside an old lid-mcp.
try {
    foreach ($name in $Bins) { Get-Bin $name }
    foreach ($name in $Bins) {
        Move-Item -Force (Join-Path $Tmp "$name-$Target.exe") (Join-Path $Dir "$name.exe")
    }
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}

Write-Host ""
Write-Host "Done!  Try:  lidc --version"
if ($Mcp) { Write-Host "       and:  lid-mcp --help" }
Write-Host ""
Write-Host "Note: open a new terminal for the PATH change to take effect."
