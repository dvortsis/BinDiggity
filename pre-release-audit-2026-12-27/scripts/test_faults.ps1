# Part 3 — Fault-Injection Battery (isolated scratch roots only; never touches real data)
param(
    [Parameter(Mandatory=$true)][string]$AppExe,
    [Parameter(Mandatory=$true)][string]$StaticDir,
    [Parameter(Mandatory=$true)][string]$SimReadyFile,
    [Parameter(Mandatory=$true)][string]$SmallRoot,
    [Parameter(Mandatory=$true)][string]$WorkDir,
    [Parameter(Mandatory=$true)][string]$OutJson
)

$ErrorActionPreference = "Stop"
$sim = Get-Content $SimReadyFile | ConvertFrom-Json
$results = [ordered]@{ ts = (Get-Date -Format "o"); tests = [ordered]@{} }

function Check-Integrity($dbPath) {
    $out = python -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('PRAGMA integrity_check').fetchone()[0]); c.close()" "$dbPath"
    return $out.Trim()
}

function Start-App($root, $port) {
    $env:BINDIGGITY_BIND = "127.0.0.1:$port"
    $env:BINDIGGITY_MODE = "loopback"
    $env:BINDIGGITY_DATA_ROOT = $root
    $env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS = "true"
    $env:BINDIGGITY_STATIC_DIR = $StaticDir
    $env:BINDIGGITY_CA_CERT_FILE = $sim.ca_pem
    $p = Start-Process -FilePath $AppExe -PassThru -NoNewWindow
    for ($i = 0; $i -lt 60; $i++) {
        try {
            if ((Invoke-WebRequest "http://127.0.0.1:$port/api/v1/health" -UseBasicParsing -TimeoutSec 1).StatusCode -eq 200) {
                return $p
            }
        } catch {}
        Start-Sleep -Milliseconds 150
    }
    throw "App did not start on port $port"
}

function Auth-Session($port, $root) {
    $nonce = (Get-Content (Join-Path $root "runtime\bootstrap.nonce") -Raw).Trim()
    $base = "http://127.0.0.1:$port"
    $resp = Invoke-WebRequest "$base/api/v1/auth/bootstrap" -Method POST -Headers @{ Origin = $base; "Content-Type" = "application/json" } -Body (@{ nonce = $nonce } | ConvertTo-Json) -UseBasicParsing
    $cookie = ($resp.Headers["Set-Cookie"] -split ";")[0]
    $csrf = ($resp.Content | ConvertFrom-Json).csrf_token
    return @{ base = $base; headers = @{ Origin = $base; Cookie = $cookie; "X-CSRF-Token" = $csrf; "Content-Type" = "application/json" } }
}

function Stop-App($p) {
    if ($p -and -not $p.HasExited) { taskkill /F /T /PID $p.Id 2>$null | Out-Null }
    Start-Sleep -Milliseconds 400
}

function Reset-SimFault() {
    try { Invoke-WebRequest "http://127.0.0.1:$($sim.control_port)/reset" -Method POST -UseBasicParsing -TimeoutSec 5 | Out-Null } catch {}
}

function Copy-Root($src, $dst) {
    if (Test-Path $dst) { Remove-Item $dst -Recurse -Force }
    $p = Start-App $dst 18499
    Stop-App $p
    foreach ($sub in @("catalog", "downloads", "cache", "backups", "config")) {
        $s = Join-Path $src $sub
        $d = Join-Path $dst $sub
        if (Test-Path $s) {
            if (Test-Path $d) { Remove-Item $d -Recurse -Force }
            Copy-Item -Recurse $s $d
        }
    }
    Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT, Env:BINDIGGITY_MODE, Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS, Env:BINDIGGITY_STATIC_DIR -ErrorAction SilentlyContinue
}

New-Item -ItemType Directory -Force $WorkDir | Out-Null

# 1. Wrong password (NNTP 481)
try {
    $r = Join-Path $WorkDir "fault-wrongpw"
    Copy-Root $SmallRoot $r
    $p = Start-App $r 18401
    $s = Auth-Session 18401 $r
    $pr = Invoke-RestMethod "$($s.base)/api/v1/providers" -Headers $s.headers
    $epId = ($pr.providers | Where-Object { $_.name -eq "sim-primary" }).endpoint_id
    # Point sim-primary at live simulator port
    Invoke-RestMethod "$($s.base)/api/v1/providers/$epId" -Method PUT -Headers $s.headers -Body (@{
        name = "sim-primary"; host = "127.0.0.1"; port = [int]$sim.primary_port; tls_mode = "implicit_tls";
        role = "primary"; max_connections = 4; username = "audituser"; password = "auditpass"
    } | ConvertTo-Json) | Out-Null
    $testRes = Invoke-RestMethod "$($s.base)/api/v1/providers/test" -Method POST -Headers $s.headers -Body (@{
        endpoint_id = $null; host = "127.0.0.1"; port = [int]$sim.primary_port; tls_mode = "implicit_tls";
        username = "audituser"; password = "WRONG_PASSWORD_XYZ"; clear_credentials = $false
    } | ConvertTo-Json)
    Stop-App $p
    $results.tests.wrong_password = @{ ok = $true; response = $testRes; integrity = (Check-Integrity "$r\catalog\catalog.db") }
} catch {
    $results.tests.wrong_password = @{ ok = $false; error = $_.Exception.Message }
} finally {
    Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT, Env:BINDIGGITY_MODE, Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS, Env:BINDIGGITY_STATIC_DIR -ErrorAction SilentlyContinue
}

