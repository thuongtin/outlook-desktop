# Builds dist\Outlook-Desktop-v<version>-windows-x64.zip on Windows.
# Needs the MSVC Rust toolchain with the Windows SDK, Node.js 22.13+ and Bun 1.3.9
# (set BUN to use another installation of that version).
# Runs on Windows PowerShell 5.1 and PowerShell 7. Keep this file ASCII only:
# 5.1 reads a script without a byte order mark in the ANSI code page.
$ErrorActionPreference = "Stop"

$BunVersion = "1.3.9"
$Target = "x86_64-pc-windows-msvc"
$Root = Split-Path -Parent $PSScriptRoot
$McpDir = Join-Path $Root "mcp"
$DistDir = Join-Path $Root "dist"

# A native command reports failure by its exit code only. Windows PowerShell 5.1
# would otherwise stop at the first stderr line when the output is redirected.
function Invoke-Native {
    param([string]$Command, [string[]]$Arguments)
    $ErrorActionPreference = "Continue"
    $global:LASTEXITCODE = $null
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Command $($Arguments -join ' ') failed with exit code $LASTEXITCODE"
    }
}

function Get-WorkspaceVersion {
    $manifest = [IO.File]::ReadAllText((Join-Path $Root "Cargo.toml"))
    if ($manifest -notmatch '\[workspace\.package\]\s+version = "([^"]+)"') {
        throw "No workspace version found in Cargo.toml"
    }
    return $Matches[1]
}

# Sends initialize to the built sidecar and expects its serverInfo back.
function Test-Sidecar {
    param([string]$Path)
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Path
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $request = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"package","version":"1"}}}'
        # Raw bytes after an empty line: .NET may have written a byte order mark
        # to the pipe already, and the sidecar skips a line holding only that.
        $bytes = [Text.Encoding]::ASCII.GetBytes("`n$request`n")
        $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
        $process.StandardInput.BaseStream.Flush()
        $process.StandardInput.Close()
        if (-not $process.WaitForExit(30000)) {
            throw "The MCP sidecar did not exit within 30 seconds"
        }
        if ($process.ExitCode -ne 0 -or $stdout.Result -notmatch '"serverInfo"') {
            throw "The MCP sidecar does not answer initialize (exit code $($process.ExitCode)): $($stderr.Result)"
        }
    }
    finally {
        if (-not $process.HasExited) { $process.Kill() }
        $process.Dispose()
    }
}

Push-Location $Root
try {
    $Version = Get-WorkspaceVersion
    $Name = "Outlook-Desktop-v$Version-windows-x64"
    $StageDir = Join-Path $DistDir $Name
    $ZipPath = Join-Path $DistDir "$Name.zip"

    # Checked before the long build.
    $Bun = if ($env:BUN) { $env:BUN } else { "bun" }
    foreach ($tool in @("rustup", "cargo", "node", "npm.cmd", $Bun)) {
        if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
            throw "Required tool not found: $tool"
        }
    }
    # A release is built by the Cargo of the rustup toolchain, not by a replacement
    # on PATH: huacnlee/cargo ignores CARGO_TARGET_DIR and prunes .\target.
    $env:PATH = "$(Split-Path (Invoke-Native 'rustup' @('which', 'cargo')));$env:PATH"
    $foundCargo = "$(Invoke-Native 'cargo' @('-V'))".Trim()
    if ($foundCargo -match 'huacnlee/cargo') {
        throw "The Cargo of the rustup toolchain is required, found $foundCargo"
    }
    $foundBun = "$(Invoke-Native $Bun @('--version'))".Trim()
    if ($foundBun -ne $BunVersion) {
        throw "Bun $BunVersion is required, found $foundBun"
    }

    # A package of an earlier run must not survive a failed one.
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }

    Write-Host "Building release binary $Version (CARGO_BUILD_JOBS=4)..."
    $env:CARGO_BUILD_JOBS = "4"
    Invoke-Native "cargo" @("build", "--release", "--locked", "-p", "outlook-app", "--target", $Target)
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
    $binary = Join-Path (Join-Path (Join-Path $targetDir $Target) "release") "outlook-desktop.exe"

    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
    Copy-Item $binary (Join-Path $StageDir "outlook-desktop.exe")

    Write-Host "Building MCP sidecar..."
    $sidecar = Join-Path $StageDir "outlook-mcp.exe"
    Push-Location $McpDir
    try {
        Invoke-Native "npm.cmd" @("ci", "--ignore-scripts", "--no-audit", "--no-fund")
        Invoke-Native "node" @("build.mjs", "--compile", "--target", "bun-windows-x64", "--outfile", $sidecar)
    }
    finally {
        Pop-Location
    }

    Write-Host "Running MCP sidecar self-test..."
    Test-Sidecar $sidecar

    Copy-Item (Join-Path $Root "LICENSE") (Join-Path $StageDir "LICENSE")
    Copy-Item (Join-Path (Join-Path $McpDir "dist") "THIRD_PARTY_NOTICES.txt") (Join-Path $StageDir "MCP-THIRD-PARTY-NOTICES.txt")
    # With a byte order mark, so that every Windows editor shows the Vietnamese text.
    $readme = [IO.File]::ReadAllText((Join-Path $Root "packaging\windows\README.txt"), [Text.Encoding]::UTF8)
    $readme = $readme.Replace("{{VERSION}}", $Version) -replace "`r?`n", "`r`n"
    [IO.File]::WriteAllText((Join-Path $StageDir "README.txt"), $readme, (New-Object Text.UTF8Encoding $true))

    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal
    $hash = (Get-FileHash -Algorithm SHA256 $ZipPath).Hash.ToLowerInvariant()
    Write-Host "Packaged: $ZipPath"
    Write-Host "SHA256:   $hash"
}
catch {
    Write-Host "ERROR: $_" -ForegroundColor Red
    exit 1
}
finally {
    Pop-Location
}
exit 0
