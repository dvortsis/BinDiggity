# End-to-end runner for the BinDiggity daily-use audit harness.
param(
    [Parameter(Mandatory=$true)][string]$AppExe,
    [string]$PrevAppExe = "",
    [string]$StaticDir = "frontend/dist",
    [string]$FfmpegExe = "",
    [long]$Posts = 100000000,
    [int]$CrawlArticles = 250000,
    [string]$ScratchDir = "$env:TEMP\bindiggity-audit-scratch",
    [string]$ResultsDir = "audit-report-2026-12-26-daily-use/results",
    [switch]$SkipSeed,
    [switch]$SkipFaults
)

$ErrorActionPreference = "Stop"
$HarnessDir = Split-Path -Parent $MyInvocation.MyCommand.Path
New-Item -ItemType Directory -Force $ScratchDir, $ResultsDir | Out-Null

# 1. Calibrate slow_io
$ioDir = Join-Path $ScratchDir "io-load"
python "$HarnessDir\slow_io.py" calibrate --dir $ioDir --workers 10 --worker-mb 128 --probe-mb 128 --read-ratio 0.3 --fsync-every 1 --reads 200 --syncs 30 --out (Join-Path $ResultsDir "slow-io-calibration.json")

# 2. Seed catalog if requested
$dataRoot = Join-Path $ScratchDir "root-audit"
if (-not $SkipSeed) {
    if (Test-Path $dataRoot) { Remove-Item $dataRoot -Recurse -Force }
    # Pre-initialize data root with bindiggity-app.exe so Windows private DACL + marker file match runtime.
    $env:BINDIGGITY_BIND = "127.0.0.1:18089"
    $env:BINDIGGITY_MODE = "loopback"
    $env:BINDIGGITY_DATA_ROOT = $dataRoot
    $env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS = "true"
    $env:BINDIGGITY_STATIC_DIR = $StaticDir
    $initProc = Start-Process -FilePath $AppExe -PassThru -NoNewWindow
    for ($i = 0; $i -lt 40; $i++) {
        try { if ((Invoke-WebRequest "http://127.0.0.1:18089/api/v1/health" -UseBasicParsing -TimeoutSec 1).StatusCode -eq 200) { break } } catch {}
        Start-Sleep -Milliseconds 200
    }
    if ($initProc -and -not $initProc.HasExited) { taskkill /F /PID $initProc.Id 2>$null | Out-Null }
    Start-Sleep -Milliseconds 500
    Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT -ErrorAction SilentlyContinue

    $seederExe = Join-Path $HarnessDir "seeder\target\release\bindiggity-audit-seeder.exe"
    if (-not (Test-Path $seederExe)) {
        cargo build --release --manifest-path (Join-Path $HarnessDir "seeder\Cargo.toml") --target-dir (Join-Path $ScratchDir "seeder-target")
        $seederExe = Join-Path $ScratchDir "seeder-target\release\bindiggity-audit-seeder.exe"
    }
    & $seederExe --out $dataRoot --posts $Posts | Tee-Object (Join-Path $ResultsDir "seeder-summary.json")
}

# 3. Start NNTP simulator
$simDir = Join-Path $ScratchDir "nntp-sim"
$readyFile = Join-Path $simDir "ready.json"
if (Test-Path $readyFile) { Remove-Item $readyFile -Force }
$simArgs = @("$HarnessDir\nntp_sim.py", "--dir", $simDir, "--crawl-articles", "$CrawlArticles", "--ready-file", $readyFile)
if ($FfmpegExe) { $simArgs += @("--ffmpeg", $FfmpegExe) }
$simProc = Start-Process -FilePath "python" -ArgumentList $simArgs -PassThru -NoNewWindow
for ($i = 0; $i -lt 60; $i++) {
    if (Test-Path $readyFile) { break }
    Start-Sleep -Milliseconds 500
}
if (-not (Test-Path $readyFile)) { throw "NNTP simulator did not write ready.json" }

# 4. Start slow_io background load
$stopIo = Join-Path $ioDir "stop.flag"
if (Test-Path $stopIo) { Remove-Item $stopIo -Force }
$ioProc = Start-Process -FilePath "python" -ArgumentList @("$HarnessDir\slow_io.py", "run", "--dir", $ioDir, "--workers", "10", "--worker-mb", "128", "--read-ratio", "0.3", "--fsync-every", "1", "--stop-file", $stopIo) -PassThru -NoNewWindow

try {
    # 5. Run Journeys 1-6 (Idle + During-Crawl)
    $jArgs = @(
        "$HarnessDir\drive_journeys.mjs",
        "--app-exe", $AppExe,
        "--root", $dataRoot,
        "--sim-ready", $readyFile,
        "--static-dir", $StaticDir,
        "--crawl-articles", "$CrawlArticles",
        "--configure-providers",
        "--out", (Join-Path $ResultsDir "journeys-1-6.json")
    )
    if ($FfmpegExe) { $jArgs += @("--ffmpeg", $FfmpegExe) }
    node @jArgs

    # 6. Run Journeys 7-8 if PrevAppExe supplied and not skipped
    if (-not $SkipFaults -and $PrevAppExe) {
        pwsh -File "$HarnessDir\fault_and_upgrade.ps1" `
            -AppExe $AppExe -PrevAppExe $PrevAppExe -StaticDir $StaticDir `
            -SimReadyFile $readyFile -WorkDir (Join-Path $ScratchDir "fault-work") `
            -FfmpegExe $FfmpegExe -OutJson (Join-Path $ResultsDir "journeys-7-8.json")
    }
} finally {
    Set-Content -Path $stopIo -Value "stop"
    Start-Sleep -Seconds 2
    if ($simProc -and -not $simProc.HasExited) { taskkill /F /PID $simProc.Id 2>$null | Out-Null }
    if ($ioProc -and -not $ioProc.HasExited) { taskkill /F /PID $ioProc.Id 2>$null | Out-Null }
}
