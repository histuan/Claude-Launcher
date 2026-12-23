# Measures startup timings of the compiled Tauri release binary across N runs on isolated temp folders.
# Pre-populates config.json with the test stand-in Claude binary (never touches real profiles or real config).
# Usage: powershell -ExecutionPolicy Bypass -File docs\perf\scripts\tauri-startup.ps1 -Runs 20 -Out docs\perf\2026-12-22-tauri-startup.csv
param(
  [int]$Runs = 20,
  [string]$Out = 'docs\perf\2026-12-22-tauri-startup.csv'
)

$ErrorActionPreference = 'Stop'
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture

$root = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $PSScriptRoot))
$exe = Join-Path $root 'src-tauri\target\release\multi-account-launcher.exe'
$fakeCandidates = @(
  (Join-Path $root 'tools\fake-claude\target\debug\Claude.exe'),
  (Join-Path $root 'tools\fake-claude\target\release\Claude.exe')
)
$fakeSrc = $fakeCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1

if (-not (Test-Path -LiteralPath $exe)) { throw "Release binary missing: $exe" }
if (-not $fakeSrc) { throw 'Compiled fake Claude binary missing under tools/fake-claude/target.' }

Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class BenchWin32 {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hWnd, uint uCmd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
  [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtrW(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

  public const uint GW_OWNER = 4;
  public const int GWL_EXSTYLE = -20;
  public const long WS_EX_TOOLWINDOW = 0x00000080L;
  public const uint WM_CLOSE = 0x0010;

  public static IntPtr FindMainWindow(uint targetPid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, _) => {
      uint pid;
      GetWindowThreadProcessId(h, out pid);
      if (pid != targetPid) return true;
      if (GetWindow(h, GW_OWNER) != IntPtr.Zero) return true;
      long ex = GetWindowLongPtrW(h, GWL_EXSTYLE).ToInt64();
      if ((ex & WS_EX_TOOLWINDOW) != 0) return true;
      var sb = new StringBuilder(256);
      int len = GetWindowTextW(h, sb, sb.Capacity);
      if (len > 0 && sb.ToString(0, len).Contains("Multi-Account Launcher")) {
        found = h;
        return false;
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@

function Ms($text, $pattern) {
  if ($text -match $pattern) { [int]$Matches[1] } else { '' }
}

function NewLines($logPath, $skip) {
  if (Test-Path -LiteralPath $logPath) {
    @(Get-Content -LiteralPath $logPath -Encoding UTF8 | Select-Object -Skip $skip)
  } else {
    @()
  }
}

function Percentile([int[]]$values, [double]$p) {
  $sorted = @($values | Sort-Object)
  if ($sorted.Count -eq 0) { return 0 }
  $idx = [math]::Ceiling($p * $sorted.Count) - 1
  if ($idx -lt 0) { $idx = 0 }
  if ($idx -ge $sorted.Count) { $idx = $sorted.Count - 1 }
  return $sorted[$idx]
}

function Median([int[]]$values) {
  $sorted = @($values | Sort-Object)
  $n = $sorted.Count
  if ($n -eq 0) { return 0 }
  if ($n % 2 -eq 1) { return $sorted[[int]($n / 2)] }
  return [math]::Round(($sorted[$n / 2 - 1] + $sorted[$n / 2]) / 2.0, 1)
}

$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("launcher-tauri-bench-" + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$userProfile = Join-Path $tempRoot 'UserProfile'
$appdata = Join-Path $userProfile 'AppData\Roaming'
$localAppData = Join-Path $userProfile 'AppData\Local'
$webviewData = Join-Path $tempRoot 'WebView2'
$fakeAppDir = Join-Path $tempRoot 'WindowsApps\Claude_9.9.9.0_x64__teste\app'
$dataDir = Join-Path $appdata 'claude-launcher-tauri-dev'
$configFile = Join-Path $dataDir 'config.json'
$logFile = Join-Path $dataDir 'sign-in-timings.log'
$workDir = Join-Path $userProfile 'ClaudeProfiles\work'

try {
  foreach ($d in @($userProfile, $appdata, $localAppData, $webviewData, $fakeAppDir, $dataDir)) {
    New-Item -ItemType Directory -Path $d -Force | Out-Null
  }
  $fakeClaudeExe = Join-Path $fakeAppDir 'Claude.exe'
  Copy-Item -LiteralPath $fakeSrc -Destination $fakeClaudeExe -Force

  $cfgObj = [ordered]@{
    version = 1
    greetingName = $null
    accounts = @(
      [ordered]@{ id = 'main'; label = $null; email = $null; realName = $null; photo = $null; profileDir = $null; signedIn = $true }
      [ordered]@{ id = 'work'; label = 'Work'; email = $null; realName = $null; photo = $null; profileDir = $workDir; signedIn = $true }
    )
    claudeApp = [ordered]@{ exe = $fakeClaudeExe; family = 'Claude_teste' }
    windowsName = 'JohnDoe'
    defaultProfile = $null
    knownUpdate = $null
    claudeCheck = $null
    lastSeenVersion = '1.0.5'
  }
  $cfgJson = ($cfgObj | ConvertTo-Json -Depth 5) + "`n"
  [System.IO.File]::WriteAllText($configFile, $cfgJson, [System.Text.UTF8Encoding]::new($false))

  $rows = @()
  $webviewLower = $webviewData.ToLowerInvariant()

  for ($i = 1; $i -le $Runs; $i++) {
    $skip = if (Test-Path -LiteralPath $logFile) { @(Get-Content -LiteralPath $logFile -Encoding UTF8).Count } else { 0 }

    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $exe
    $psi.UseShellExecute = $false
    $psi.Environment['APPDATA'] = $appdata
    $psi.Environment['LOCALAPPDATA'] = $localAppData
    $psi.Environment['USERPROFILE'] = $userProfile
    $psi.Environment['USERNAME'] = 'JohnDoe'
    $psi.Environment['WEBVIEW2_USER_DATA_FOLDER'] = $webviewData
    [void]$psi.Environment.Remove('WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS')

    $sw = [Diagnostics.Stopwatch]::StartNew()
    $proc = [System.Diagnostics.Process]::Start($psi)
    $windowVisibleMs = ''
    $cardsSeenMs = ''

    while ($sw.ElapsedMilliseconds -lt 20000) {
      if ($proc.HasExited) { throw "Launcher exited early on run $i with code $($proc.ExitCode)" }
      if ($windowVisibleMs -eq '') {
        $hwnd = [BenchWin32]::FindMainWindow([uint32]$proc.Id)
        if ($hwnd -ne [IntPtr]::Zero -and [BenchWin32]::IsWindowVisible($hwnd)) {
          $windowVisibleMs = [int]$sw.ElapsedMilliseconds
        }
      }
      $newText = (NewLines $logFile $skip) -join "`n"
      if ($cardsSeenMs -eq '' -and $newText -match 'startup: cards shown:') {
        $cardsSeenMs = [int]$sw.ElapsedMilliseconds
      }
      if ($cardsSeenMs -ne '' -and $newText -match 'startup: process query:') {
        break
      }
      Start-Sleep -Milliseconds 15
    }

    $newText = (NewLines $logFile $skip) -join "`n"
    $rows += [pscustomobject]@{
      run = $i
      window_visible_ms = $windowVisibleMs
      cards_line_seen_ms = $cardsSeenMs
      cards_shown_ms = Ms $newText 'cards shown: (\d+) ms'
      config_ms = Ms $newText 'config (\d+) ms'
      window_ms = Ms $newText 'window (\d+) ms'
      first_state_ms = Ms $newText 'first state (\d+) ms'
      windows_name_ms = Ms $newText 'waited for the Windows name (\d+) ms'
      process_query_ms = Ms $newText 'process query: (\d+) ms'
    }

    $hwndClose = [BenchWin32]::FindMainWindow([uint32]$proc.Id)
    if ($hwndClose -ne [IntPtr]::Zero) {
      [void][BenchWin32]::PostMessageW($hwndClose, [BenchWin32]::WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero)
    }
    if (-not $proc.WaitForExit(8000)) {
      $proc.Kill()
      $proc.WaitForExit(5000) | Out-Null
    }
    $waitWv = [Diagnostics.Stopwatch]::StartNew()
    while ($waitWv.ElapsedMilliseconds -lt 8000) {
      $wv = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue | Where-Object {
        $_.CommandLine -and $_.CommandLine.ToLowerInvariant().Contains($webviewLower)
      })
      if ($wv.Count -eq 0) { break }
      Start-Sleep -Milliseconds 100
    }
    Start-Sleep -Milliseconds 300
  }

  $outPath = if ([System.IO.Path]::IsPathRooted($Out)) { $Out } else { Join-Path $root $Out }
  $rows | Export-Csv -NoTypeInformation -Encoding UTF8 -Path $outPath

  $cards = @($rows | Where-Object { $_.cards_shown_ms -ne '' } | ForEach-Object { [int]$_.cards_shown_ms })
  $cfg = @($rows | Where-Object { $_.config_ms -ne '' } | ForEach-Object { [int]$_.config_ms })
  $win = @($rows | Where-Object { $_.window_ms -ne '' } | ForEach-Object { [int]$_.window_ms })
  $first = @($rows | Where-Object { $_.first_state_ms -ne '' } | ForEach-Object { [int]$_.first_state_ms })
  $pq = @($rows | Where-Object { $_.process_query_ms -ne '' } | ForEach-Object { [int]$_.process_query_ms })
  $vis = @($rows | Where-Object { $_.window_visible_ms -ne '' } | ForEach-Object { [int]$_.window_visible_ms })

  Write-Output "runs=$($rows.Count) valid_cards=$($cards.Count)"
  Write-Output ("cards_shown_ms: median={0} p90={1} min={2} max={3} (run1={4})" -f (Median $cards), (Percentile $cards 0.9), ($cards | Measure-Object -Minimum).Minimum, ($cards | Measure-Object -Maximum).Maximum, $cards[0])
  Write-Output ("breakdown_median_ms: config={0} window={1} first_state={2} process_query={3} window_visible={4}" -f (Median $cfg), (Median $win), (Median $first), (Median $pq), (Median $vis))
} finally {
  for ($attempt = 0; $attempt -lt 20; $attempt++) {
    try {
      if (Test-Path -LiteralPath $tempRoot) { Remove-Item -LiteralPath $tempRoot -Recurse -Force }
      break
    } catch {
      Start-Sleep -Milliseconds 150
    }
  }
}
