param(
    [string]$Binary = "target/release/hyshot.exe",
    [string]$OutDir = "target/windows"
)

$ErrorActionPreference = "Stop"

$Root = (Resolve-Path (Join-Path $PSScriptRoot "../..")).Path
$CargoToml = Get-Content (Join-Path $Root "Cargo.toml") -Raw
if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    throw "Unable to parse version from Cargo.toml"
}

$BinPath = if ([System.IO.Path]::IsPathRooted($Binary)) { $Binary } else { Join-Path $Root $Binary }
if (-not (Test-Path $BinPath)) {
    throw "Binary not found: $BinPath"
}

$OutPath = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $Root $OutDir }
New-Item -ItemType Directory -Force -Path $OutPath | Out-Null

$StageDir = Join-Path $OutPath "Hyshot-$Version-x86_64-windows"
if (Test-Path $StageDir) {
    Remove-Item -Recurse -Force $StageDir
}
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item $BinPath (Join-Path $StageDir "hyshot.exe")
$IcoPath = Join-Path $Root "resources/hyshot.ico"
if (Test-Path $IcoPath) {
    Copy-Item $IcoPath (Join-Path $StageDir "hyshot.ico")
}
foreach ($doc in @("README.md", "LICENSE.md", "NOTICE.md", "config.example.toml")) {
    $src = Join-Path $Root $doc
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $StageDir $doc)
    }
}

$ZipPath = Join-Path $OutPath "Hyshot-$Version-x86_64-windows.zip"
if (Test-Path $ZipPath) {
    Remove-Item -Force $ZipPath
}
Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
Remove-Item -Recurse -Force $StageDir

Write-Host "Built $ZipPath"
