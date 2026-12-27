# Fault injection, crash recovery, backup/restore, and v18->v20 upgrade harness
# for BinDiggity daily-use audits (Journeys 7 and 8).
# Runs strictly against isolated scratch directories under $env:TEMP.
# Zero modifications to app code or user data.

param(
    [Parameter(Mandatory=$true)][string]$AppExe,
    [Parameter(Mandatory=$true)][string]$PrevAppExe,
    [Parameter(Mandatory=$true)][string]$StaticDir,
    [Parameter(Mandatory=$true)][string]$SimReadyFile,
    [Parameter(Mandatory=$true)][string]$WorkDir,
    [Parameter(Mandatory=$true)][string]$OutJson,
    [string]$FfmpegExe = "",
    [int]$BasePort = 18180
)

$ErrorActionPreference = "Stop"
$sim = Get-Content $SimReadyFile -Raw | ConvertFrom-Json
$results = [ordered]@{
    started_at = (Get-Date).ToUniversalTime().ToString("o")
    tests = [ordered]@{}
    errors = @()
}

function Start-AuditApp([string]$exe, [string]$root, [int]$port) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.EnvironmentVariables["BINDIGGITY_BIND"] = "127.0.0.1:$port"
    $psi.EnvironmentVariables["BINDIGGITY_MODE"] = "loopback"
    $psi.EnvironmentVariables["BINDIGGITY_DATA_ROOT"] = $root
    $psi.EnvironmentVariables["BINDIGGITY_CA_CERT_FILE"] = $sim.ca_pem
    $psi.EnvironmentVariables["BINDIGGITY_STATIC_DIR"] = $StaticDir
    $psi.EnvironmentVariables["BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS"] = "true"
    $psi.EnvironmentVariables["RUST_LOG"] = "info"
    if ($FfmpegExe) { $psi.EnvironmentVariables["BINDIGGITY_FFMPEG"] = $FfmpegExe }
    $p = [System.Diagnostics.Process]::Start($psi)
    $url = "http://127.0.0.1:$port"
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt 60) {
        if ($p.HasExited) { throw "App exited prematurely with code $($p.ExitCode)" }
        try {
            $r = Invoke-WebRequest -Uri "$url/api/v1/health" -TimeoutSec 2 -UseBasicParsing
            if ($r.StatusCode -eq 200) {
                return @{ proc = $p; url = $url; health_ms = [math]::Round($sw.Elapsed.TotalMilliseconds, 1) }
            }
        } catch {}
        Start-Sleep -Milliseconds 150
    }
    throw "Timed out waiting for health on $url"
}

function New-AuditSession([string]$url, [string]$root) {
    $noncePath = Join-Path $root "runtime\bootstrap.nonce"
    for ($i = 0; $i -lt 40; $i++) {
        if (Test-Path $noncePath) { break }
        Start-Sleep -Milliseconds 100
    }
    $nonce = (Get-Content $noncePath -Raw).Trim()
    $sess = New-Object Microsoft.PowerShell.Commands.WebRequestSession
    $resp = Invoke-WebRequest -Uri "$url/api/v1/auth/bootstrap" -Method POST `
        -Headers @{ Origin = $url } -ContentType "application/json" `
        -Body (@{ nonce = $nonce } | ConvertTo-Json -Compress) `
        -WebSession $sess -UseBasicParsing
    $body = $resp.Content | ConvertFrom-Json
    return @{
        session = $sess
        headers = @{ Origin = $url; "X-CSRF-Token" = $body.csrf_token }
        url = $url
    }
}

function Invoke-Api($ctx, [string]$method, [string]$route, $body = $null) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $params = @{
        Uri = "$($ctx.url)$route"
        Method = $method
        Headers = $ctx.headers
        WebSession = $ctx.session
        UseBasicParsing = $true
        TimeoutSec = 60
    }
    if ($null -ne $body) {
        $params.ContentType = "application/json"
        $params.Body = ($body | ConvertTo-Json -Depth 10 -Compress)
    }
    try {
        $r = Invoke-WebRequest @params
        return @{ ok = $true; status = $r.StatusCode; ms = [math]::Round($sw.Elapsed.TotalMilliseconds, 1); data = ($r.Content | ConvertFrom-Json) }
    } catch {
        $code = 0
        if ($_.Exception.Response) { $code = [int]$_.Exception.Response.StatusCode }
        return @{ ok = $false; status = $code; ms = [math]::Round($sw.Elapsed.TotalMilliseconds, 1); error = $_.Exception.Message }
    }
}

function Set-SimFault($body) {
    Invoke-RestMethod -Uri "http://127.0.0.1:$($sim.control_port)/fault" -Method POST `
        -ContentType "application/json" -Body ($body | ConvertTo-Json -Compress) | Out-Null
}
function Reset-SimFault() {
    Invoke-RestMethod -Uri "http://127.0.0.1:$($sim.control_port)/reset" -Method POST | Out-Null
}

