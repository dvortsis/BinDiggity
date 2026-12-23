$ErrorActionPreference = 'Continue'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Console, System.Collections, System.Runtime.InteropServices, System.Private.Windows.GdiPlus, System.ComponentModel.Primitives, System.Private.Windows.Core -TypeDefinition @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class U {
  delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32")] static extern bool EnumWindows(E e, IntPtr l);
  [DllImport("user32")] static extern bool EnumChildWindows(IntPtr p, E e, IntPtr l);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder b, int n);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder b, int n);
  [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32")] static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("kernel32")] static extern IntPtr OpenProcess(uint a, bool i, uint p);
  [DllImport("kernel32")] static extern IntPtr VirtualAllocEx(IntPtr p, IntPtr a, IntPtr n, uint t, uint f);
  [DllImport("kernel32")] static extern bool WriteProcessMemory(IntPtr p, IntPtr a, byte[] b, IntPtr n, IntPtr w);
  public struct R { public int l, t, r, b; }
  static string Cls(IntPtr h) { var b = new StringBuilder(200); GetClassNameW(h, b, 200); return b.ToString(); }
  static string Txt(IntPtr h) { var b = new StringBuilder(4000); GetWindowTextW(h, b, 4000); return b.ToString(); }
  public static IntPtr Dialog(uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h) && Cls(h) == "#32770") { found = h; return false; } return true; }, IntPtr.Zero);
    return found;
  }
  public static void Print(IntPtr d) {
    Console.WriteLine("DIALOG [" + Txt(d) + "]");
    EnumChildWindows(d, (h, l) => { var t = Txt(h); if (t != "" && IsWindowVisible(h)) Console.WriteLine("  " + Cls(h) + ": " + t.Replace("\n", "\n    ")); return true; }, IntPtr.Zero);
    Console.Out.Flush();
  }
  public static void Command(IntPtr d, int id) { PostMessageW(d, 0x111, (IntPtr)id, IntPtr.Zero); }
  public static void Select(IntPtr d, uint pid, string path) {
    var b = Encoding.Unicode.GetBytes(path + "\0"); var p = OpenProcess(0x38, false, pid);
    var a = VirtualAllocEx(p, IntPtr.Zero, (IntPtr)4096, 0x3000, 4); WriteProcessMemory(p, a, b, (IntPtr)b.Length, IntPtr.Zero);
    SendMessageW(d, 0x400 + 103, (IntPtr)1, a);
  }
  public static int[] Rect(IntPtr d) { SetForegroundWindow(d); R r; GetWindowRect(d, out r); return new int[]{r.l, r.t, r.r - r.l, r.b - r.t}; }
}
'@
$vc = 'C:\Program Files\VeraCrypt'
$password = 'correct-horse-battery-staple-42'
$bin = "$PWD\target\debug"
$env:BINDIGGITY_STATIC_DIR = "$PWD\frontend\dist"
function Attach($file, $letter) { Start-Process "$vc\VeraCrypt.exe" -Wait -ArgumentList "/volume $file /letter $letter /password $password /pim 1 /quit /silent"; Write-Host "mounted $letter`: $(Test-Path "$letter`:\") $((mountvol "$letter`:\" /L) -join '')" }
function Detach($letter) { Start-Process "$vc\VeraCrypt.exe" -Wait -ArgumentList "/dismount $letter /force /quit /silent"; Write-Host "after a forced dismount, still there: $(Test-Path "$letter`:\")" }
function Wait-Dialog($p, $seconds = 40) {
  for ($i = 0; $i -lt $seconds * 4; $i++) { $d = [U]::Dialog($p.Id); if ($d -ne [IntPtr]::Zero) { Start-Sleep -Milliseconds 700; return $d }; if ($p.HasExited) { Write-Host "ended with $($p.ExitCode)"; return [IntPtr]::Zero }; Start-Sleep -Milliseconds 250 }
  Write-Host 'NO DIALOG'; return [IntPtr]::Zero
}
function Show($d, $name) {
  if ($d -eq [IntPtr]::Zero) { return }
  [U]::Print($d)
  try {
    $r = [U]::Rect($d); Start-Sleep -Milliseconds 300
    $b = [Drawing.Bitmap]::new($r[2], $r[3]); $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($r[0], $r[1], 0, 0, $b.Size)
    $m = [IO.MemoryStream]::new(); $b.Save($m, [Drawing.Imaging.ImageFormat]::Png)
    Write-Host "PNG $name $([Convert]::ToBase64String($m.ToArray()))"
  } catch { Write-Host "no picture: $_" }
}
function Window($p) { $p.Refresh(); "running $(-not $p.HasExited), window '$($p.MainWindowTitle)'" }
function Stop-App { & "$bin\BinDiggity.exe" --quit | Out-Null; Start-Sleep 6 }
function Log($letter) { Get-Content "$letter`:\UsenetData\logs\bindiggity.log" -Tail 8 -ErrorAction SilentlyContinue }

$locator = "$env:LOCALAPPDATA\BinDiggity\root.json"
$letter = 'S'
foreach ($fs in 'exFAT', 'NTFS', 'FAT') {
  Write-Host "=================== $fs"
  $file = "C:\probe-$fs.hc"
  Start-Process "$vc\VeraCrypt Format.exe" -Wait -ArgumentList "/create $file /size 3G /password $password /pim 1 /encryption AES /hash sha-512 /filesystem $fs /silent /force /quick"
  Attach $file $letter
  $root = "$letter`:\UsenetData"

  Write-Host '--- the folder from the environment'
  $env:BINDIGGITY_DATA_ROOT = $root; $env:BINDIGGITY_BIND = '127.0.0.1:8799'
  if ($fs -ne 'NTFS') {
    & "$bin\bindiggity-app.exe" 2>&1 | Out-String
    Write-Host "left behind: $(Test-Path $root)"
  }
  if ($fs -ne 'FAT') {
    $env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS = 'true'
    & "$bin\BinDiggity.exe" --window-check 2>&1 | Out-String
    Remove-Item -Recurse -Force $root
    $p = Start-Process "$bin\bindiggity-app.exe" -PassThru -RedirectStandardOutput o.txt -RedirectStandardError e.txt; $null = $p.Handle
    Start-Sleep 6
    Detach $letter
    if ($p.WaitForExit(20000)) { Write-Host "ended with $($p.ExitCode)" } else { Write-Host 'STILL RUNNING'; $p.Kill() }
    Get-Content o.txt, e.txt | Select-Object -Last 4
    Attach $file $letter
    Remove-Item env:BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS
    Remove-Item -Recurse -Force $root
  }
  Remove-Item env:BINDIGGITY_DATA_ROOT

  Write-Host '--- the first start: choose the drive'
  Remove-Item $locator -ErrorAction SilentlyContinue
  $p = Start-Process "$bin\BinDiggity.exe" -PassThru; $null = $p.Handle
  $d = Wait-Dialog $p; Show $d "pick-$fs"
  [U]::Select($d, $p.Id, "$letter`:\"); Start-Sleep 2; [U]::Command($d, 1); Start-Sleep 2
  if ($fs -ne 'NTFS') {
    $d = Wait-Dialog $p; Show $d "warning-$fs"
    Write-Host "left behind: $(Test-Path $root)"
    if ($fs -eq 'FAT') { [U]::Command($d, 7); Start-Sleep 3; Window $p; if (-not $p.HasExited) { $p.Kill() }; Detach $letter; break }
    [U]::Command($d, 6)
  }
  Start-Sleep 12; Window $p; Get-Content $locator
  Stop-App; Window $p; Log $letter

  Write-Host '--- not mounted at the start, then mounted'
  Detach $letter
  $p = Start-Process "$bin\BinDiggity.exe" -PassThru; $null = $p.Handle
  $d = Wait-Dialog $p; Show $d "missing-$fs"
  Attach $file $letter
  [U]::Command($d, 10); Start-Sleep 12; Window $p

  Write-Host '--- dismounted while running'
  $from = Get-Date
  Detach $letter
  $d = Wait-Dialog $p; Write-Host "after $([int]((Get-Date) - $from).TotalSeconds) s"; Show $d "gone-$fs"
  [U]::Command($d, 2); $p.WaitForExit(15000) | Out-Null; if ($p.HasExited) { Write-Host "ended with $($p.ExitCode)" } else { Write-Host 'STILL RUNNING'; $p.Kill() }
  Attach $file $letter
  chkdsk "$letter`:" | Select-Object -Last 14
  $p = Start-Process "$bin\BinDiggity.exe" -PassThru; $null = $p.Handle; Start-Sleep 12; Window $p; Stop-App; Window $p

  Write-Host '--- dismounted while a database like the catalog is written'
  @'
import sqlite3, sys, os, time
d = sys.argv[1]; os.makedirs(d, exist_ok=True)
c = sqlite3.connect(d + "/t.db", isolation_level=None)
c.execute("PRAGMA journal_mode=WAL"); c.execute("PRAGMA synchronous=FULL")
c.execute("CREATE TABLE IF NOT EXISTS t(id INTEGER PRIMARY KEY, a BLOB, b TEXT)"); c.execute("CREATE INDEX IF NOT EXISTS i ON t(b)")
n = c.execute("SELECT coalesce(max(id),0) FROM t").fetchone()[0]
f = open(d + "/big%d.bin" % n, "wb"); done = open(sys.argv[2], "w")
while True:
    c.execute("BEGIN")
    for _ in range(500):
        n += 1; c.execute("INSERT INTO t VALUES(?,?,?)", (n, os.urandom(300), os.urandom(12).hex()))
    f.write(os.urandom(1 << 20)); f.flush()
    c.execute("COMMIT"); done.seek(0); done.write("%d" % n); done.flush()
'@ | Set-Content writer.py
  foreach ($round in 1..5) {
    $w = Start-Process python -PassThru -ArgumentList "writer.py $letter`:/w C:\done.txt" -RedirectStandardError w.txt; $null = $w.Handle
    Start-Sleep 5; Detach $letter; Start-Sleep 1; if (-not $w.HasExited) { $w.Kill(); $w.WaitForExit() }
    Attach $file $letter
    $check = chkdsk "$letter`:"; Write-Host "chkdsk $LASTEXITCODE $($check | Select-String 'problem|error|corrupt' | Select-Object -First 3)"
    python -c "import sqlite3; c=sqlite3.connect('$letter`:/w/t.db'); print(c.execute('pragma integrity_check').fetchall(), 'rows', c.execute('select max(id) from t').fetchone()[0], 'committed', open('C:/done.txt').read())"
  }
  Detach $letter
  $letter = [string][char]([int][char]$letter + 1)
}
