# Installs Offrecord for Windows on a throwaway machine (the release dry run)
# and checks that its own ffmpeg came along, that it runs, and that Offrecord
# can be installed again, as an update does, while ffmpeg is running.
#
# Usage: scripts/check-windows-install.ps1 <Offrecord_<version>_x64-setup.exe>
param([Parameter(Mandatory = $true)][string] $Setup)

$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This installs and removes Offrecord: run it in CI only.' }
$dir = Join-Path $env:LOCALAPPDATA 'Offrecord'

function Install {
    # Silent, as `winget` or an administrator would.
    $process = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "The installer ended with $($process.ExitCode)." }
}

Install
$expected = 'offrecord-desktop.exe', 'offrecord-host.exe', 'offrecord-mcp.exe', 'ffmpeg.exe',
    'ffprobe.exe', 'licenses\ffmpeg.txt'
foreach ($file in $expected) {
    if (-not (Test-Path (Join-Path $dir $file))) { throw "$file was not installed." }
}
# No other ffmpeg, and none of the developer tools' DLLs, on PATH.
$env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
foreach ($name in 'ffmpeg', 'ffprobe') {
    $version = & (Join-Path $dir "$name.exe") -hide_banner -version
    if ($LASTEXITCODE -ne 0) { throw "$name does not run." }
    $version[0]
}

# A minute of work that outlives the app, as a conversion may.
$busy = Start-Process (Join-Path $dir 'ffmpeg.exe') -PassThru -WindowStyle Hidden -ArgumentList `
    '-hide_banner -loglevel error -re -f lavfi -i testsrc=duration=60 -c:v mjpeg -f null -'
Start-Sleep -Seconds 1
if ($busy.HasExited) { throw 'ffmpeg was meant to be running.' }
Install
if ($busy.HasExited) { throw 'The update ended a running ffmpeg.' }
if (-not (Test-Path (Join-Path $dir 'ffmpeg.exe'))) { throw 'The update lost ffmpeg.exe.' }
& (Join-Path $dir 'ffmpeg.exe') -hide_banner -version | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'ffmpeg does not run after the update.' }
Stop-Process -Id $busy.Id
$busy.WaitForExit()

Install
$left = Get-ChildItem $dir -Filter '*.old'
if ($left) { throw "Left behind: $($left.Name)" }
Write-Output 'Installed, updated while ffmpeg was running, and cleaned up.'