# 2. Dropped provider mid-crawl + hard kill mid-crawl
try {
    Reset-SimFault
    $r = Join-Path $WorkDir "fault-crawl-drop-kill"
    Copy-Root $SmallRoot $r
    $p = Start-App $r 18402
    $s = Auth-Session 18402 $r
    $pr = Invoke-RestMethod "$($s.base)/api/v1/providers" -Headers $s.headers
    $epId = ($pr.providers | Where-Object { $_.name -eq "sim-primary" }).endpoint_id
    Invoke-RestMethod "$($s.base)/api/v1/providers/$epId" -Method PUT -Headers $s.headers -Body (@{
        name = "sim-primary"; host = "127.0.0.1"; port = [int]$sim.primary_port; tls_mode = "implicit_tls";
        role = "primary"; max_connections = 4; username = "audituser"; password = "auditpass"
    } | ConvertTo-Json) | Out-Null
    $grp = Invoke-RestMethod "$($s.base)/api/v1/groups" -Method POST -Headers $s.headers -Body (@{ endpoint_id = "$epId"; group_name = "alt.binaries.test.crawltarget"; followed = $true } | ConvertTo-Json)
    $job = Invoke-RestMethod "$($s.base)/api/v1/jobs" -Method POST -Headers $s.headers -Body (@{
        kind = "header_crawl"
        payload = @{ group_id = "$($grp.group.group_id)"; group_name = "alt.binaries.test.crawltarget"; epoch_id = "$($grp.epoch_id)"; range_start = 1; range_end = 100000 }
    } | ConvertTo-Json)
    Start-Sleep -Milliseconds 1200
    # Drop all connections on sim
    Invoke-WebRequest "http://127.0.0.1:$($sim.control_port)/fault" -Method POST -Headers @{ "Content-Type" = "application/json" } -Body '{"drop_all":true}' -UseBasicParsing | Out-Null
    Start-Sleep -Milliseconds 1500
    # Hard kill app mid-crawl
    Stop-App $p
    Reset-SimFault
    # Restart & check integrity + job recovery
    $p2 = Start-App $r 18402
    $s2 = Auth-Session 18402 $r
    Start-Sleep -Seconds 2
    $jobsAfter = Invoke-RestMethod "$($s2.base)/api/v1/jobs" -Headers $s2.headers
    $stuck = @($jobsAfter.jobs | Where-Object { $_.state -eq "running" }).Count
    Stop-App $p2
    $results.tests.crawl_drop_and_kill = @{
        ok = $true
        integrity = (Check-Integrity "$r\catalog\catalog.db")
        job_count_after = @($jobsAfter.jobs).Count
        stuck_running_after_restart = $stuck
        job_states = @($jobsAfter.jobs | ForEach-Object { @{ id = $_.job_id; kind = $_.kind; state = $_.state; last_error = $_.last_error } })
    }
} catch {
    $results.tests.crawl_drop_and_kill = @{ ok = $false; error = $_.Exception.Message }
} finally {
    Reset-SimFault
    Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT, Env:BINDIGGITY_MODE, Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS, Env:BINDIGGITY_STATIC_DIR -ErrorAction SilentlyContinue
}