function Test-Integrity([string]$dbPath) {
    $py = "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('PRAGMA integrity_check').fetchone()[0])"
    return (python -c $py $dbPath).Trim()
}

New-Item -ItemType Directory -Force $WorkDir | Out-Null

# ── Test 7a: Drop provider connections mid-crawl & recover ────────────────────
try {
    $root = Join-Path $WorkDir "j7-fault"
    if (Test-Path $root) { Remove-Item $root -Recurse -Force }
    $app = Start-AuditApp $AppExe $root $BasePort
    $ctx = New-AuditSession $app.url $root

    # Add two providers
    $p1 = Invoke-Api $ctx POST "/api/v1/providers" @{ name="sim-primary"; host="127.0.0.1"; port=$sim.primary_port; tls_mode="implicit_tls"; role="primary"; max_connections=4; username=$sim.username; password=$sim.password }
    $p2 = Invoke-Api $ctx POST "/api/v1/providers" @{ name="sim-fill"; host="127.0.0.1"; port=$sim.fill_port; tls_mode="implicit_tls"; role="fill"; max_connections=2; username=$sim.username; password=$sim.password }
    $g = Invoke-Api $ctx POST "/api/v1/groups" @{ endpoint_id=$p1.data.provider.endpoint_id; group_name="alt.binaries.test.crawltarget"; followed=$true }

    # Slow OVER slightly, start crawl, drop all connections mid-crawl, then restore
    Set-SimFault @{ over_latency_ms = 200 }
    $job = Invoke-Api $ctx POST "/api/v1/jobs" @{
        kind = "header_crawl"
        payload = @{ group_name="alt.binaries.test.crawltarget"; group_id=$g.data.group.group_id; epoch_id=$g.data.epoch_id; range_start=1; range_end=20000; confirmed_headers=20000; chunk_size=1000 }
    }
    $jid = if ($job.data.job) { $job.data.job.job_id } else { $job.data.job_id }
    Start-Sleep -Seconds 2
    Set-SimFault @{ drop_all = $true; drop_now = $true }
    Start-Sleep -Seconds 4
    $duringDrop = Invoke-Api $ctx GET "/api/v1/jobs/$jid"
    Reset-SimFault
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $finalState = $null
    while ($sw.Elapsed.TotalSeconds -lt 60) {
        $st = Invoke-Api $ctx GET "/api/v1/jobs/$jid"
        $finalState = if ($st.data.job) { $st.data.job.state } else { $st.data.state }
        if ($finalState -in @("succeeded","completed","failed","cancelled","paused")) { break }
        Start-Sleep -Milliseconds 500
    }
    $results.tests.j7a_provider_drop_mid_crawl = [ordered]@{
        state_during_drop = if ($duringDrop.data.job) { $duringDrop.data.job.state } else { $duringDrop.data.state }
        error_during_drop = if ($duringDrop.data.job) { $duringDrop.data.job.last_error } else { $duringDrop.data.last_error }
        final_state = $finalState
        recovery_ms = [math]::Round($sw.Elapsed.TotalMilliseconds, 1)
    }

    # ── Test 7b: Hard kill (taskkill /F) mid-crawl & reopen ───────────────────
    $job2 = Invoke-Api $ctx POST "/api/v1/jobs" @{
        kind = "header_crawl"
        payload = @{ group_name="alt.binaries.test.crawltarget"; group_id=$g.data.group.group_id; epoch_id=$g.data.epoch_id; range_start=20001; range_end=80000; confirmed_headers=60000; chunk_size=1000 }
    }
    $jid2 = if ($job2.data.job) { $job2.data.job.job_id } else { $job2.data.job_id }
    Start-Sleep -Seconds 2
    taskkill /F /PID $app.proc.Id | Out-Null
    Start-Sleep -Seconds 1
    $dbPath = Join-Path $root "catalog\catalog.db"
    $integrity = Test-Integrity $dbPath
    $app2 = Start-AuditApp $AppExe $root ($BasePort + 1)
    $ctx2 = New-AuditSession $app2.url $root
    $afterKill = Invoke-Api $ctx2 GET "/api/v1/jobs/$jid2"
    $results.tests.j7b_hard_kill_mid_crawl = [ordered]@{
        integrity_after_kill = $integrity
        reopen_health_ms = $app2.health_ms
        job_state_after_reopen = if ($afterKill.data.job) { $afterKill.data.job.state } else { $afterKill.data.state }
        job_error_after_reopen = if ($afterKill.data.job) { $afterKill.data.job.last_error } else { $afterKill.data.last_error }
    }

    # ── Test 8a: Tier A & Tier B backup + restore ─────────────────────────────
    $ba = Invoke-Api $ctx2 POST "/api/v1/backups" @{ tier = "tier_a" }
    $bb = Invoke-Api $ctx2 POST "/api/v1/backups" @{ tier = "tier_b" }
    $ra = $null
    if ($ba.ok -and $ba.data.receipt.receipt_id) {
        $ra = Invoke-Api $ctx2 POST "/api/v1/backups/$($ba.data.receipt.receipt_id)/restore" @{}
    }
    $results.tests.j8a_backups_small = [ordered]@{
        tier_a_status = $ba.status; tier_a_ms = $ba.ms
        tier_b_status = $bb.status; tier_b_ms = $bb.ms
        tier_a_restore_status = if ($ra) { $ra.status } else { $null }
        tier_a_restore_ms = if ($ra) { $ra.ms } else { $null }
    }

    # Stop app2 and test CLI Tier B restore
    taskkill /F /PID $app2.proc.Id | Out-Null
    Start-Sleep -Seconds 1
    $snapRel = $bb.data.receipt.rel_path
    if ($snapRel) {
        $snapFull = Join-Path $root "backups\$snapRel"
        $env:BINDIGGITY_DATA_ROOT = $root
        $env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS = "true"
        $swR = [System.Diagnostics.Stopwatch]::StartNew()
        $restoreOut = & $AppExe --restore-tier-b $snapFull --blake3 $bb.data.receipt.blake3_hex 2>&1
        Remove-Item Env:BINDIGGITY_DATA_ROOT -ErrorAction SilentlyContinue
        Remove-Item Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS -ErrorAction SilentlyContinue
        $results.tests.j8a_backups_small.tier_b_cli_restore_ms = [math]::Round($swR.Elapsed.TotalMilliseconds, 1)
        $results.tests.j8a_backups_small.tier_b_cli_exit = $LASTEXITCODE
        $results.tests.j8a_backups_small.tier_b_cli_output = ($restoreOut | Out-String).Trim()
    }
} catch {
    $results.errors += "j7/j8a: $($_.Exception.Message)"
}

