# Runs the local verification checks for Multi-Account Launcher in one command:
#   1. npm run typecheck
#   2. npm test (prints only failures and the summary)
#   3. rust: cargo fmt --check, cargo clippy and cargo test when src-tauri/ exists
#   4. Optional -Shots: builds out/web/ and runs Playwright UI & accessibility tests in Edge
#      (typed fake window.launcher; never opens Claude Desktop or touches real profiles; never updates snapshots).
#   5. Optional -App: builds the Tauri binary (no installer) and runs app-tests/ against the real app via CDP
#      (isolated temp folders only; never touches real config or profiles). Its windows open on a hidden desktop;
#      set SHOW_WINDOWS=1 to see them (tools/hidden-desktop.ps1).
# Ends with "PASSED" or "FAILED: <reasons>" and exits 0 or 1.
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools/check.ps1 [-Shots] [-App]
param(
  [switch]$Shots,
  [switch]$App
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
        }

        $fakeManifest = Join-Path $root 'tools\fake-claude\Cargo.toml'
        if (Test-Path -LiteralPath $fakeManifest) {
          $ffmt = Invoke-Step -FilePath $cargoExe -Arguments @('fmt', '--manifest-path', 'tools/fake-claude/Cargo.toml', '--check') -WorkingDirectory $root -TimeoutSeconds 120
          if ($ffmt.TimedOut -or $ffmt.ExitCode -ne 0) {
            Write-Output "   FAILED (fake-claude cargo fmt exit $($ffmt.ExitCode))"
            foreach ($line in (Get-MeaningfulLines ($ffmt.Stdout + "`n" + $ffmt.Stderr) | Select-Object -First 20)) {
              Write-Output "   $line"
            }
            $failures.Add("rust fake-claude fmt (exit $($ffmt.ExitCode))")
            $rustOk = $false
          }

          $fclippy = Invoke-Step -FilePath $cargoExe -Arguments @('clippy', '--manifest-path', 'tools/fake-claude/Cargo.toml', '--all-targets', '--', '-D', 'warnings') -WorkingDirectory $root -TimeoutSeconds 300
          if ($fclippy.TimedOut -or $fclippy.ExitCode -ne 0) {
            Write-Output "   FAILED (fake-claude cargo clippy exit $($fclippy.ExitCode))"
            foreach ($line in (Get-MeaningfulLines ($fclippy.Stderr + "`n" + $fclippy.Stdout) | Select-Object -Last 25)) {
              Write-Output "   $line"
            }
            $failures.Add("rust fake-claude clippy (exit $($fclippy.ExitCode))")
            $rustOk = $false
          }
        }

        if ($rustOk) {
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

# 4. Optional UI screen comparison and accessibility tests (Edge + Playwright on out/web/)
if ($Shots) {
  Write-Output '== shots'
  $edgeCandidates = @()
  if (${env:ProgramFiles(x86)}) { $edgeCandidates += (Join-Path ${env:ProgramFiles(x86)} 'Microsoft\Edge\Application\msedge.exe') }
  if ($env:ProgramFiles) { $edgeCandidates += (Join-Path $env:ProgramFiles 'Microsoft\Edge\Application\msedge.exe') }
  if ($env:LOCALAPPDATA) { $edgeCandidates += (Join-Path $env:LOCALAPPDATA 'Microsoft\Edge\Application\msedge.exe') }
  $edgeExe = $edgeCandidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
  if (-not $edgeExe) {
    $edgeCmd = Get-Command msedge -ErrorAction SilentlyContinue
    if ($edgeCmd) { $edgeExe = $edgeCmd.Source }
  }

  $srcRendererHtml = Join-Path $root 'out\src\renderer\index.html'
  $resultsDir = Join-Path $root 'out\ui-test-results'
  $reportPath = Join-Path $resultsDir 'report.json'

  if (-not $edgeExe) {
    Write-Output '   FAILED (Microsoft Edge not found; install Edge to run UI tests)'
    $failures.Add('shots (Microsoft Edge not found)')
  } elseif (-not (Test-Path -LiteralPath $srcRendererHtml)) {
    Write-Output '   FAILED (out/src/renderer/index.html missing)'
    $failures.Add('shots (build output missing)')
  } else {
    $shotsSw = [System.Diagnostics.Stopwatch]::StartNew()
    $bw = Invoke-Step -FilePath 'node' -Arguments @('scripts/build-web.ts') -WorkingDirectory $root -TimeoutSeconds 120
    if ($bw.TimedOut -or $bw.ExitCode -ne 0) {
      Write-Output "   FAILED (build-web exit $($bw.ExitCode))"
      foreach ($line in (Get-MeaningfulLines ($bw.Stdout + "`n" + $bw.Stderr) | Select-Object -Last 20)) {
        Write-Output "   $line"
      }
      $failures.Add("shots (build-web exit $($bw.ExitCode))")
    } else {
      if (Test-Path -LiteralPath $resultsDir) {
        Remove-Item -LiteralPath $resultsDir -Recurse -Force
      }
      New-Item -ItemType Directory -Path $resultsDir -Force | Out-Null

      # Never pass --update-snapshots here; updating reference PNGs is an explicit separate command (npm run test:ui:update).
      $pw = Invoke-Step -FilePath 'cmd.exe' -Arguments @('/d', '/c', 'npx', 'playwright', 'test') -WorkingDirectory $root -TimeoutSeconds 300
      $shotsSw.Stop()
      $shotsSec = [string]::Format([System.Globalization.CultureInfo]::InvariantCulture, '{0:0.0}', $shotsSw.Elapsed.TotalSeconds)

      if ($pw.TimedOut) {
        Write-Output '   FAILED (playwright timed out)'
        $failures.Add('shots (timed out)')
      } elseif ($pw.ExitCode -ne 0) {
        Write-Output "   FAILED (playwright exit $($pw.ExitCode), $shotsSec s)"
        $failReasons = New-Object System.Collections.Generic.List[string]

        if (Test-Path -LiteralPath $reportPath) {
          try {
            $report = Get-Content -LiteralPath $reportPath -Raw -Encoding UTF8 | ConvertFrom-Json
            $stack = New-Object System.Collections.Generic.List[object]
            if ($report.suites) {
              foreach ($s in $report.suites) { if ($null -ne $s) { $stack.Add($s) } }
            }
            while ($stack.Count -gt 0) {
              $suite = $stack[0]
              $stack.RemoveAt(0)
              if ($suite.suites) {
                foreach ($child in $suite.suites) { if ($null -ne $child) { $stack.Add($child) } }
              }
              if (-not $suite.specs) { continue }
              foreach ($spec in $suite.specs) {
                if ($null -eq $spec -or -not $spec.tests) { continue }
                foreach ($t in $spec.tests) {
                  if ($null -eq $t -or $t.status -eq 'expected' -or $t.status -eq 'skipped') { continue }
                  $lastResult = if ($t.results) { @($t.results) | Select-Object -Last 1 } else { $null }
                  $attachments = if ($lastResult -and $lastResult.attachments) { @($lastResult.attachments) } else { @() }
                  $diffAtts = @($attachments | Where-Object { $_.name -like '*-diff*' -and $_.path })
                  $actualAtts = @($attachments | Where-Object { $_.name -like '*-actual*' -and $_.path })
                  $errMsg = if ($lastResult -and $lastResult.error -and $lastResult.error.message) { Strip-Ansi $lastResult.error.message } else { '' }
                  $errLines = @($errMsg -split "`r?`n" | Where-Object { $_.Trim() -ne '' })
                  $detailLine = ($errLines | Where-Object { $_ -match 'pixels|Expected an image|Snapshot:|Unexpected axe-core' } | Select-Object -First 1)
                  if (-not $detailLine -and $errLines.Count -gt 0) { $detailLine = $errLines[0] }

                  if ($diffAtts.Count -gt 0) {
                    foreach ($att in $diffAtts) {
                      $screen = ($att.name -replace '-diff(\.png)?$', '')
                      $relDiff = $att.path
                      if ($relDiff.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase)) {
                        $relDiff = $relDiff.Substring($root.Length).TrimStart('\', '/')
                      }
                      Write-Output "   screen changed: $screen -> $relDiff"
                      if ($detailLine) { Write-Output "     $($detailLine.Trim())" }
                      $failReasons.Add("$screen ($relDiff)")
                    }
                  } elseif ($actualAtts.Count -gt 0) {
                    foreach ($att in $actualAtts) {
                      $screen = ($att.name -replace '-actual(\.png)?$', '')
                      $relActual = $att.path
                      if ($relActual.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase)) {
                        $relActual = $relActual.Substring($root.Length).TrimStart('\', '/')
                      }
                      Write-Output "   screen mismatch: $screen -> $relActual"
                      if ($detailLine) { Write-Output "     $($detailLine.Trim())" }
                      $failReasons.Add("$screen ($relActual)")
                    }
                  } else {
                    Write-Output "   test failed: $($spec.title)"
                    foreach ($line in ($errLines | Select-Object -First 8)) {
                      Write-Output "     $($line.Trim())"
                    }
                    $failReasons.Add($spec.title)
                  }
                }
              }
            }
          } catch {
            foreach ($line in (Get-MeaningfulLines ($pw.Stdout + "`n" + $pw.Stderr) | Select-Object -Last 25)) {
              Write-Output "   $line"
            }
          }
        } else {
          foreach ($line in (Get-MeaningfulLines ($pw.Stdout + "`n" + $pw.Stderr) | Select-Object -Last 25)) {
            Write-Output "   $line"
          }
        }

        if ($failReasons.Count -gt 0) {
          $summaryList = ($failReasons | Select-Object -First 3) -join ', '
          if ($failReasons.Count -gt 3) { $summaryList += " (+$($failReasons.Count - 3) more)" }
          $failures.Add("shots ($summaryList)")
        } else {
          $failures.Add("shots (exit $($pw.ExitCode))")
        }
      } else {
        $passedCount = 0
        if (Test-Path -LiteralPath $reportPath) {
          try {
            $report = Get-Content -LiteralPath $reportPath -Raw -Encoding UTF8 | ConvertFrom-Json
            $passedCount = [int]$report.stats.expected
          } catch {}
        }
        $snapCount = @(Get-ChildItem -LiteralPath (Join-Path $root 'ui-tests\snapshots') -Filter '*.png' -File -ErrorAction SilentlyContinue).Count
        Write-Output "   $passedCount tests passed, $snapCount reference screens matched ($shotsSec s)"
      }
    }
  }
}

# 5. Optional real Tauri app end-to-end tests (-App: builds binary without installer, runs app-tests/ via CDP)
if ($App) {
  Write-Output '== app'
  $appSw = [System.Diagnostics.Stopwatch]::StartNew()
  $cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
  $cargoExe = if ($cargoCmd) { $cargoCmd.Source } else { $null }
  $fallbackCargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
  if (-not $cargoExe -and (Test-Path -LiteralPath (Join-Path $fallbackCargoBin 'cargo.exe'))) {
    $cargoExe = Join-Path $fallbackCargoBin 'cargo.exe'
  }

  $srcRendererHtml = Join-Path $root 'out\src\renderer\index.html'
  $appResultsDir = Join-Path $root 'out\app-test-results'
  $appReportPath = Join-Path $appResultsDir 'report.json'

  if (-not $cargoExe) {
    Write-Output '   FAILED (cargo not found in PATH or %USERPROFILE%\.cargo\bin)'
    $failures.Add('app (cargo not found)')
  } elseif (-not (Test-Path -LiteralPath $srcRendererHtml)) {
    Write-Output '   FAILED (out/src/renderer/index.html missing)'
    $failures.Add('app (build output missing)')
  } else {
    $prevPath = $env:PATH
    $prevCargoHome = $env:CARGO_HOME
    $prevRustupHome = $env:RUSTUP_HOME
    $prevAppExe = $env:TAURI_APP_EXE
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

      $appPrepOk = $true
      $bw = Invoke-Step -FilePath 'node' -Arguments @('scripts/build-web.ts') -WorkingDirectory $root -TimeoutSeconds 120
      if ($bw.TimedOut -or $bw.ExitCode -ne 0) {
        Write-Output "   FAILED (build-web exit $($bw.ExitCode))"
        foreach ($line in (Get-MeaningfulLines ($bw.Stdout + "`n" + $bw.Stderr) | Select-Object -Last 20)) {
          Write-Output "   $line"
        }
        $failures.Add("app (build-web exit $($bw.ExitCode))")
        $appPrepOk = $false
      }

      if ($appPrepOk) {
        $cbuild = Invoke-Step -FilePath $cargoExe -Arguments @('build', '--manifest-path', 'src-tauri/Cargo.toml') -WorkingDirectory $root -TimeoutSeconds 600
        if ($cbuild.TimedOut) {
          Write-Output '   FAILED (cargo build timed out)'
          $failures.Add('app (cargo build timed out)')
          $appPrepOk = $false
        } elseif ($cbuild.ExitCode -ne 0) {
          Write-Output "   FAILED (cargo build exit $($cbuild.ExitCode))"
          foreach ($line in (Get-MeaningfulLines ($cbuild.Stderr + "`n" + $cbuild.Stdout) | Select-Object -Last 30)) {
            Write-Output "   $line"
          }
          $failures.Add("app (cargo build exit $($cbuild.ExitCode))")
          $appPrepOk = $false
        }
      }

      if ($appPrepOk) {
        $fakeManifest = Join-Path $root 'tools\fake-claude\Cargo.toml'
        if (Test-Path -LiteralPath $fakeManifest) {
          $fbuild = Invoke-Step -FilePath $cargoExe -Arguments @('build', '--manifest-path', 'tools/fake-claude/Cargo.toml') -WorkingDirectory $root -TimeoutSeconds 300
          if ($fbuild.TimedOut -or $fbuild.ExitCode -ne 0) {
            Write-Output "   FAILED (fake-claude cargo build exit $($fbuild.ExitCode))"
            foreach ($line in (Get-MeaningfulLines ($fbuild.Stderr + "`n" + $fbuild.Stdout) | Select-Object -Last 25)) {
              Write-Output "   $line"
            }
            $failures.Add("app (fake-claude build exit $($fbuild.ExitCode))")
            $appPrepOk = $false
          }
        }
      }

      if ($appPrepOk) {
        $appExe = Join-Path $root 'src-tauri\target\debug\multi-account-launcher.exe'
        $fakeExe = Join-Path $root 'tools\fake-claude\target\debug\Claude.exe'
        $fakeMcpExe = Join-Path $root 'tools\fake-claude\target\debug\fake-mcp-server.exe'
        if (-not (Test-Path -LiteralPath $appExe)) {
          Write-Output "   FAILED (compiled binary missing: $appExe)"
          $failures.Add('app (binary missing)')
        } elseif ((Test-Path -LiteralPath (Join-Path $root 'tools\fake-claude\Cargo.toml')) -and (-not (Test-Path -LiteralPath $fakeExe) -or -not (Test-Path -LiteralPath $fakeMcpExe))) {
          Write-Output "   FAILED (fake Claude binaries missing: $fakeExe / $fakeMcpExe)"
          $failures.Add('app (fake Claude binary missing)')
        } else {
          if (Test-Path -LiteralPath $appResultsDir) {
            Remove-Item -LiteralPath $appResultsDir -Recurse -Force
          }
          New-Item -ItemType Directory -Path $appResultsDir -Force | Out-Null

          $prevFakeExe = $env:FAKE_CLAUDE_EXE
          try {
            $env:TAURI_APP_EXE = $appExe
            if (Test-Path -LiteralPath $fakeExe) { $env:FAKE_CLAUDE_EXE = $fakeExe }
            $pw = Invoke-Step -FilePath 'powershell.exe' -Arguments @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'tools/hidden-desktop.ps1', 'node', 'node_modules/@playwright/test/cli.js', 'test', '-c', 'playwright.app.config.ts') -WorkingDirectory $root -TimeoutSeconds 720
          } finally {
            $env:FAKE_CLAUDE_EXE = $prevFakeExe
          }
          $appSw.Stop()
          $appSec = [string]::Format([System.Globalization.CultureInfo]::InvariantCulture, '{0:0.0}', $appSw.Elapsed.TotalSeconds)

          $leakedFake = @(Get-CimInstance Win32_Process -Filter "Name='claude.exe' OR Name='fake-mcp-server.exe'" -ErrorAction SilentlyContinue | Where-Object {
            $_.ExecutablePath -and ($_.ExecutablePath -like '*\WindowsApps\Claude_9.9.9.0_x64__teste\*' -or $_.ExecutablePath -like '*\tools\fake-claude\*')
          })

          if ($pw.TimedOut) {
            Write-Output '   FAILED (playwright app tests timed out)'
            $failures.Add('app (timed out)')
          } elseif ($pw.ExitCode -ne 0) {
            Write-Output "   FAILED (playwright exit $($pw.ExitCode), $appSec s)"
            $failTitles = New-Object System.Collections.Generic.List[string]
            if (Test-Path -LiteralPath $appReportPath) {
              try {
                $report = Get-Content -LiteralPath $appReportPath -Raw -Encoding UTF8 | ConvertFrom-Json
                $stack = New-Object System.Collections.Generic.List[object]
                if ($report.suites) {
                  foreach ($s in $report.suites) { if ($null -ne $s) { $stack.Add($s) } }
                }
                while ($stack.Count -gt 0) {
                  $suite = $stack[0]
                  $stack.RemoveAt(0)
                  if ($suite.suites) {
                    foreach ($child in $suite.suites) { if ($null -ne $child) { $stack.Add($child) } }
                  }
                  if (-not $suite.specs) { continue }
                  foreach ($spec in $suite.specs) {
                    if ($null -eq $spec -or -not $spec.tests) { continue }
                    foreach ($t in $spec.tests) {
                      if ($null -eq $t -or $t.status -eq 'expected' -or $t.status -eq 'skipped') { continue }
                      $lastResult = if ($t.results) { @($t.results) | Select-Object -Last 1 } else { $null }
                      $errMsg = if ($lastResult -and $lastResult.error -and $lastResult.error.message) { Strip-Ansi $lastResult.error.message } else { '' }
                      $errLines = @($errMsg -split "`r?`n" | Where-Object { $_.Trim() -ne '' })
                      Write-Output "   test failed: $($spec.title)"
                      foreach ($line in ($errLines | Select-Object -First 8)) {
                        Write-Output "     $($line.Trim())"
                      }
                      $failTitles.Add($spec.title)
                    }
                  }
                }
              } catch {
                foreach ($line in (Get-MeaningfulLines ($pw.Stdout + "`n" + $pw.Stderr) | Select-Object -Last 25)) {
                  Write-Output "   $line"
                }
              }
            } else {
              foreach ($line in (Get-MeaningfulLines ($pw.Stdout + "`n" + $pw.Stderr) | Select-Object -Last 25)) {
                Write-Output "   $line"
              }
            }
            if ($failTitles.Count -gt 0) {
              $summaryList = ($failTitles | Select-Object -First 3) -join ', '
              if ($failTitles.Count -gt 3) { $summaryList += " (+$($failTitles.Count - 3) more)" }
              $failures.Add("app ($summaryList)")
            } else {
              $failures.Add("app (exit $($pw.ExitCode))")
            }
          } elseif ($leakedFake.Count -gt 0) {
            $leakedPids = ($leakedFake | ForEach-Object { $_.ProcessId }) -join ', '
            Write-Output "   FAILED (leftover fake Claude processes: PIDs $leakedPids)"
            $failures.Add("app (leftover fake Claude processes: $leakedPids)")
          } else {
            $passedCount = 0
            $skippedCount = 0
            if (Test-Path -LiteralPath $appReportPath) {
              try {
                $report = Get-Content -LiteralPath $appReportPath -Raw -Encoding UTF8 | ConvertFrom-Json
                $passedCount = [int]$report.stats.expected
                $skippedCount = [int]$report.stats.skipped
              } catch {}
            }
            $skipNote = if ($skippedCount -gt 0) { ", $skippedCount skipped" } else { '' }
            Write-Output "   $passedCount tests passed$skipNote ($appSec s)"
          }
        }
      }
    } finally {
      $env:PATH = $prevPath
      $env:CARGO_HOME = $prevCargoHome
      $env:RUSTUP_HOME = $prevRustupHome
      $env:TAURI_APP_EXE = $prevAppExe
    }
  }
}

if ($failures.Count -eq 0) {
  Write-Output 'PASSED'
  exit 0
}
Write-Output ('FAILED: ' + ($failures -join '; '))
exit 1
