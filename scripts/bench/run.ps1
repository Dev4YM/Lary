<#
.SYNOPSIS
  One benchmark run of the heavy case: two of your biggest chats running at
  once, side by side, on a fake agent, with the side panel open.

.DESCRIPTION
  Builds a throwaway Lary home (make_home.py: your settings without your
  accounts, copies of your two biggest chats, or the ones named), starts the
  Lary you built with its counters on (LARY_PERF) and its window open to the
  DevTools protocol, drives it (drive.mjs), and prints:

  - the window: how long a chat took to open, each switch between the two
    chats, how long it stalled, how many elements it draws;
  - Lary itself: processor, memory (start, end, peak), bytes written to disk;
  - Lary's own counters for its busiest ten seconds (also in perf.txt in the
    bench home, rewritten every ten seconds while it runs).

  Lary keeps running afterwards, the fake agents still working, so the window
  can be measured further:
    node --experimental-websocket measure.mjs base 8
    node --experimental-websocket measure.mjs no-shimmer 8 some.css

  Needs Node 22+ and Python 3.10+. Your own Lary folder is only read, and
  this shell's environment is left as it was.

.EXAMPLE
  scripts\bench\run.ps1 -Secs 60 -FakeSeconds 300
#>
param(
  [string]$Label = 'run',
  [int]$Secs = 60,
  [int]$FakeSeconds = 150,
  [string]$Exe = '',
  [string]$BenchHome = (Join-Path ([IO.Path]::GetTempPath()) 'lary-bench-home'),
  [int]$Port = 9337,
  [string[]]$Chats = @()
)
$here = $PSScriptRoot
if (-not $Exe) {
  $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path (Resolve-Path "$here\..\..") 'target' }
  $Exe = Join-Path $target 'debug\lary-desktop.exe'
}
if (-not (Test-Path $Exe)) { "No Lary at ${Exe}: build it first, or pass -Exe."; exit 1 }
$exePath = (Resolve-Path $Exe).Path
Get-Process lary-desktop -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exePath } | Stop-Process -Force -Confirm:$false
Start-Sleep 1

# The test Lary gets none of this shell's agent or Lary settings, and the
# shell gets its own back at the end.
$mine = @(Get-ChildItem env: | Where-Object { $_.Name -match '^(CLAUDE|ANTHROPIC|LARY|LARRIER|WEBVIEW2|FAKE)' } | ForEach-Object { $_.Name })
$names = @($mine + 'LARY_HOME' + 'LARY_PERF' + 'LARY_DEVTOOLS_PORT' + 'FAKE_SECONDS' | Select-Object -Unique)
$saved = @{}
foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n) }
try {
  $env:FAKE_SECONDS = "$FakeSeconds"
  python "$here\make_home.py" $BenchHome @Chats
  if ($LASTEXITCODE -ne 0) { exit 1 }
  foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $null) }
  $env:LARY_HOME = $BenchHome; $env:LARY_PERF = '1'; $env:LARY_DEVTOOLS_PORT = "$Port"
  # Through cmd, which sends Lary's output to files itself: Lary then holds
  # none of this script's own pipes, so the script's output can be captured.
  Start-Process cmd.exe -ArgumentList '/c', "`"`"$exePath`" 1>`"$BenchHome\out.log`" 2>`"$BenchHome\err.log`"`"" -WindowStyle Hidden
  Start-Sleep -Seconds 14
  # (The browser engine's helpers run from the same program; Lary started first.)
  $app = Get-Process lary-desktop -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exePath } | Sort-Object StartTime | Select-Object -First 1
  if (-not $app) { "Lary didn't start: see $BenchHome\err.log."; exit 1 }
  $w = Start-Job -ScriptBlock { param($p, $id, $n, $l) & powershell.exe -NoProfile -File $p -Id $id -Secs $n -Every 10 -Label $l } -ArgumentList "$here\watch.ps1", $app.Id, ($Secs + 15), $Label
  Push-Location $here
  node --experimental-websocket drive.mjs $Secs $Label
  Pop-Location
  Receive-Job $w -Wait | Select-Object -Last 1
  # Lary's own timings: the ten seconds with the most work in them.
  $txt = Get-Content "$BenchHome\err.log" -Raw
  $blocks = [regex]::Split($txt, '(?m)^perf \(last 10 s\).*$') | Where-Object { $_.Trim() }
  $best = $blocks | Sort-Object { ([regex]::Matches($_, '(?m)^\s+\S.*?\s+\d+\s+([\d.]+)\s+[\d.]+\s*$') | ForEach-Object { [double]$_.Groups[1].Value } | Measure-Object -Sum).Sum } -Descending | Select-Object -First 1
  "Lary's busiest 10 s (work, times, total ms, longest ms):"
  ($best -split "`n" | Where-Object { $_.Trim() } | Select-Object -First 14) -join "`n"
}
finally {
  foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $saved[$n]) }
}