# ── Test 7c: subst drive unmount simulation ───────────────────────────────────
try {
    $substDir = Join-Path $WorkDir "subst-target"
    New-Item -ItemType Directory -Force $substDir | Out-Null
    subst W: $substDir
    $wRoot = "W:\data"
    $appW = Start-AuditApp $AppExe $wRoot ($BasePort + 2)
    Start-Sleep -Seconds 2
    subst W: /D
    $exited = $appW.proc.WaitForExit(15000)
    $results.tests.j7c_subst_unmount = [ordered]@{
        exited_within_15s = $exited
        exit_code = if ($exited) { $appW.proc.ExitCode } else { $null }
    }
    if (-not $exited) { taskkill /F /PID $appW.proc.Id | Out-Null }
} catch {
    $results.errors += "j7c: $($_.Exception.Message)"
    try { subst W: /D 2>$null } catch {}
}

# ── Test 8b: Upgrade from previous version (3e36ea4 schema v18 -> d87f8ed v20)
try {
    $upRoot = Join-Path $WorkDir "j8-upgrade-v18"
    if (Test-Path $upRoot) { Remove-Item $upRoot -Recurse -Force }
    $oldApp = Start-AuditApp $PrevAppExe $upRoot ($BasePort + 3)
    $oldCtx = New-AuditSession $oldApp.url $upRoot
    $op1 = Invoke-Api $oldCtx POST "/api/v1/providers" @{ name="sim-primary"; host="127.0.0.1"; port=$sim.primary_port; tls_mode="implicit_tls"; role="primary"; max_connections=4; username=$sim.username; password=$sim.password }
    $og = Invoke-Api $oldCtx POST "/api/v1/groups" @{ endpoint_id=$op1.data.provider.endpoint_id; group_name="alt.binaries.test.photos"; followed=$true }
    $obm = Invoke-Api $oldCtx POST "/api/v1/saved-searches" @{
        label = "Pre-upgrade saved search"
        query_ast = @{ semantic_version=1; content_type="photos"; projection="files"; scope=@{scope="followed_groups"}; set_gate=$null; member_selector=$null; hierarchy_keys=@(); sort_keys=@(@{field="post_date_utc";direction="desc";null_ordering="unknown_last"}); include_singletons_in_sets=$true; hide_known_incomplete=$false; evaluated_at_utc_secs=1760000000; timezone_offset_secs=0; page_size=50 }
    }
    taskkill /F /PID $oldApp.proc.Id | Out-Null
    Start-Sleep -Seconds 1

    $dbPath = Join-Path $upRoot "catalog\catalog.db"
    $verBefore = (python -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('SELECT MAX(version) FROM schema_migrations').fetchone()[0])" $dbPath).Trim()
    $swU = [System.Diagnostics.Stopwatch]::StartNew()
    $newApp = Start-AuditApp $AppExe $upRoot ($BasePort + 4)
    $newCtx = New-AuditSession $newApp.url $upRoot
    $verAfter = (python -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('SELECT MAX(version) FROM schema_migrations').fetchone()[0])" $dbPath).Trim()
    $integrityAfter = Test-Integrity $dbPath
    $groupsAfter = Invoke-Api $newCtx GET "/api/v1/groups"
    $savedAfter = Invoke-Api $newCtx GET "/api/v1/saved-searches"
    taskkill /F /PID $newApp.proc.Id | Out-Null

    $results.tests.j8b_upgrade_v18_to_v20 = [ordered]@{
        schema_before = $verBefore
        schema_after = $verAfter
        upgrade_health_ms = $newApp.health_ms
        integrity_after = $integrityAfter
        groups_preserved = @($groupsAfter.data.groups).Count
        saved_search_create_status = $obm.status
        saved_searches_preserved = @($savedAfter.data.saved_searches).Count
    }
} catch {
    $results.errors += "j8b: $($_.Exception.Message)"
}

$results.finished_at = (Get-Date).ToUniversalTime().ToString("o")
$results | ConvertTo-Json -Depth 10 | Set-Content -Path $OutJson -Encoding UTF8
Write-Output ("FAULT/UPGRADE DONE errors=" + $results.errors.Count + " out=" + $OutJson)
