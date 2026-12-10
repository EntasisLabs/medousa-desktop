param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [switch]$SkipScreenshots
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/windows-window.ps1"
$packagePath = (Resolve-Path -LiteralPath $Package).Path
$report = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $report) { throw "Smoke output already exists: $report" }
$evidence = Join-Path $report 'receipts'
$data = Join-Path $report 'data'
$config = Join-Path $report 'config'
$extract = Join-Path $report 'package'
$web = Join-Path $report 'fixture'
New-Item -ItemType Directory -Path $evidence, $data, $config, $web | Out-Null
$beforeConfig = $env:MEDOUSA_CONFIG_DIR
$beforeData = $env:MEDOUSA_DATA_DIR
$beforeTemp = $env:TEMP
$beforeTmp = $env:TMP
$server = $app = $defaultApp = $null
$beforeTrace = $env:MEDOUSA_WINDOWS_STARTUP_TRACE

function Wait-Receipt([string]$name) {
    $deadline = [DateTime]::UtcNow.AddSeconds(50)
    do {
        if (Test-Path "$evidence/failed") { throw (Get-Content -Raw "$evidence/failed") }
        if (Test-Path "$evidence/$name") { return }
        if ($app.HasExited) { throw "App exited ($($app.ExitCode)) before $name readiness" }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Timed out waiting for $name; verify an interactive Windows desktop and WebView2 Runtime"
}

function Capture-Window([string]$name) {
    if ($SkipScreenshots) { return }
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $hwnd = [IntPtr]((Wait-MedousaWindow $app 5).window.Hwnd)
    $appHost = New-Object -ComObject WScript.Shell
    if (!$appHost.AppActivate($app.Id)) { throw "Could not activate Medousa for $name screenshot" }
    Start-Sleep -Milliseconds 650
    if (-not ('MedousaSmokeWindow' -as [type])) {
        Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class MedousaSmokeWindow {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
}
'@
    }
    if ([MedousaSmokeWindow]::GetForegroundWindow() -ne $hwnd) { throw 'Medousa is not foreground; will not capture other windows' }
    $rect = [MedousaSmokeWindow+Rect]::new()
    $dpi = [MedousaSmokeWindow]::SetThreadDpiAwarenessContext([IntPtr](-4))
    try {
        if (![MedousaSmokeWindow]::GetWindowRect($hwnd, [ref]$rect)) { throw 'GetWindowRect failed' }
        $w = $rect.Right - $rect.Left
        $h = $rect.Bottom - $rect.Top
        if ($w -le 0 -or $h -le 0) { throw 'Empty Medousa window' }
        $bitmap = [Drawing.Bitmap]::new($w, $h)
        try {
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
                # Fixture backgrounds are distinctive; sample the viewport, not the OS
                # chrome. A blank/occluded window must not pass as a visual smoke.
                $expected = if ($name -eq 'browser') { [Drawing.Color]::FromArgb(35, 73, 48) } else { [Drawing.Color]::FromArgb(19, 40, 64) }
                $matches = 0
                foreach ($x in @(55, 65, 75, 85)) {
                    foreach ($y in @(50, 60, 70, 80)) {
                        $pixel = $bitmap.GetPixel([int]($w*$x/100), [int]($h*$y/100))
                        if ([Math]::Abs($pixel.R-$expected.R) -lt 10 -and [Math]::Abs($pixel.G-$expected.G) -lt 10 -and [Math]::Abs($pixel.B-$expected.B) -lt 10) { $matches++ }
                    }
                }
                $bitmap.Save((Join-Path $report "$name.png"), [Drawing.Imaging.ImageFormat]::Png)
                if ($matches -lt 4) { throw "$name screenshot did not show the embedded fixture viewport ($matches/16 matches)" }
            } finally { $graphics.Dispose() }
        } finally { $bitmap.Dispose() }
    } finally { if ($dpi -ne [IntPtr]::Zero) { [void][MedousaSmokeWindow]::SetThreadDpiAwarenessContext($dpi) } }
}

