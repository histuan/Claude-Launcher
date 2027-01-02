# Runs as SYSTEM, outside the job: when GitHub's own programs on the machine end, says what Windows wrote about it.
$c = Get-Content C:\witness.json | ConvertFrom-Json
function Say([string]$t) {
  $t = $t -replace '\s+', ' ' -replace [regex]::Escape($c.token), '***'
  for ($i = 0; $i -lt [Math]::Min($t.Length, 520); $i += 130) {
    $body = @{ state = 'pending'; context = $c.who; description = 'W ' + $t.Substring($i, [Math]::Min(130, $t.Length - $i)) } | ConvertTo-Json
    try { Invoke-RestMethod -Method Post -Uri $c.url -Headers @{ authorization = "Bearer $($c.token)" } -Body $body -TimeoutSec 5 | Out-Null } catch { }
  }
}
$from = Get-Date
$names = 'provjobd|Runner\.|hosted-compute'
$all = Get-CimInstance Win32_Process
$pids = $all.ProcessId
$mine = $all | Where-Object { $_.Name -match $names }
Say ('runner: ' + (($mine | ForEach-Object { '{0} {1}<{2}{3}' -f $_.Name, $_.ProcessId, $_.ParentProcessId, $(if ($pids -contains $_.ParentProcessId) { '' } else { ' (gone)' }) }) -join ', '))
$watch = $mine | ForEach-Object { $q = Get-Process -Id $_.ProcessId; [void]$q.Handle; $q }
while (-not ($watch | Where-Object { $_.HasExited })) { Start-Sleep -Milliseconds 100 }
Say ('ended ' + (Get-Date -Format 'ss.fff') + ': ' + (($watch | Where-Object { $_.HasExited } | ForEach-Object { '{0} {1} at {2:ss.fff} code {3}' -f $_.ProcessName, $_.Id, $_.ExitTime, $_.ExitCode }) -join ', '))
$dead = $watch.Id
$heirs = Get-CimInstance Win32_Process | Where-Object { $_.CreationDate -gt $from.AddSeconds(-1) -or $mine.ParentProcessId -contains $_.ProcessId } | ForEach-Object { '{0} {1}' -f $_.Name, $_.ProcessId }
Say ('parents now: ' + (($heirs | Where-Object { $mine.ParentProcessId -contains [int]($_ -split ' ')[-1] }) -join ', '))
$told = @{}
for ($k = 0; $k -lt 15; $k++) {
  foreach ($log in 'System', 'Application') {
    Get-WinEvent -FilterHashtable @{ LogName = $log; StartTime = (Get-Date).AddSeconds(-40) } -ErrorAction SilentlyContinue |
      Where-Object { $_.Id -in 1074, 109, 1000, 1026, 1001, 7031, 7034, 7036, 7040, 10000, 10001, 10006, 10010, 4647, 6006, 2004 -or $_.Level -le 2 } |
      Sort-Object TimeCreated | ForEach-Object {
        $key = "$log$($_.RecordId)"
        if (-not $told[$key] -and $told.Count -lt 14) { $told[$key] = 1; Say ('{0:ss.fff} {1} {2}: {3}' -f $_.TimeCreated, $_.ProviderName, $_.Id, $_.Message.Substring(0, [Math]::Min(230, $_.Message.Length))) } }
  }
  Start-Sleep 1
}
