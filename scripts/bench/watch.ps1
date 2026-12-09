param([int]$Id, [int]$Secs = 60, [int]$Every = 5, [string]$Label = '')
# Samples a running Lary (process $Id) every few seconds: its own process
# (memory, processor, bytes written to disk) and its window's WebView2
# processes. Memory is what each holds in RAM for itself (its private working
# set, Task Manager's "Memory"); the summary adds what it has committed,
# which for the window's graphics process is several times what's in RAM.
# Ends with one summary line.
$app = Get-Process -Id $Id -ErrorAction SilentlyContinue
if (-not $app) { 'no such process'; exit 1 }
function Tree {
  $procs = Get-CimInstance Win32_Process
  $t = @($app.Id)
  do { $n = $t.Count; $t = @($t + ($procs | Where-Object { $t -contains $_.ParentProcessId -and $t -notcontains $_.ProcessId } | ForEach-Object { $_.ProcessId })) | Select-Object -Unique } while ($t.Count -ne $n)
  $t
}
function Snap {
  $o = @{ ownCpu = 0; ownMem = 0; ownCommit = 0; webCpu = 0; webMem = 0; webCommit = 0; io = 0 }
  $tree = Tree
  $ram = @{}
  Get-CimInstance Win32_PerfRawData_PerfProc_Process | Where-Object { $tree -contains $_.IDProcess } | ForEach-Object { $ram[[int]$_.IDProcess] = $_.WorkingSetPrivate / 1MB }
  foreach ($p in $tree) {
    $q = Get-Process -Id $p -ErrorAction SilentlyContinue
    if (-not $q) { continue }
    if ($p -eq $app.Id) { $o.ownCpu = $q.TotalProcessorTime.TotalMilliseconds; $o.ownMem = $ram[[int]$p]; $o.ownCommit = $q.PrivateMemorySize64 / 1MB; $o.io = (Get-CimInstance Win32_Process -Filter "ProcessId=$p").WriteTransferCount / 1MB }
    elseif ($q.ProcessName -like 'msedgewebview2*') { $o.webCpu += $q.TotalProcessorTime.TotalMilliseconds; $o.webMem += $ram[[int]$p]; $o.webCommit += $q.PrivateMemorySize64 / 1MB }
  }
  $o
}
$a = Snap; $first = $a; $w = [Diagnostics.Stopwatch]::StartNew(); $peak = 0; $webPeak = 0; $last = $w.Elapsed.TotalMilliseconds
"{0,5} {1,9} {2,8} {3,9} {4,8} {5,10}" -f 's', 'lary MB', 'lary %', 'web MB', 'web %', 'disk MB/s'
while ($w.Elapsed.TotalSeconds -lt $Secs) {
  Start-Sleep -Seconds $Every
  $b = Snap; $now = $w.Elapsed.TotalMilliseconds; $dt = $now - $last; $last = $now
  if ($b.ownMem -gt $peak) { $peak = $b.ownMem }
  if ($b.webMem -gt $webPeak) { $webPeak = $b.webMem }
  "{0,5:N0} {1,9:N0} {2,8:N0} {3,9:N0} {4,8:N0} {5,10:N1}" -f $w.Elapsed.TotalSeconds, $b.ownMem, (($b.ownCpu - $a.ownCpu) * 100 / $dt), $b.webMem, (($b.webCpu - $a.webCpu) * 100 / $dt), (($b.io - $a.io) * 1000 / $dt)
  $a = $b
}
$ms = $w.Elapsed.TotalMilliseconds
"{0} SUMMARY lary: cpu {1:N0}% of a core, in RAM {2:N0} -> {3:N0} MB (peak {4:N0}, committed {5:N0}), wrote {6:N0} MB to disk; window: cpu {7:N0}%, in RAM {8:N0} MB (peak {9:N0}, committed {10:N0})" -f $Label, (($a.ownCpu - $first.ownCpu) * 100 / $ms), $first.ownMem, $a.ownMem, $peak, $a.ownCommit, ($a.io - $first.io), (($a.webCpu - $first.webCpu) * 100 / $ms), $a.webMem, $webPeak, $a.webCommit
