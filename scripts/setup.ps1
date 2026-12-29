param(
    [string]$Version = "1.21.1",
    [string]$OutDir = (Join-Path $PSScriptRoot "..\assets")
)

# RustCraft does not bundle any Mojang assets. This script fetches the official
# Minecraft: Java Edition 1.21.1 client jar from Mojang's public download servers
# (or reuses a copy in the local Fabric Loom cache) so RustCraft can read the
# texture atlas, block models, language strings and HUD sprites from it.

$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$dest = Join-Path $OutDir "minecraft-client.jar"

function Get-Sha1([string]$Path) {
    return (Get-FileHash -Algorithm SHA1 -Path $Path).Hash.ToLower()
}

# 1) Reuse a local Fabric Loom cache copy when present.
$cacheJar = Join-Path $env:USERPROFILE ".gradle\caches\fabric-loom\$Version\minecraft-client.jar"
if (Test-Path $cacheJar) {
    Copy-Item $cacheJar $dest -Force
    Write-Host "Copied Minecraft $Version client jar from the local Fabric Loom cache:"
    Write-Host "  $dest"
    exit 0
}

# 2) Otherwise download from Mojang's public version manifest.
$manifest = Invoke-RestMethod -Uri "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json" -UseBasicParsing
$entry = $manifest.versions | Where-Object { $_.id -eq $Version } | Select-Object -First 1
if (-not $entry) {
    throw "Version $Version was not found in Mojang's version manifest. Try -Version 1.21.1."
}
$meta = Invoke-RestMethod -Uri $entry.url -UseBasicParsing
$client = $meta.downloads.client
if ((Test-Path $dest) -and ((Get-Sha1 $dest) -eq $client.sha1)) {
    Write-Host "Minecraft $Version client jar is already up to date: $dest"
    exit 0
}

Write-Host "Downloading Minecraft $Version client jar ($([math]::Round($client.size / 1MB, 1)) MB) from Mojang..."
Invoke-WebRequest -Uri $client.url -OutFile $dest -UseBasicParsing
$actual = Get-Sha1 $dest
if ($actual -ne $client.sha1) {
    Remove-Item $dest -Force -ErrorAction SilentlyContinue
    throw "SHA-1 verification failed (expected $($client.sha1), got $actual)."
}
Write-Host "Saved $dest (SHA-1 verified)."
