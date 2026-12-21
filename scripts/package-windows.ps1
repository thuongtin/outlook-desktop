param(
    [string]$Version = "0.1.0"
)

$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
try {
    Write-Host "Building release binary (x86_64 Windows)..."
    cargo build --release --bin outlook-desktop
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $DistDir = Join-Path $Root "dist"
    $StageDir = Join-Path $DistDir "Outlook-Desktop-v$Version-windows-x86_64"
    $ZipPath = Join-Path $DistDir "Outlook-Desktop-v$Version-windows-x86_64.zip"

    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    Copy-Item (Join-Path $Root "target\release\outlook-desktop.exe") (Join-Path $StageDir "outlook-desktop.exe")
    if (Test-Path (Join-Path $Root "README.md")) {
        Copy-Item (Join-Path $Root "README.md") (Join-Path $StageDir "README.md")
    }
    if (Test-Path (Join-Path $Root "LICENSE")) {
        Copy-Item (Join-Path $Root "LICENSE") (Join-Path $StageDir "LICENSE")
    }

    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
    $Hash = (Get-FileHash -Algorithm SHA256 $ZipPath).Hash.ToLowerInvariant()
    Write-Host "Packaged: $ZipPath"
    Write-Host "SHA256:   $Hash"
}
finally {
    Pop-Location
}
