# Installs Offrecord for Windows on a throwaway machine (the release workflow)
# and checks that its own ffmpeg came along and runs, that the app finds it,
# and that Offrecord can be installed again, as an update does, while both are
# running.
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

# The app says in its log which ffmpeg it found. A folder of its own, and no
# helpers registered with browsers.
$env:OFFRECORD_HOME = Join-Path $env:RUNNER_TEMP 'offrecord-home'
$env:OFFRECORD_SKIP_HELPER_INSTALL = '1'
$app = Start-Process (Join-Path $dir 'offrecord-desktop.exe') -PassThru -ArgumentList '--background'
$log = Join-Path $env:OFFRECORD_HOME 'logs\app.log'
$found = $null
for ($i = 0; $i -lt 60 -and -not $found; $i++) {
    Start-Sleep -Seconds 1
    if (Test-Path $log) { $found = Select-String -Path $log -Pattern 'ffmpeg: (.+)$' }
}
if (-not $found) { throw "The app didn't say which ffmpeg it found: $(Get-Content $log -ErrorAction Ignore)" }
$path = $found.Matches[0].Groups[1].Value.Trim()
if ($path -ne (Join-Path $dir 'ffmpeg.exe')) { throw "The app uses another ffmpeg: $path" }
Write-Output "The app uses $path"

# A minute of work that outlives the app, as a conversion may.
$busy = Start-Process (Join-Path $dir 'ffmpeg.exe') -PassThru -WindowStyle Hidden -ArgumentList `
    '-hide_banner -loglevel error -re -f lavfi -i testsrc=duration=60 -c:v mjpeg -f null -'
Start-Sleep -Seconds 1
if ($busy.HasExited) { throw 'ffmpeg was meant to be running.' }
Install
if (-not $app.HasExited) { throw 'The update left the old version running.' }
if ($busy.HasExited) { throw 'The update ended a running ffmpeg.' }
if (-not (Test-Path (Join-Path $dir 'ffmpeg.exe'))) { throw 'The update lost ffmpeg.exe.' }
& (Join-Path $dir 'ffmpeg.exe') -hide_banner -version | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'ffmpeg does not run after the update.' }
Stop-Process -Id $busy.Id
$busy.WaitForExit()

Install
$left = Get-ChildItem $dir -Filter '*.old'
if ($left) { throw "Left behind: $($left.Name)" }
Write-Output 'Installed, updated while Offrecord and ffmpeg were running, and cleaned up.'