try {
    $checksum = (Get-Content -Raw -LiteralPath "$packagePath.sha256").Trim().Split(' ')[0]
    if ((Get-FileHash -LiteralPath $packagePath -Algorithm SHA256).Hash -ne $checksum) { throw 'ZIP SHA-256 mismatch' }
    Expand-Archive -LiteralPath $packagePath -DestinationPath $extract
    $exe = Join-Path $extract 'medousa-native.exe'
    foreach ($entry in @('medousa-native.exe', 'LICENSE-MIT', 'LICENSE-APACHE', 'windows-parity.md')) {
        if (!(Test-Path -LiteralPath (Join-Path $extract $entry) -PathType Leaf)) { throw "Missing packaged file: $entry" }
    }
    # Exercise the actual no-argument portable launch independently of the
    # browser fixture. A console HWND or a hidden title is not a pass.
    $env:MEDOUSA_CONFIG_DIR = (New-Item -ItemType Directory "$report/default-config").FullName
    $env:MEDOUSA_DATA_DIR = (New-Item -ItemType Directory "$report/default-data").FullName
    $env:TEMP = $env:TMP = (New-Item -ItemType Directory "$report/temp").FullName
    $env:MEDOUSA_WINDOWS_STARTUP_TRACE = '1'
    $defaultApp = Start-Process -FilePath $exe -WorkingDirectory $extract -RedirectStandardOutput "$report/default-stdout.log" -RedirectStandardError "$report/default-stderr.log" -PassThru
    $startupWindow = Wait-MedousaWindow $defaultApp
    # Fixture launch requires a fresh (empty) receipts directory.
    $startupWindow | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$report/default-window.log"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (!(Select-String -Quiet -SimpleMatch 'Windows startup: first successful present=' -LiteralPath "$report/default-stderr.log")) {
        if ($defaultApp.HasExited -or $clock.Elapsed.TotalSeconds -ge 10) { throw 'Medousa window was visible, but RNDR did not report a successful present' }
        Start-Sleep -Milliseconds 100
    }
    Stop-Process -InputObject $defaultApp
    $env:MEDOUSA_WINDOWS_STARTUP_TRACE = $beforeTrace

    '<!doctype html><title>Medousa Windows smoke</title><style>body{font:24px system-ui;background:#234930;color:white;padding:3rem}</style><h1>Windows embedded browser</h1><p>Loopback fixture</p>' | Set-Content -LiteralPath "$web/smoke" -Encoding utf8
    # Python reports its OS-assigned port; only loopback is reachable and all
    # files below its fixture root are synthetic.
    @'
from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler
class Handler(SimpleHTTPRequestHandler):
    extensions_map = {"": "text/html; charset=utf-8"}
server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
'@ | Set-Content -LiteralPath "$report/fixture.py" -Encoding utf8
    $server = Start-Process python -ArgumentList @('-u', ('"' + "$report/fixture.py" + '"')) -WorkingDirectory $web -RedirectStandardOutput "$report/port.log" -RedirectStandardError "$report/fixture.log" -WindowStyle Hidden -PassThru
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    do {
        $port = (Get-Content -Raw -LiteralPath "$report/port.log") -as [int]
        if ($server.HasExited) { throw 'Loopback server exited; see fixture.log' }
        if (!$port) { Start-Sleep -Milliseconds 100 }
    } while (!$port -and [DateTime]::UtcNow -lt $deadline)
    if (!$port) { throw 'No loopback server port' }
    $env:MEDOUSA_CONFIG_DIR = $config
    $env:MEDOUSA_DATA_DIR = $data
    $app = Start-Process -FilePath $exe -ArgumentList @('--windows-smoke', ('"' + $evidence + '"'), "http://127.0.0.1:$port/smoke") -WorkingDirectory $extract -RedirectStandardOutput "$report/stdout.log" -RedirectStandardError "$report/stderr.log" -PassThru
    # Windows PowerShell can lose ExitCode after the process disappears unless
    # we open and retain its handle while the fixture is still running.
    $null = $app.Handle
    Wait-Receipt 'browser'
    Wait-MedousaWindow $app 5 | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$evidence/fixture-window.json"
    Capture-Window 'browser'
    New-Item -ItemType File -Path "$evidence/continue-browser" | Out-Null
    Wait-Receipt 'artifact'
    Capture-Window 'artifact'
    New-Item -ItemType File -Path "$evidence/continue-artifact" | Out-Null
    Wait-Receipt 'passed'
    if (!$app.WaitForExit(10000) -or $app.ExitCode -ne 0) { throw 'Packaged Medousa did not exit cleanly' }
    Get-Content -LiteralPath "$evidence/passed"
} finally {
    foreach ($child in @($app, $server, $defaultApp)) { if ($child -and !$child.HasExited) { Stop-Process -InputObject $child -Force } }
    $env:MEDOUSA_WINDOWS_STARTUP_TRACE = $beforeTrace
    $env:MEDOUSA_CONFIG_DIR = $beforeConfig
    $env:MEDOUSA_DATA_DIR = $beforeData
    $env:TEMP = $beforeTemp
    $env:TMP = $beforeTmp
}
