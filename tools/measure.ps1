# Measures the daemon and the window of a release build made with `--features selftest`, on a hidden desktop
# (nothing appears on screen, no focus is taken, the real clipboard and the real data folder are never touched).
#
#   .\tools\measure.ps1 [-Exe target\st\release\Copyra.exe] [-Runs 20]
#
# - private bytes and CPU time of the idle daemon (200 items, 20 of them pictures) after 60 s
# - private bytes after a generated 4K picture is recorded (peak, and 10 s later)
# - open time: the daemon starts the window; the window reports, in milliseconds after that moment, its first
#   painted frame ("paint") and the first frame that had the focus ("focus"; a hidden desktop never gives one)
# - no process other than the daemon when the window is closed

param([string]$Exe = 'target\st\release\Copyra.exe', [int]$Runs = 20, [int]$Idle = 60)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = (Resolve-Path (Join-Path $project $Exe)).Path
$work = Join-Path ([IO.Path]::GetTempPath()) ("copyra-measure-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
$data = Join-Path $work 'data'
New-Item -ItemType Directory -Force $data | Out-Null
$timing = Join-Path $work 'timing.txt'
$env:COPYRA_DATA_DIR = $data
$env:COPYRA_TIMING = $timing
$env:COPYRA_LANG = 'en'

function Stat($pid_) {
    $p = Get-Process -Id $pid_
    [pscustomobject]@{ Private = [math]::Round($p.PrivateMemorySize64 / 1MB, 1); Working = [math]::Round($p.WorkingSet64 / 1MB, 1); Cpu = $p.TotalProcessorTime.TotalMilliseconds }
}

& $exe --make-store 200 20 | Out-Null
$helper = Start-Process -FilePath $exe -ArgumentList '--on-desktop', 'copyra-measure', '--background' -PassThru -WindowStyle Hidden
$daemon = $null
for ($i = 0; $i -lt 50 -and -not $daemon; $i++) {
    Start-Sleep -Milliseconds 200
    $daemon = Get-CimInstance Win32_Process -Filter "ParentProcessId = $($helper.Id)" | Select-Object -First 1
}
if (-not $daemon) { throw 'the daemon did not start' }
$dpid = $daemon.ProcessId
"daemon pid $dpid (helper $($helper.Id))"
try {
    Start-Sleep -Seconds 3
    $a = Stat $dpid
    Start-Sleep -Seconds $Idle
    $b = Stat $dpid
    "idle after 60 s: private $($b.Private) MB, working set $($b.Working) MB, CPU growth over the minute $([math]::Round($b.Cpu - $a.Cpu)) ms (was $($a.Private) MB at 3 s)"

    & $exe --ipc selftest_image 3840 2160 | Out-Null
    $peak = 0
    for ($s = 1; $s -le 12; $s++) {
        Start-Sleep -Seconds 1
        $m = (Stat $dpid).Private
        if ($m -gt $peak) { $peak = $m }
        if ($s -eq 10) { $after10 = $m }
    }
    "4K picture: peak private $peak MB, 10 s later $after10 MB"

    $paint = @(); $focus = @()
    for ($i = 0; $i -lt $Runs; $i++) {
        Remove-Item $timing -ErrorAction SilentlyContinue
        & $exe --ipc show | Out-Null
        for ($w = 0; $w -lt 100; $w++) {
            Start-Sleep -Milliseconds 50
            if ((Test-Path $timing) -and ((Get-Content $timing -Raw) -match 'paint')) { break }
        }
        Start-Sleep -Milliseconds 400
        $lines = Get-Content $timing
        $paint += [int](($lines | Where-Object { $_ -like 'paint *' } | Select-Object -First 1) -split ' ')[1]
        $f = $lines | Where-Object { $_ -like 'focus *' } | Select-Object -First 1
        if ($f) { $focus += [int]($f -split ' ')[1] }
        & $exe --ipc toggle | Out-Null
        for ($w = 0; $w -lt 60; $w++) {
            Start-Sleep -Milliseconds 100
            if (-not (Get-CimInstance Win32_Process -Filter "ParentProcessId = $dpid" | Where-Object { $_.CommandLine -like '*--window*' })) { break }
        }
    }
    "phases of the last run (ms after the daemon started the window): " + ($lines -join ', ')
    function Pct($v, $p) { $s = $v | Sort-Object; $s[[math]::Min($s.Count - 1, [math]::Ceiling($p / 100 * $s.Count) - 1)] }
    "open time to first painted frame ($($paint.Count) runs): median $(Pct $paint 50) ms, p95 $(Pct $paint 95) ms, min $(($paint | Measure-Object -Minimum).Minimum), max $(($paint | Measure-Object -Maximum).Maximum); all: $($paint -join ',')"
    if ($focus.Count) { "first focused frame ($($focus.Count) runs): median $(Pct $focus 50) ms, p95 $(Pct $focus 95) ms" } else { 'no focused frame was reported (a hidden desktop never gives the focus)' }
    $left = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $dpid")
    "processes below the daemon with the window closed: $($left.Count)"
    $c = Stat $dpid
    "daemon at the end: private $($c.Private) MB, 200+ items"
}
finally {
    & $exe --ipc quit | Out-Null
    Start-Sleep -Seconds 1
    if (Get-Process -Id $dpid -ErrorAction SilentlyContinue) { Stop-Process -Id $dpid -Force }
    if (Get-Process -Id $helper.Id -ErrorAction SilentlyContinue) { Stop-Process -Id $helper.Id -Force }
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
