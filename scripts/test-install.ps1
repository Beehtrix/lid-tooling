# Offline checks of install.ps1's checksum handling.
#
# Invoke-WebRequest is replaced by a function of the same name (functions take
# precedence over cmdlets), so no network is used. The case is passed in global
# variables because the stub runs inside install.ps1's script scope: the mode
# says what the stub serves as a .sha256 file, and LidInstallFailBin which
# binary gets it (the others get a valid checksum; empty means all of them).
# Each case starts with an existing lidc.exe in the install directory and
# checks whether the script replaced it, and that nothing else was added when
# it should fail.
#
# install.ps1 adds each case's install directory to the persistent User PATH;
# the PATH is put back afterwards, so a local run leaves no dead entries.
#
# Usage: powershell -File scripts/test-install.ps1   (or pwsh -File ...)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$Installer = Join-Path $PSScriptRoot "..\install.ps1"
$global:LidInstallTestMode = ""
$global:LidInstallFailBin = ""

function Invoke-WebRequest {
    param([string]$Uri, [string]$OutFile, [switch]$UseBasicParsing)
    if ($Uri.EndsWith(".sha256")) {
        $asset = Split-Path -Leaf ($Uri -replace '\.sha256$', '')
        $mode = $global:LidInstallTestMode
        if ($global:LidInstallFailBin -and -not $asset.StartsWith("$($global:LidInstallFailBin)-")) { $mode = "valid" }
        switch ($mode) {
            "missing"   { throw "404 Not Found: $Uri" }
            "mismatch"  { $sum = "0" * 64 }
            "malformed" { $sum = "not-a-checksum" }
            "valid"     { $sum = (Get-FileHash -Algorithm SHA256 ($OutFile -replace '\.sha256$', '')).Hash.ToLower() }
            "star"      { $sum = (Get-FileHash -Algorithm SHA256 ($OutFile -replace '\.sha256$', '')).Hash.ToLower() }
        }
        $name = Split-Path -Leaf ($Uri -replace '\.sha256$', '')
        $line = if ($mode -eq "star") { "$sum *$name`n" } else { "$sum  $name`n" }
        [IO.File]::WriteAllText($OutFile, $line)
    } else {
        [IO.File]::WriteAllText($OutFile, "new binary")
    }
}

$failures = 0

function Test-Case {
    param([string]$Mode, [bool]$ShouldInstall, [string]$ErrorLike, [string]$FailBin = "", [switch]$Mcp, [switch]$Lsp)
    $global:LidInstallTestMode = $Mode
    $global:LidInstallFailBin = $FailBin
    $dir = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid())
    New-Item -ItemType Directory -Path $dir | Out-Null
    $lidc = Join-Path $dir "lidc.exe"
    [IO.File]::WriteAllText($lidc, "old binary")

    $err = $null
    try {
        & $Installer -Version "v9.9.9" -Dir $dir -Mcp:$Mcp -Lsp:$Lsp *> $null
    } catch {
        $err = $_.Exception.Message
    }

    $content = [IO.File]::ReadAllText($lidc)
    $wanted = @("lidc")
    if ($Mcp) { $wanted += "lid-mcp" }
    if ($Lsp) { $wanted += "lid-lsp" }
    $problems = @()
    if ($ShouldInstall) {
        if ($err) { $problems += "failed: $err" }
        foreach ($bin in $wanted) {
            $exe = Join-Path $dir "$bin.exe"
            if (-not (Test-Path $exe) -or [IO.File]::ReadAllText($exe) -ne "new binary") { $problems += "$bin.exe was not installed" }
        }
    } else {
        if (-not $err) { $problems += "did not fail" }
        elseif ($err -notlike $ErrorLike) { $problems += "wrong error: $err" }
        if ($content -ne "old binary") { $problems += "lidc.exe was replaced" }
        $left = @(Get-ChildItem -Name $dir)
        if ($left.Count -ne 1) { $problems += "install dir holds: $($left -join ' ')" }
    }
    Remove-Item -Recurse -Force $dir

    $label = "$Mode"
    if ($FailBin) { $label += " ($FailBin)" }
    if ($Mcp) { $label += " -Mcp" }
    if ($Lsp) { $label += " -Lsp" }
    if ($problems.Count -eq 0) {
        Write-Host "ok   $label"
    } else {
        Write-Host "FAIL $label - $($problems -join '; ')"
        $script:failures++
    }
}

$savedUserPath = [Environment]::GetEnvironmentVariable("PATH", "User")
$savedPath = $env:PATH
try {
    Test-Case -Mode "valid"     -ShouldInstall $true
    Test-Case -Mode "star"      -ShouldInstall $true
    Test-Case -Mode "mismatch"  -ShouldInstall $false -ErrorLike "Checksum mismatch for lidc-*"
    Test-Case -Mode "malformed" -ShouldInstall $false -ErrorLike "Malformed checksum file*"
    Test-Case -Mode "missing"   -ShouldInstall $false -ErrorLike "404*"
    Test-Case -Mode "valid"     -ShouldInstall $true  -Mcp -Lsp
    # All or nothing: a bad checksum for any requested binary installs none of them.
    Test-Case -Mode "mismatch"  -ShouldInstall $false -ErrorLike "Checksum mismatch for lid-mcp-*" -FailBin "lid-mcp" -Mcp
    Test-Case -Mode "missing"   -ShouldInstall $false -ErrorLike "404*" -FailBin "lid-lsp" -Mcp -Lsp
} finally {
    [Environment]::SetEnvironmentVariable("PATH", $savedUserPath, "User")
    $env:PATH = $savedPath
    Remove-Variable -Scope Global LidInstallTestMode, LidInstallFailBin
}
if ([Environment]::GetEnvironmentVariable("PATH", "User") -ne $savedUserPath) { throw "User PATH was modified" }
if ($failures -gt 0) { throw "$failures install.ps1 check(s) failed" }
Write-Host "all install.ps1 checks passed"
