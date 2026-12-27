# Repeatable runner for the BinDiggity visual UX/UI review.
# Usage: pwsh -File ui-review-2026-12-26/scripts/run_ui_review.ps1
param(
    [string]$AppExe = "C:\src\Github\BinDiggity\target\release\bindiggity-app.exe",
    [string]$MediaWorker = "C:\src\Github\BinDiggity\target\release\bindiggity-media-worker.exe",
    [string]$StaticDir = "C:\src\Github\BinDiggity\frontend\dist",
    [string]$MediaDir = "C:\src\Github\BinDiggity\docs\design\workspace-redesign\media",
    [string]$Scratch = "$env:TEMP\bindiggity-ui-review-2026-12-26",
    [string]$ReviewDir = "C:\src\Github\BinDiggity\ui-review-2026-12-26"
)

$ErrorActionPreference = "Stop"
$Scripts = Split-Path -Parent $MyInvocation.MyCommand.Path

Write-Host "1/6 Initializing isolated scratch roots in $Scratch ..."
Remove-Item "$Scratch\root-empty", "$Scratch\root-rich" -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$Scratch\sim", "$Scratch\captures" | Out-Null

$env:BINDIGGITY_MODE = "loopback"
$env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS = "true"
$env:BINDIGGITY_STATIC_DIR = $StaticDir
$env:BINDIGGITY_MEDIA_WORKER = $MediaWorker
foreach ($pair in @(@("root-empty", 18981), @("root-rich", 18982))) {
    $env:BINDIGGITY_DATA_ROOT = Join-Path $Scratch $pair[0]
    $env:BINDIGGITY_BIND = "127.0.0.1:$($pair[1])"
    $p = Start-Process -FilePath $AppExe -PassThru -NoNewWindow
    for ($i = 0; $i -lt 50; $i++) {
        try { if ((Invoke-WebRequest "http://127.0.0.1:$($pair[1])/api/v1/health" -UseBasicParsing -TimeoutSec 1).StatusCode -eq 200) { break } } catch {}
        Start-Sleep -Milliseconds 150
    }
    if (-not $p.HasExited) { taskkill /F /PID $p.Id 2>$null | Out-Null }
    Start-Sleep -Milliseconds 250
}

Write-Host "2/6 Starting isolated dual-provider TLS NNTP simulator ..."
$simProc = Start-Process -FilePath "python" -ArgumentList @(
    "$Scripts\nntp_review_sim.py",
    "--dir", "$Scratch\sim",
    "--media-dir", $MediaDir,
    "--ready-file", "$Scratch\sim\ready.json",
    "--crawl-articles", "35000"
) -PassThru -NoNewWindow

try {
    for ($i = 0; $i -lt 40; $i++) { if (Test-Path "$Scratch\sim\ready.json") { break }; Start-Sleep -Milliseconds 250 }

    Write-Host "3/6 Seeding isolated synthetic rich fixture ..."
    python "$Scripts\seed_review_fixture.py" --root "$Scratch\root-rich" --primary-port 16630 --fill-port 16631

    Write-Host "4/6 Running full Chrome CDP capture suite ..."
    node "$Scripts\capture_ui_review.mjs" --app-exe $AppExe --media-worker $MediaWorker --static-dir $StaticDir --scratch $Scratch --out-dir "$ReviewDir\raw"
    node "$Scripts\capture_flows_and_extras.mjs" --app-exe $AppExe --media-worker $MediaWorker --static-dir $StaticDir --scratch $Scratch --out-dir "$ReviewDir\raw"
    node "$Scripts\capture_clean_extras.mjs"

    Write-Host "5/6 Verifying pixel contrast ..."
    python "$Scripts\verify_pixel_contrast.py" --telemetry "$ReviewDir\raw\telemetry.json" --out "$ReviewDir\raw\pixel_contrast.json"

    Write-Host "6/6 Generating annotated findings screenshots & mockups ..."
    if (Test-Path "$Scripts\annotations_spec.json") {
        python "$Scripts\annotate_findings.py" --captures "$Scratch\captures" --spec "$Scripts\annotations_spec.json" --out-dir "$ReviewDir\screenshots\annotated"
    }
    if (Test-Path "$Scripts\render_mockups.mjs") {
        node "$Scripts\render_mockups.mjs" --captures "$Scratch\captures" --out-dir "$ReviewDir\mockups"
        python "$Scripts\composite_mockups.py" --manifest "$env:TEMP\bindiggity-mockup-chrome\manifest.json" --clean-after
    }
    Write-Host "Done! Deliverables in $ReviewDir"
} finally {
    if ($simProc -and -not $simProc.HasExited) { taskkill /F /T /PID $simProc.Id 2>$null | Out-Null }
}
