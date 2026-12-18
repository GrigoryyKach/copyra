# Runs the clipboard self-test (cargo build --features selftest) inside Windows Sandbox, a throwaway VM with its
# own clipboard (ClipboardRedirection is disabled), so the real clipboard of the person running this is never touched.
# Windows refuses to create a private window station for some user tokens (error 5), so the VM is the isolation there.
#
#   .\tools\run-selftest-sandbox.ps1 [-Exe target\debug\Copyra.exe]

param([string]$Exe = 'target\debug\Copyra.exe', [int]$TimeoutMinutes = 6)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exePath = Join-Path $project $Exe
if (-not (Test-Path $exePath)) { throw "$exePath is missing: cargo build --features selftest first." }
if (-not (Get-Command WindowsSandbox.exe -ErrorAction SilentlyContinue)) { throw 'Windows Sandbox is not enabled.' }
if (Get-Process WindowsSandbox, WindowsSandboxClient -ErrorAction SilentlyContinue) { throw 'A Windows Sandbox is already running. Close it first.' }

$work = Join-Path $project 'target\selftest-sandbox'
$build = Join-Path $work 'build'
$results = Join-Path $work 'results'
Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $build, $results | Out-Null
Copy-Item $exePath (Join-Path $build 'Copyra.exe')

$cfg = @"
<Configuration>
  <VGpu>Disable</VGpu>
  <Networking>Disable</Networking>
  <AudioInput>Disable</AudioInput>
  <VideoInput>Disable</VideoInput>
  <PrinterRedirection>Disable</PrinterRedirection>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <MemoryInMB>4096</MemoryInMB>
  <MappedFolders>
    <MappedFolder><HostFolder>$build</HostFolder><SandboxFolder>C:\build</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$results</HostFolder><SandboxFolder>C:\results</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
  <LogonCommand>
    <Command>cmd.exe /c "set COPYRA_SELFTEST_SANDBOX=1&amp;&amp; C:\build\Copyra.exe --selftest > C:\results\selftest.txt 2>&amp;1 &amp; echo %ERRORLEVEL% > C:\results\done.flag"</Command>
  </LogonCommand>
</Configuration>
"@
$wsb = Join-Path $work 'selftest.wsb'
Set-Content -Path $wsb -Value $cfg -Encoding utf8

Write-Host 'Starting Windows Sandbox...'
$p = Start-Process WindowsSandbox.exe -ArgumentList "`"$wsb`"" -PassThru
$flag = Join-Path $results 'done.flag'
$deadline = (Get-Date).AddMinutes($TimeoutMinutes)
while (-not (Test-Path $flag)) {
    if ((Get-Date) -gt $deadline) { Write-Warning 'Timed out waiting for the Sandbox.'; break }
    Start-Sleep -Seconds 3
}
Get-Process WindowsSandbox, WindowsSandboxClient, WindowsSandboxRemoteSession -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
if (Test-Path (Join-Path $results 'selftest.txt')) { Get-Content (Join-Path $results 'selftest.txt') } else { Write-Host 'No output was written.' }
