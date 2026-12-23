$ErrorActionPreference = 'Continue'
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices; using Microsoft.Win32.SafeHandles;
public static class W {
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern SafeFileHandle CreateFileW(string p, uint a, uint s, IntPtr x, uint d, uint f, IntPtr t);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern uint GetFinalPathNameByHandleW(SafeFileHandle h, StringBuilder b, uint n, uint f);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool GetVolumePathNameW(string p, StringBuilder b, uint n);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool GetVolumeNameForVolumeMountPointW(string p, StringBuilder b, uint n);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool GetVolumeInformationByHandleW(SafeFileHandle h, StringBuilder n, uint nl, out uint serial, out uint comp, out uint flags, StringBuilder fs, uint fl);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool CreateHardLinkW(string n, string e, IntPtr s);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern uint GetDriveTypeW(string p);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern uint QueryDosDeviceW(string p, StringBuilder b, uint n);
  [DllImport("kernel32", SetLastError=true)] static extern bool GetFileInformationByHandleEx(SafeFileHandle h, int c, byte[] b, uint n);
  [DllImport("kernel32", SetLastError=true)] static extern bool GetFileInformationByHandle(SafeFileHandle h, byte[] b);
  public static void Ids(string p) {
    var h = CreateFileW(p, 0x80, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
    var b = new byte[24]; bool ok = GetFileInformationByHandleEx(h, 18, b, 24); int e = Marshal.GetLastWin32Error();
    var c = new byte[52]; bool ok2 = GetFileInformationByHandle(h, c); int e2 = Marshal.GetLastWin32Error();
    Console.WriteLine("  " + p + " FileIdInfo " + (ok ? BitConverter.ToString(b) : "ERROR " + e) + " index " + (ok2 ? BitConverter.ToString(c, 28, 4) + " " + BitConverter.ToString(c, 44, 8) : "ERROR " + e2)); h.Dispose();
  }
  static string R(bool ok, StringBuilder b) { int e = Marshal.GetLastWin32Error(); return ok ? b.ToString() : "ERROR " + e; }
  public static void Probe(string p) {
    var h = CreateFileW(p, 0x80, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
    foreach (uint f in new uint[]{0,1,2,4}) { var b = new StringBuilder(1000); Console.WriteLine("  final path flag " + f + ": " + R(GetFinalPathNameByHandleW(h, b, 1000, f) != 0, b)); }
    var v = new StringBuilder(1000); Console.WriteLine("  volume path: " + R(GetVolumePathNameW(p, v, 1000), v));
    var g = new StringBuilder(1000); Console.WriteLine("  volume guid: " + R(GetVolumeNameForVolumeMountPointW(v.ToString(), g, 1000), g));
    uint s, c, fl; var n = new StringBuilder(300); var fs = new StringBuilder(300);
    bool ok = GetVolumeInformationByHandleW(h, n, 300, out s, out c, out fl, fs, 300); Console.WriteLine("  file system: " + R(ok, fs) + " serial " + s.ToString("x") + " flags " + fl.ToString("x"));
    Console.WriteLine("  drive type: " + GetDriveTypeW(p.Substring(0,3)));
    var q = new StringBuilder(1000); Console.WriteLine("  device: " + R(QueryDosDeviceW(p.Substring(0,2), q, 1000) != 0, q));
    h.Dispose();
    System.IO.File.WriteAllText(p + "\\a", "x"); Console.WriteLine("  hard link: " + (CreateHardLinkW(p + "\\b", p + "\\a", IntPtr.Zero) ? "ok" : "ERROR " + Marshal.GetLastWin32Error()));
  }
}
'@
$vc = 'C:\Program Files\VeraCrypt'
$password = 'correct-horse-battery-staple-42'
function Mount-Volume2($file, $letter) {
  Start-Process "$vc\VeraCrypt.exe" -Wait -ArgumentList "/volume $file /letter $letter /password $password /pim 1 /quit /silent"
  Write-Host "mounted $letter`: $(Test-Path "$letter`:\")"
}
Expand-Archive (Get-Item packages\*portable.zip) app
$app = (Get-ChildItem app -Directory).FullName
(Get-Item "$vc\VeraCrypt.exe").VersionInfo.ProductVersion
$letter = 'S'
foreach ($fs in 'NTFS', 'exFAT', 'FAT') {
  Write-Host "=== $fs"
  $file = "C:\probe-$fs.hc"
  Start-Process "$vc\VeraCrypt Format.exe" -Wait -ArgumentList "/create $file /size 400M /password $password /pim 1 /encryption AES /hash sha-512 /filesystem $fs /silent /force"
  Write-Host "volume file: $((Get-Item $file).Length)"
  Mount-Volume2 $file $letter
  $d = "$letter`:\"
  mountvol $d /L
  New-Item -ItemType Directory "$d`probe" | Out-Null
  [W]::Probe("$d`probe")
  New-Item -ItemType Directory "$d`probe\sub" | Out-Null
  [W]::Ids("$d`probe\a"); [W]::Ids("$d`probe\sub")
  Add-Content "$d`probe\a" ('x' * 5000000); [W]::Ids("$d`probe\a")
  Move-Item "$d`probe\a" "$d`probe\a2"; [W]::Ids("$d`probe\a2")
  Move-Item "$d`probe\a2" "$d`probe\sub\a3"; [W]::Ids("$d`probe\sub\a3")
  Write-Host "  root acl: $((Get-Acl $d).Sddl)"
  Write-Host "  folder acl: $((Get-Acl "$d`probe").Sddl)"
  $env:BINDIGGITY_DATA_ROOT = "$d`UsenetData"
  $env:BINDIGGITY_BIND = '127.0.0.1:8799'
  $p = Start-Process "$app\bindiggity-app.exe" -PassThru -RedirectStandardOutput o.txt -RedirectStandardError e.txt
  Start-Sleep 8
  Write-Host "running after 8 s: $(-not $p.HasExited)"
  try { Write-Host "health: $((Invoke-WebRequest http://127.0.0.1:8799/api/v1/health -TimeoutSec 5).StatusCode)" } catch { Write-Host "health: $_" }
  if (-not $p.HasExited) { $p.Kill(); $p.WaitForExit() }
  Get-Content o.txt, e.txt
  if (Test-Path "$d`UsenetData") { Write-Host "  root acl now: $((Get-Acl "$d`UsenetData").Sddl)"; Get-ChildItem -Force "$d`UsenetData" | Out-String }
  if ($fs -eq 'NTFS') {
    Write-Host '--- window check'
    & "$app\BinDiggity.exe" --window-check 2>&1 | Out-String
    Write-Host '--- unmounted while running'
    $p = Start-Process "$app\bindiggity-app.exe" -PassThru -RedirectStandardOutput o.txt -RedirectStandardError e.txt
    Start-Sleep 6
    Start-Process "$vc\VeraCrypt.exe" -Wait -ArgumentList "/dismount $letter /quit /silent"
    Write-Host "normal dismount, still there: $(Test-Path $d)"
    Start-Process "$vc\VeraCrypt.exe" -Wait -ArgumentList "/dismount $letter /force /quit /silent"
    Write-Host "forced dismount, still there: $(Test-Path $d)"
    Start-Sleep 5
    try { Write-Host "health: $((Invoke-WebRequest http://127.0.0.1:8799/api/v1/health -TimeoutSec 5 -SkipHttpErrorCheck).Content)" } catch { Write-Host "health: $_" }
    Write-Host "running: $(-not $p.HasExited)"
    Get-Content o.txt, e.txt | Select-Object -Last 15
    Mount-Volume2 $file $letter
    Start-Sleep 3
    try { Write-Host "health after mounting again: $((Invoke-WebRequest http://127.0.0.1:8799/api/v1/health -TimeoutSec 5 -SkipHttpErrorCheck).Content)" } catch { Write-Host "health: $_" }
    if (-not $p.HasExited) { $p.Kill(); $p.WaitForExit() }
    Write-Host '--- start again after that'
    $p = Start-Process "$app\bindiggity-app.exe" -PassThru -RedirectStandardOutput o.txt -RedirectStandardError e.txt
    Start-Sleep 6; Write-Host "running: $(-not $p.HasExited)"; if (-not $p.HasExited) { $p.Kill(); $p.WaitForExit() }
    Get-Content o.txt, e.txt | Select-Object -Last 6
    Write-Host '--- not mounted at the start'
  }
  Start-Process "$vc\VeraCrypt.exe" -Wait -ArgumentList "/dismount $letter /force /quit /silent"
  $p = Start-Process "$app\bindiggity-app.exe" -PassThru -Wait -RedirectStandardOutput o.txt -RedirectStandardError e.txt
  Get-Content o.txt, e.txt | Select-Object -Last 4
  $letter = [string][char]([int][char]$letter + 1)
}
