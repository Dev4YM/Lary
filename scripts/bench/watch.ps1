param([int]$Id, [int]$Secs = 60, [int]$Every = 5, [string]$Label = '')
# Samples a running Lary (process $Id) every few seconds: its own process
# (memory, processor, bytes written to disk) and its window's WebView2
# processes. Ends with one summary line.
$app = Get-Process -Id $Id -ErrorAction SilentlyContinue
if (-not $app) { 'no such process'; exit 1 }
function Tree {
  $procs = Get-CimInstance Win32_Process
  $t = @($app.Id)
  do { $n = $t.Count; $t = @($t + ($procs | Where-Object { $t -contains $_.ParentProcessId -and $t -notcontains $_.ProcessId } | ForEach-Object { $_.ProcessId })) | Select-Object -Unique } while ($t.Count -ne $n)
  $t
}
function Snap {
  $o = @{ ownCpu = 0; ownMem = 0; webCpu = 0; webMem = 0; io = 0 }
  foreach ($p in (Tree)) {
    $q = Get-Process -Id $p -ErrorAction SilentlyContinue
    if (-not $q) { continue }
    if ($p -eq $app.Id) { $o.ownCpu = $q.TotalProcessorTime.TotalMilliseconds; $o.ownMem = $q.PrivateMemorySize64 / 1MB; $o.io = (Get-CimInstance Win32_Process -Filter "ProcessId=$p").WriteTransferCount / 1MB }
    elseif ($q.ProcessName -like 'msedgewebview2*') { $o.webCpu += $q.TotalProcessorTime.TotalMilliseconds; $o.webMem += $q.PrivateMemorySize64 / 1MB }
  }
  $o
}
$a = Snap; $first = $a; $w = [Diagnostics.Stopwatch]::StartNew(); $peak = 0
"{0,5} {1,9} {2,8} {3,9} {4,8} {5,10}" -f 's', 'lary MB', 'lary %', 'web MB', 'web %', 'disk MB/s'
while ($w.Elapsed.TotalSeconds -lt $Secs) {
  Start-Sleep -Seconds $Every
  $b = Snap; $dt = $Every * 1000.0
  if ($b.ownMem -gt $peak) { $peak = $b.ownMem }
  "{0,5:N0} {1,9:N0} {2,8:N0} {3,9:N0} {4,8:N0} {5,10:N1}" -f $w.Elapsed.TotalSeconds, $b.ownMem, (($b.ownCpu - $a.ownCpu) * 100 / $dt), $b.webMem, (($b.webCpu - $a.webCpu) * 100 / $dt), (($b.io - $a.io) / $Every)
  $a = $b
}
$ms = $w.Elapsed.TotalMilliseconds
"{0} SUMMARY lary: cpu {1:N0}% of a core, memory {2:N0} -> {3:N0} MB (peak {4:N0}), wrote {5:N0} MB to disk; window: cpu {6:N0}%, memory {7:N0} MB" -f $Label, (($a.ownCpu - $first.ownCpu) * 100 / $ms), $first.ownMem, $a.ownMem, $peak, ($a.io - $first.io), (($a.webCpu - $first.webCpu) * 100 / $ms), $a.webMem
