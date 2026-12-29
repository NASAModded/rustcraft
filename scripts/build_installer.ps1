param(
    [string]$Version = "",
    [string]$Iscc = ""
)
# Builds dist\RustCraft-Setup-<version>.exe with Inno Setup 6 and writes dist\SHA256SUMS.txt.
# Prerequisite: dist\RustCraft.exe (copy target\release\rustcraft.exe there after a release build).
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Version) {
    $m = Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $m) { throw "could not read version from Cargo.toml" }
    $Version = $m.Matches[0].Groups[1].Value
}

$exe = Join-Path $root "dist\RustCraft.exe"
if (-not (Test-Path $exe)) {
    throw "dist\RustCraft.exe not found. Run 'cargo build --release', then copy target\release\rustcraft.exe to dist\RustCraft.exe."
}

if (-not $Iscc) {
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe"),
        (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
        (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe")
    )
    $Iscc = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $Iscc) {
        $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($cmd) { $Iscc = $cmd.Source }
    }
}
if (-not $Iscc -or -not (Test-Path $Iscc)) {
    throw "Inno Setup 6 (ISCC.exe) was not found. Install it from https://jrsoftware.org/isdl.php or pass -Iscc <path>."
}

# Build (or reuse) the compact bundled Java 21 runtime installed when the target machine has no
# Java 21 (singleplayer runs the official vanilla server on it).
$runtimeDir = Join-Path $root "build\jre"
& (Join-Path $root "scripts\build_runtime.ps1") -Output $runtimeDir
if (-not (Test-Path (Join-Path $runtimeDir "bin\java.exe"))) {
    throw "bundled Java 21 runtime was not built at $runtimeDir"
}

Write-Host "Building RustCraft installer v$Version with $Iscc"
& $Iscc "/DAppVersion=$Version" (Join-Path $root "installer\rustcraft.iss") | Out-Host
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

$setup = Join-Path $root "dist\RustCraft-Setup-$Version.exe"
if (-not (Test-Path $setup)) { throw "expected installer not found: $setup" }

$lines = @()
foreach ($name in @("RustCraft-Setup-$Version.exe", "RustCraft.exe")) {
    $p = Join-Path $root "dist\$name"
    if (Test-Path $p) {
        $hash = (Get-FileHash -Algorithm SHA256 -Path $p).Hash.ToLower()
        $lines += "$hash  $name"
    }
}
$sums = Join-Path $root "dist\SHA256SUMS.txt"
[System.IO.File]::WriteAllText($sums, (($lines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding($false)))

Write-Host ""
Write-Host ("Installer: " + $setup + " (" + [math]::Round((Get-Item $setup).Length / 1MB, 2) + " MB)")
Write-Host ("Checksums: " + $sums)
Get-Content $sums | ForEach-Object { Write-Host ("  " + $_) }
