# Build and stage an unsigned portable x64 ZIP (not an installer or deployment).
param([string]$OutputDirectory = 'target/bundle-windows')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
    if (Test-Path -LiteralPath $out) { throw "Package output already exists: $out" }
    $target = Join-Path $root 'target'
    cargo build --locked --release --target x86_64-pc-windows-msvc --target-dir $target --bin medousa-native --no-default-features --features native-browser
    if ($LASTEXITCODE -ne 0) { throw "Windows build failed ($LASTEXITCODE)" }
    $staging = Join-Path ([IO.Path]::GetTempPath()) ('medousa-package-' + [Guid]::NewGuid())
    try {
        New-Item -ItemType Directory -Path $staging, $out | Out-Null
        Copy-Item -LiteralPath (Join-Path $target 'x86_64-pc-windows-msvc/release/medousa-native.exe'), 'LICENSE-MIT', 'LICENSE-APACHE', 'docs/windows-parity.md' -Destination $staging
        $zip = Join-Path $out 'medousa-windows-x64.zip'
        Compress-Archive -Path (Join-Path $staging '*') -DestinationPath $zip
        $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  medousa-windows-x64.zip" | Set-Content -Encoding ascii -LiteralPath "$zip.sha256"
        Write-Output "Packaged: $zip (SHA-256 $hash)"
    } finally {
        if (Test-Path -LiteralPath $staging) { Remove-Item -Recurse -Force -LiteralPath $staging }
    }
} finally { Pop-Location }
