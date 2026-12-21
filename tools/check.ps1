# Runs the local verification checks for Multi-Account Launcher in one command:
#   1. npm run typecheck
#   2. npm test (prints only failures and the summary)
#   3. rust: cargo fmt --check, cargo clippy and cargo test when src-tauri/ exists
#   4. Optional -Shots: runs the UI harness with its default scenario and writes PNGs to out/shots/
#      (uses a fake preload; never opens Claude Desktop or touches real profiles).
# Ends with "PASSED" or "FAILED: <reasons>" and exits 0 or 1.
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools/check.ps1 [-Shots]
param(
  [switch]$Shots
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$failures = New-Object System.Collections.Generic.List[string]

function Format-Arg([string]$value) {
  if ($null -eq $value -or $value -eq '') { return '""' }
  if ($value -match '[\s"]') {
    return '"' + ($value -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
  }
  return $value
}

function Strip-Ansi([string]$text) {
  if (-not $text) { return '' }
  return [regex]::Replace($text, '\x1b\[[0-9;]*[A-Za-z]', '')
}

function Invoke-Step {
  param(
    [string]$FilePath,
    [string[]]$Arguments,
    [string]$WorkingDirectory,
    [int]$TimeoutSeconds = 300
  )
  $outFile = [System.IO.Path]::GetTempFileName()
  $errFile = [System.IO.Path]::GetTempFileName()
  try {
    $argLine = ($Arguments | ForEach-Object { Format-Arg $_ }) -join ' '
    $p = Start-Process -FilePath $FilePath -ArgumentList $argLine -WorkingDirectory $WorkingDirectory `
      -NoNewWindow -PassThru -RedirectStandardOutput $outFile -RedirectStandardError $errFile
    $null = $p.Handle
    $timedOut = -not $p.WaitForExit($TimeoutSeconds * 1000)
    if ($timedOut) {
      try { $p.Kill() } catch {}
      $exitCode = -1
    } else {
      $p.WaitForExit()
      $exitCode = $p.ExitCode
    }
    $stdout = [System.IO.File]::ReadAllText($outFile, [System.Text.Encoding]::UTF8)
    $stderr = [System.IO.File]::ReadAllText($errFile, [System.Text.Encoding]::UTF8)
    return [pscustomobject]@{
      ExitCode = $exitCode
      TimedOut = $timedOut
      Stdout   = $stdout
      Stderr   = $stderr
    }
  } finally {
    Remove-Item -LiteralPath $outFile, $errFile -Force -ErrorAction SilentlyContinue
  }
}

function Get-MeaningfulLines([string]$text) {
  $clean = Strip-Ansi $text
  $lines = @($clean -split "`r?`n" | Where-Object {
    $t = $_.Trim()
    $t -ne '' -and $t -notmatch '^>\s'
  })
  return $lines
}

# 1. Typecheck
Write-Output '== typecheck'
$tc = Invoke-Step -FilePath 'cmd.exe' -Arguments @('/d', '/c', 'npm', 'run', 'typecheck') -WorkingDirectory $root -TimeoutSeconds 180
if ($tc.TimedOut) {
  Write-Output '   FAILED (timed out)'
  $failures.Add('typecheck (timed out)')
} elseif ($tc.ExitCode -ne 0) {
  Write-Output "   FAILED (exit $($tc.ExitCode))"
  foreach ($line in (Get-MeaningfulLines ($tc.Stdout + "`n" + $tc.Stderr))) {
    Write-Output "   $line"
  }
  $failures.Add("typecheck (exit $($tc.ExitCode))")
} else {
  Write-Output '   ok'
}

# 2. Tests (also runs npm run build, which recreates out/)
Write-Output '== test'
$ts = Invoke-Step -FilePath 'cmd.exe' -Arguments @('/d', '/c', 'npm', 'test') -WorkingDirectory $root -TimeoutSeconds 300
$testCombined = Strip-Ansi ($ts.Stdout + "`n" + $ts.Stderr)

$mTotal = [regex]::Match($testCombined, '(?m)^\s*(?:\u2139|#)\s+tests\s+(\d+)\s*$')
$mPass = [regex]::Match($testCombined, '(?m)^\s*(?:\u2139|#)\s+pass\s+(\d+)\s*$')
$mFail = [regex]::Match($testCombined, '(?m)^\s*(?:\u2139|#)\s+fail\s+(\d+)\s*$')
$mCancelled = [regex]::Match($testCombined, '(?m)^\s*(?:\u2139|#)\s+cancelled\s+(\d+)\s*$')
$mSkipped = [regex]::Match($testCombined, '(?m)^\s*(?:\u2139|#)\s+skipped\s+(\d+)\s*$')
$mDuration = [regex]::Match($testCombined, '(?m)^\s*(?:\u2139|#)\s+duration_ms\s+([\d.]+)\s*$')

if ($ts.TimedOut) {
  Write-Output '   FAILED (timed out)'
  $failures.Add('test (timed out)')
} elseif (-not $mTotal.Success -or -not $mPass.Success) {
  Write-Output "   FAILED (no test summary; exit $($ts.ExitCode))"
  foreach ($line in (Get-MeaningfulLines $testCombined)) {
    Write-Output "   $line"
  }
  $failures.Add("test (exit $($ts.ExitCode))")
} else {
  $total = [int]$mTotal.Groups[1].Value
  $passed = [int]$mPass.Groups[1].Value
  $failed = if ($mFail.Success) { [int]$mFail.Groups[1].Value } else { 0 }
  $cancelled = if ($mCancelled.Success) { [int]$mCancelled.Groups[1].Value } else { 0 }
  $skipped = if ($mSkipped.Success) { [int]$mSkipped.Groups[1].Value } else { 0 }

  $parts = New-Object System.Collections.Generic.List[string]
  $parts.Add("$passed/$total passed")
  if ($failed -gt 0) { $parts.Add("$failed failed") }
  if ($cancelled -gt 0) { $parts.Add("$cancelled cancelled") }
  if ($skipped -gt 0) { $parts.Add("$skipped skipped") }
  $durText = ''
  if ($mDuration.Success) {
    $sec = [string]::Format([System.Globalization.CultureInfo]::InvariantCulture, '{0:0.0}', ([double]$mDuration.Groups[1].Value) / 1000.0)
    $durText = " ($sec s)"
  }
  Write-Output ('   ' + ($parts -join ', ') + $durText)

  $testFailed = ($ts.ExitCode -ne 0) -or ($failed -gt 0) -or ($cancelled -gt 0) -or ($total -eq 0)
  if ($testFailed) {
    $testStdout = Strip-Ansi $ts.Stdout
    $mFailBlock = [regex]::Match($testStdout, '(?ms)^\s*\u2716\s+failing tests:\s*\r?\n(.*)$')
    if (-not $mFailBlock.Success) {
      $mFailBlock = [regex]::Match($testCombined, '(?ms)^\s*\u2716\s+failing tests:\s*\r?\n(.*)$')
    }
    if ($mFailBlock.Success) {
      Write-Output '   failing tests:'
      $blockLines = @($mFailBlock.Groups[1].Value -split "`r?`n")
      foreach ($line in $blockLines) {
        if ($line.Trim() -ne '') { Write-Output "   $line" }
      }
    } else {
      $errLines = @($testCombined -split "`r?`n" | Where-Object {
        $_ -match '^\s*\u2716\s' -or $_ -match 'AssertionError|ERR_|Error:'
      })
      if ($errLines.Count -eq 0) { $errLines = Get-MeaningfulLines $testCombined | Select-Object -Last 30 }
      foreach ($line in $errLines) { Write-Output "   $line" }
    }

    if ($failed -gt 0) { $failures.Add("test ($failed failed)") }
    elseif ($cancelled -gt 0) { $failures.Add("test ($cancelled cancelled)") }
    elseif ($total -eq 0) { $failures.Add('test (0 tests ran)') }
    else { $failures.Add("test (exit $($ts.ExitCode))") }
  }
}

# 3. Rust checks (fmt, clippy, test) when src-tauri/ exists
$tauriManifest = Join-Path $root 'src-tauri\Cargo.toml'
if (Test-Path -LiteralPath $tauriManifest) {
  Write-Output '== rust'
  $cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
  $cargoExe = if ($cargoCmd) { $cargoCmd.Source } else { $null }
  $fallbackCargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
  if (-not $cargoExe -and (Test-Path -LiteralPath (Join-Path $fallbackCargoBin 'cargo.exe'))) {
    $cargoExe = Join-Path $fallbackCargoBin 'cargo.exe'
  }

  if (-not $cargoExe) {
    Write-Output '   warning: cargo not found in PATH or %USERPROFILE%\.cargo\bin (skipped)'
  } else {
    $prevPath = $env:PATH
    $prevCargoHome = $env:CARGO_HOME
    $prevRustupHome = $env:RUSTUP_HOME
    try {
      $cargoBinDir = Split-Path -Parent $cargoExe
      if (($env:PATH -split ';') -notcontains $cargoBinDir) {
        $env:PATH = "$cargoBinDir;$env:PATH"
      }
      $cargoHomeCandidate = Split-Path -Parent $cargoBinDir
      if (-not $env:CARGO_HOME -and (Split-Path -Leaf $cargoHomeCandidate) -eq '.cargo') {
        $ownerHome = Split-Path -Parent $cargoHomeCandidate
        $profileRustupSettings = Join-Path $env:USERPROFILE '.rustup\settings.toml'
        if (($ownerHome -ne $env:USERPROFILE) -and -not (Test-Path -LiteralPath $profileRustupSettings)) {
          $env:CARGO_HOME = $cargoHomeCandidate
          if (-not $env:RUSTUP_HOME) { $env:RUSTUP_HOME = Join-Path $ownerHome '.rustup' }
        }
      }

      # tauri::generate_context!() expects frontendDist (out/web) to exist during cargo clippy / test.
      $buildWebOk = $true
      $outWebHtml = Join-Path $root 'out\web\renderer\index.html'
      if (-not (Test-Path -LiteralPath $outWebHtml) -and (Test-Path -LiteralPath (Join-Path $root 'out\src\renderer\index.html'))) {
        $bw = Invoke-Step -FilePath 'node' -Arguments @('scripts/build-web.ts') -WorkingDirectory $root -TimeoutSeconds 120
        if ($bw.TimedOut -or $bw.ExitCode -ne 0) {
          Write-Output "   FAILED (build-web exit $($bw.ExitCode))"
          foreach ($line in (Get-MeaningfulLines ($bw.Stdout + "`n" + $bw.Stderr) | Select-Object -Last 20)) {
            Write-Output "   $line"
          }
          $failures.Add("rust (build-web exit $($bw.ExitCode))")
          $buildWebOk = $false
        }
      }

      $rustOk = $true
      if ($buildWebOk) {
        $fmt = Invoke-Step -FilePath $cargoExe -Arguments @('fmt', '--manifest-path', 'src-tauri/Cargo.toml', '--check') -WorkingDirectory $root -TimeoutSeconds 120
        if ($fmt.TimedOut) {
          Write-Output '   FAILED (cargo fmt timed out)'
          $failures.Add('rust fmt (timed out)')
          $rustOk = $false
        } elseif ($fmt.ExitCode -ne 0) {
          Write-Output "   FAILED (cargo fmt exit $($fmt.ExitCode))"
          foreach ($line in (Get-MeaningfulLines ($fmt.Stdout + "`n" + $fmt.Stderr) | Select-Object -First 25)) {
            Write-Output "   $line"
          }
          $failures.Add("rust fmt (exit $($fmt.ExitCode))")
          $rustOk = $false
        }

        $clippy = Invoke-Step -FilePath $cargoExe -Arguments @('clippy', '--manifest-path', 'src-tauri/Cargo.toml', '--all-targets', '--', '-D', 'warnings') -WorkingDirectory $root -TimeoutSeconds 600
        if ($clippy.TimedOut) {
          Write-Output '   FAILED (cargo clippy timed out)'
          $failures.Add('rust clippy (timed out)')
          $rustOk = $false
        } elseif ($clippy.ExitCode -ne 0) {
          Write-Output "   FAILED (cargo clippy exit $($clippy.ExitCode))"
          foreach ($line in (Get-MeaningfulLines ($clippy.Stderr + "`n" + $clippy.Stdout) | Select-Object -Last 30)) {
            Write-Output "   $line"
          }
          $failures.Add("rust clippy (exit $($clippy.ExitCode))")
          $rustOk = $false
        }

        $ctest = Invoke-Step -FilePath $cargoExe -Arguments @('test', '--manifest-path', 'src-tauri/Cargo.toml') -WorkingDirectory $root -TimeoutSeconds 600
        $ctestCombined = Strip-Ansi ($ctest.Stdout + "`n" + $ctest.Stderr)
        if ($ctest.TimedOut) {
          Write-Output '   FAILED (cargo test timed out)'
          $failures.Add('rust test (timed out)')
          $rustOk = $false
        } elseif ($ctest.ExitCode -ne 0) {
          Write-Output "   FAILED (cargo test exit $($ctest.ExitCode))"
          foreach ($line in (Get-MeaningfulLines $ctestCombined | Select-Object -Last 30)) {
            Write-Output "   $line"
          }
          $failures.Add("rust test (exit $($ctest.ExitCode))")
          $rustOk = $false
        } elseif ($rustOk) {
          $passedTotal = 0
          foreach ($m in [regex]::Matches($ctestCombined, 'test result: ok\. (\d+) passed;')) {
            $passedTotal += [int]$m.Groups[1].Value
          }
          Write-Output "   fmt + clippy ok, $passedTotal tests passed"
        }
      }
    } finally {
      $env:PATH = $prevPath
      $env:CARGO_HOME = $prevCargoHome
      $env:RUSTUP_HOME = $prevRustupHome
    }
  }
}

# 4. Optional UI harness screenshots
if ($Shots) {
  Write-Output '== shots'
  $harnessDir = if ($env:LAUNCHER_HARNESS -and $env:LAUNCHER_HARNESS.Trim() -ne '') {
    $env:LAUNCHER_HARNESS.Trim()
  } else {
    'C:\codiguinhos\launcher-harness'
  }
  $harnessMain = Join-Path $harnessDir 'harness\main.cjs'
  $scenarioFile = Join-Path $harnessDir 'harness\scenario.cjs'
  $electronCandidates = @(
    (Join-Path $root 'node_modules\electron\dist\electron.exe'),
    (Join-Path $harnessDir 'el\node_modules\electron\dist\electron.exe'),
    (Join-Path $harnessDir 'node_modules\electron\dist\electron.exe')
  )
  $electronExe = $electronCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
  $rendererDir = Join-Path $root 'out\src\renderer'
  $shotsDir = Join-Path $root 'out\shots'

  if (-not (Test-Path -LiteralPath $harnessMain) -or -not (Test-Path -LiteralPath $scenarioFile)) {
    Write-Output "   warning: harness not found at $harnessDir (skipped)"
  } elseif (-not (Test-Path -LiteralPath (Join-Path $rendererDir 'index.html'))) {
    Write-Output '   skipped (out/src/renderer/index.html missing)'
  } elseif (-not $electronExe) {
    Write-Output '   FAILED (electron.exe not found in node_modules\electron\dist; run npm ci)'
    $failures.Add('shots (electron not installed)')
  } else {
    if (Test-Path -LiteralPath $shotsDir) {
      Remove-Item -LiteralPath $shotsDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $shotsDir -Force | Out-Null

    $sh = Invoke-Step -FilePath $electronExe `
      -Arguments @($harnessMain, $rendererDir, $shotsDir, $scenarioFile) `
      -WorkingDirectory $root -TimeoutSeconds 300
    $shotCombined = Strip-Ansi ($sh.Stdout + "`n" + $sh.Stderr)
    $scenarioErr = @($shotCombined -split "`r?`n" | Where-Object { $_ -match 'SCENARIO ERROR' })
    $pngs = @(Get-ChildItem -LiteralPath $shotsDir -Filter '*.png' -File -ErrorAction SilentlyContinue)

    if ($sh.TimedOut) {
      Write-Output '   FAILED (harness timed out)'
      $failures.Add('shots (timed out)')
    } elseif ($sh.ExitCode -ne 0) {
      Write-Output "   FAILED (harness exit $($sh.ExitCode))"
      foreach ($line in (Get-MeaningfulLines ($sh.Stderr + "`n" + $sh.Stdout) | Select-Object -Last 20)) {
        Write-Output "   $line"
      }
      $failures.Add("shots (exit $($sh.ExitCode))")
    } elseif ($scenarioErr.Count -gt 0) {
      Write-Output '   FAILED (scenario error)'
      $mScErr = [regex]::Match($shotCombined, '(?ms)(SCENARIO ERROR.*)$')
      if ($mScErr.Success) {
        foreach ($line in ($mScErr.Groups[1].Value -split "`r?`n" | Select-Object -First 20)) {
          if ($line.Trim() -ne '') { Write-Output "   $line" }
        }
      }
      $failures.Add('shots (scenario error)')
    } elseif ($pngs.Count -eq 0) {
      Write-Output '   FAILED (no screenshots written to out/shots)'
      $failures.Add('shots (no screenshots)')
    } else {
      Write-Output "   $($pngs.Count) screenshots in out/shots"
    }
  }
}

if ($failures.Count -eq 0) {
  Write-Output 'PASSED'
  exit 0
}
Write-Output ('FAILED: ' + ($failures -join '; '))
exit 1
