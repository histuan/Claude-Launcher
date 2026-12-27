# Runs only on a disposable CI machine: it installs Claude Desktop and moves its data folder around.
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'CI only' }
$ErrorActionPreference = 'Stop'
$out = Join-Path $PWD 'probe-out'
New-Item -ItemType Directory -Force $out | Out-Null
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class W {
  delegate bool P(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(P p, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, P p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  static string T(IntPtr h) { var s = new StringBuilder(2000); GetWindowTextW(h, s, 2000); return s.ToString(); }
  static string C(IntPtr h) { var s = new StringBuilder(200); GetClassNameW(h, s, 200); return s.ToString(); }
  public static List<string> List(uint[] pids) {
    var r = new List<string>(); var set = new HashSet<uint>(pids);
    EnumWindows((h, l) => {
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (!set.Contains(pid) || !IsWindowVisible(h)) return true;
      r.Add("pid " + pid + " [" + C(h) + "] \"" + T(h) + "\"" + (h == GetForegroundWindow() ? " (foreground)" : ""));
      if (C(h) == "#32770") EnumChildWindows(h, (c, m) => { var t = T(c); if (t != "") r.Add("    " + C(c) + ": " + t.Replace("\r", " ").Replace("\n", " ")); return true; }, IntPtr.Zero);
      return true; }, IntPtr.Zero);
    return r;
  }
}
'@
function Claude-Pids { @(Get-CimInstance Win32_Process -Filter "Name='Claude.exe'" | Where-Object { $_.ExecutablePath -match '\\WindowsApps\\Claude_' } | ForEach-Object { [uint32]$_.ProcessId }) }
function Show([string]$name) {
  Write-Host "--- $name"
  $pids = Claude-Pids
  Write-Host "claude processes: $($pids.Count)"
  [W]::List($pids) | ForEach-Object { Write-Host "  $_" }
  Get-ChildItem "$env:LOCALAPPDATA\Claude-Data" -ErrorAction SilentlyContinue | ForEach-Object { Write-Host "  Claude-Data\$($_.Name)" }
  $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  try { $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size); $bmp.Save("$out\$name.png") } catch { Write-Host "  no screenshot: $_" }
}
function Stop-Claude {
  for ($i = 0; $i -lt 20; $i++) {
    $p = Claude-Pids
    if ($p.Count -eq 0) { Start-Sleep 2; return }
    $p | ForEach-Object { Stop-Process -Id $_ -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
  }
  throw 'Claude is still running'
}
function Move-Folder([string]$from, [string]$to) {
  for ($i = 0; ; $i++) { try { [IO.Directory]::Move($from, $to); return } catch { if ($i -ge 20) { throw }; Start-Sleep -Milliseconds 500 } }
}
function Open-Claude { Start-Process -FilePath $exe }

New-Item -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock' -Force | Out-Null
Set-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock' -Name AllowAllTrustedApps -Value 1 -Type DWord
$msix = Join-Path $env:RUNNER_TEMP 'Claude.msix'
curl.exe -sSL --fail -o $msix https://claude.ai/api/desktop/win32/x64/msix/latest/redirect
if ($LASTEXITCODE -ne 0) { throw 'download failed' }
Add-AppxPackage -Path $msix
$pkg = Get-AppxPackage -Name Claude
Write-Host "Claude $($pkg.Version)"
$exe = Join-Path $pkg.InstallLocation 'app\Claude.exe'

Open-Claude; Start-Sleep 40; Show '1-first-start'; Stop-Claude
Open-Claude; Start-Sleep 25; Show '2-normal-restart'; Stop-Claude
$slot = (Get-ChildItem "$env:LOCALAPPDATA\Claude-Data" -Directory -Filter 'claude_*' | Select-Object -First 1).FullName
Write-Host "slot: $slot"
Write-Host "files: $((Get-ChildItem $slot -Force | ForEach-Object Name) -join ', ')"

foreach ($case in @(
    @{ name = '3-next-to-the-original'; stash = "$slot.launcher-stash" },
    @{ name = '4-in-the-launcher-folder'; stash = "$env:LOCALAPPDATA\ClaudeLauncher\main-profile\$(Split-Path $slot -Leaf)" })) {
  New-Item -ItemType Directory -Force (Split-Path $case.stash) | Out-Null
  Move-Folder $slot $case.stash
  Open-Claude; Start-Sleep 25; Show $case.name
  # What a person does when no window shows up: opens Claude again.
  Open-Claude; Start-Sleep 10; Show "$($case.name)-opened-again"
  Stop-Claude
  if (Test-Path $slot) { Remove-Item $slot -Recurse -Force }
  Move-Folder $case.stash $slot
  Open-Claude; Start-Sleep 20; Show "$($case.name)-put-back"; Stop-Claude
}