# 3. Forced quit mid-download
try {
    Reset-SimFault
    $r = Join-Path $WorkDir "fault-dl-kill"
    Copy-Root $SmallRoot $r
    $p = Start-App $r 18403
    $s = Auth-Session 18403 $r
    $pr = Invoke-RestMethod "$($s.base)/api/v1/providers" -Headers $s.headers
    $epId = ($pr.providers | Where-Object { $_.name -eq "sim-primary" }).endpoint_id
    Invoke-RestMethod "$($s.base)/api/v1/providers/$epId" -Method PUT -Headers $s.headers -Body (@{
        name = "sim-primary"; host = "127.0.0.1"; port = [int]$sim.primary_port; tls_mode = "implicit_tls";
        role = "primary"; max_connections = 4; username = "audituser"; password = "auditpass"
    } | ConvertTo-Json) | Out-Null
    # Find an archive file_id from sqlite (real fixture article_bundle_01.bin)
    $archId = (python -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); r=c.execute('SELECT file_id FROM files WHERE display_filename LIKE ? LIMIT 1', ('archive_bundle_%',)).fetchone(); print(r[0] if r else ''); c.close()" "$r\catalog\catalog.db").Trim()
    # Add latency so download is still running when killed
    Invoke-WebRequest "http://127.0.0.1:$($sim.control_port)/fault" -Method POST -Headers @{ "Content-Type" = "application/json" } -Body '{"latency_ms":250}' -UseBasicParsing | Out-Null
    $dl = Invoke-RestMethod "$($s.base)/api/v1/downloads" -Method POST -Headers $s.headers -Body (@{ file_id = "$archId" } | ConvertTo-Json)
    Start-Sleep -Milliseconds 1200
    Stop-App $p
    Reset-SimFault
    $p2 = Start-App $r 18403
    $s2 = Auth-Session 18403 $r
    Start-Sleep -Seconds 3
    $dlAfter = Invoke-RestMethod "$($s2.base)/api/v1/downloads" -Headers $s2.headers
    Stop-App $p2
    $results.tests.download_kill_recover = @{
        ok = $true
        integrity = (Check-Integrity "$r\catalog\catalog.db")
        local_copies = @($dlAfter.local_copies).Count
        jobs = @($dlAfter.jobs | ForEach-Object { @{ id = $_.job_id; state = $_.state; last_error = $_.last_error } })
    }
} catch {
    $results.tests.download_kill_recover = @{ ok = $false; error = $_.Exception.Message }
} finally {
    Reset-SimFault
    Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT, Env:BINDIGGITY_MODE, Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS, Env:BINDIGGITY_STATIC_DIR -ErrorAction SilentlyContinue
}

# 4. Forced quit mid-backup
try {
    $r = Join-Path $WorkDir "fault-backup-kill"
    Copy-Root $SmallRoot $r
    $p = Start-App $r 18404
    $s = Auth-Session 18404 $r
    $job = Start-Job -ScriptBlock {
        param($base, $hdrs)
        try { Invoke-WebRequest "$base/api/v1/backups" -Method POST -Headers $hdrs -Body '{"tier":"tier_b"}' -UseBasicParsing -TimeoutSec 30 } catch {}
    } -ArgumentList $s.base, $s.headers
    Start-Sleep -Milliseconds 80
    Stop-App $p
    Remove-Job $job -Force -ErrorAction SilentlyContinue
    $p2 = Start-App $r 18404
    $s2 = Auth-Session 18404 $r
    Start-Sleep -Seconds 1
    $bkList = Invoke-RestMethod "$($s2.base)/api/v1/backups" -Headers $s2.headers
    Stop-App $p2
    $leftoverTmp = @(Get-ChildItem "$r\backups" -Filter "*.tmp" -ErrorAction SilentlyContinue).Count
    $results.tests.backup_kill_recover = @{
        ok = $true
        integrity = (Check-Integrity "$r\catalog\catalog.db")
        leftover_tmp_after_restart = $leftoverTmp
        receipts = @($bkList.receipts).Count
    }
} catch {
    $results.tests.backup_kill_recover = @{ ok = $false; error = $_.Exception.Message }
} finally {
    Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT, Env:BINDIGGITY_MODE, Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS, Env:BINDIGGITY_STATIC_DIR -ErrorAction SilentlyContinue
}

# 5. Unplugged data drive via subst W: (only if W: is currently unused!)
$wUsed = Test-Path "W:\"
if (-not $wUsed) {
    try {
        $r = Join-Path $WorkDir "fault-unplug"
        Copy-Root $SmallRoot $r
        cmd /c "subst W: `"$r`"" | Out-Null
        $p = Start-App "W:\" 18405
        Start-Sleep -Milliseconds 600
        cmd /c "subst W: /D" | Out-Null
        $exited = $p.WaitForExit(15000)
        $code = if ($exited) { $p.ExitCode } else { -999 }
        Stop-App $p
        $results.tests.unplugged_drive_subst = @{
            ok = $true
            exited_within_15s = $exited
            exit_code = $code
            integrity_after = (Check-Integrity "$r\catalog\catalog.db")
        }
    } catch {
        $results.tests.unplugged_drive_subst = @{ ok = $false; error = $_.Exception.Message }
    } finally {
        cmd /c "subst W: /D" 2>$null | Out-Null
        Remove-Item Env:BINDIGGITY_BIND, Env:BINDIGGITY_DATA_ROOT, Env:BINDIGGITY_MODE, Env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS, Env:BINDIGGITY_STATIC_DIR -ErrorAction SilentlyContinue
    }
} else {
    $results.tests.unplugged_drive_subst = @{ ok = $false; skipped = "W: drive letter already in use" }
}

$results | ConvertTo-Json -Depth 6 | Set-Content -Path $OutJson -Encoding utf8
Write-Host "Saved $OutJson"
