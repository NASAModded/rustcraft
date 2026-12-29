param(
    [string]$Output = "",
    [string]$Jlink = ""
)
# Builds the compact Java 21 runtime that RustCraft-Setup bundles when no Java 21 is installed.
# Uses the JDK 21 "jlink" tool (JAVA_HOME, PATH or Program Files). Output defaults to build\jre.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Output) { $Output = Join-Path $root "build\jre" }
if (-not [System.IO.Path]::IsPathRooted($Output)) { $Output = Join-Path $root $Output }

if (-not $Jlink) {
    $candidates = @()
    if ($env:JAVA_HOME) { $candidates += (Join-Path $env:JAVA_HOME "bin\jlink.exe") }
    $cmd = Get-Command jlink.exe -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }
    foreach ($pf in @($env:ProgramFiles, ${env:ProgramFiles(x86)})) {
        if ($pf -and (Test-Path $pf)) {
            Get-ChildItem $pf -Directory -ErrorAction SilentlyContinue | ForEach-Object {
                if ($_.Name -match '21') {
                    $j = Join-Path $_.FullName "bin\jlink.exe"
                    if (Test-Path $j) { $candidates += $j }
                }
            }
        }
    }
    $Jlink = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
}
if (-not $Jlink -or -not (Test-Path $Jlink)) {
    throw "jlink.exe from JDK 21 was not found. Install JDK 21 or pass -Jlink <path>."
}
$ver = (& $Jlink --version 2>&1 | Select-Object -First 1).ToString().Trim()
if ($ver -notmatch '^21\.') { throw "jlink must come from JDK 21 (found version '$ver' at $Jlink)." }

# Modules used by the vanilla 1.21.1 server (bundler + Netty/Log4j/Gson/AWT utilities).
$modules = "java.base,java.desktop,java.instrument,java.logging,java.management,java.naming,java.prefs,java.security.jgss,java.security.sasl,java.sql,java.xml,jdk.crypto.ec,jdk.localedata,jdk.management,jdk.unsupported,jdk.zipfs"
$stamp = "jlink $ver | $modules"
$marker = Join-Path $Output ".rustcraft-runtime.txt"
$javaExe = Join-Path $Output "bin\java.exe"
if ((Test-Path $javaExe) -and (Test-Path $marker) -and (((Get-Content $marker -Raw) -join "`n").Trim() -eq $stamp)) {
    Write-Host "Bundled Java 21 runtime already up to date at $Output"
    exit 0
}

$parent = Split-Path -Parent $Output
if ($parent) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
if (Test-Path $Output) { Remove-Item -Recurse -Force $Output }
Write-Host "Building bundled Java 21 runtime at $Output with $Jlink"
& $Jlink --add-modules $modules --strip-debug --no-header-files --no-man-pages --compress=zip-6 --output $Output
if ($LASTEXITCODE -ne 0) { throw "jlink failed with exit code $LASTEXITCODE" }
if (-not (Test-Path $javaExe)) { throw "jlink did not produce $javaExe" }
Set-Content -Path $marker -Value $stamp -Encoding ASCII
$mb = [math]::Round(((Get-ChildItem $Output -Recurse | Measure-Object Length -Sum).Sum / 1MB), 1)
Write-Host "Bundled Java 21 runtime ready: $Output ($mb MB)"
