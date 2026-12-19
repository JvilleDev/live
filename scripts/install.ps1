# Build Live (release) for this PC and install it over the installed copy.
#   .\scripts\install.ps1            build, then replace %LOCALAPPDATA%\Programs\Live\live.exe
#   .\scripts\install.ps1 -Restart   also start the new version afterwards
#   .\scripts\install.ps1 -Low       compile at low priority even if Valorant is closed
#
# While Valorant is open the build runs at Idle priority and with 3 jobs so the game comes first.
# The installed copy is only touched after a successful build. If Live is running from the install
# folder it is NOT closed (that would end a stream): Windows lets the running file be renamed, so
# the new version simply starts the next time Live is opened (or now, with -Restart).
# The previous exe is kept as live-<date>.exe.bak; only the newest 3 backups are kept.
# Keep this file ASCII-only: Windows PowerShell reads it as ANSI without a BOM.

param([switch]$Restart, [switch]$Low)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Live'
$installed = Join-Path $installDir 'live.exe'
$built = Join-Path $root 'target\release\live.exe'

if (-not (Test-Path -LiteralPath $installDir)) {
    throw "Live is not installed at $installDir. Install it once with the setup from GitHub Releases."
}

$env:SHERPA_ONNX_LIB_DIR = & (Join-Path $PSScriptRoot 'setup-sherpa-runtime.ps1')
$cargo = @(Get-Command cargo -CommandType Application)[0].Source

$game = [bool](Get-Process 'VALORANT-Win64-Shipping' -ErrorAction SilentlyContinue)
$low = $game -or $Low
$arguments = @('build', '-p', 'live-app', '-p', 'live-vcam', '--release')
if ($low) { $arguments += @('--jobs', '3') }
Write-Host ("Building release{0}..." -f $(if ($game) { ' at low priority (Valorant is open)' } elseif ($low) { ' at low priority' } else { '' }))

# Child processes inherit the priority of their parent, so it is lowered here before cargo starts
# and put back right after: the app is launched from this script and must run at the normal one.
$self = [Diagnostics.Process]::GetCurrentProcess()
$priority = $self.PriorityClass
$started = Get-Date
try {
    if ($low) { $self.PriorityClass = 'Idle' }
    $build = Start-Process $cargo -ArgumentList $arguments -PassThru -NoNewWindow
    $null = $build.Handle
}
finally { $self.PriorityClass = $priority }
$build.WaitForExit()
if ($build.ExitCode -ne 0) { throw "The build failed (exit code $($build.ExitCode)). Nothing was installed." }
if (-not (Test-Path -LiteralPath $built) -or (Get-Item -LiteralPath $built).LastWriteTime -lt $started) {
    throw "cargo finished but $built was not updated. Nothing was installed."
}
Write-Host ("Built in {0:N0} s." -f ((Get-Date) - $started).TotalSeconds)

# Keep the old exe, then put the new one in its place.
if (Test-Path -LiteralPath $installed) {
    $backup = Join-Path $installDir ('live-{0}.exe.bak' -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
    Move-Item -LiteralPath $installed -Destination $backup
}
try { Copy-Item -LiteralPath $built -Destination $installed }
catch {
    if ($backup -and -not (Test-Path -LiteralPath $installed)) { Move-Item -LiteralPath $backup -Destination $installed }
    throw
}
# The virtual camera. Apps load a copy of it, so this file is free to replace.
Copy-Item -LiteralPath (Join-Path $root 'target\release\live_vcam.dll') -Destination $installDir -Force
Get-ChildItem -LiteralPath $installDir -Filter 'live-*.exe.bak' | Sort-Object LastWriteTime -Descending |
    Select-Object -Skip 3 | Remove-Item -Force

$running = @(Get-Process live -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $installed -or $_.Path -eq $backup })
if ($Restart) {
    if ($running.Count) {
        Write-Host 'Closing the running Live (a stream in progress ends)...'
        $running | ForEach-Object { $_.CloseMainWindow() | Out-Null }
        $running | Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
        $running | Where-Object { -not $_.HasExited } | Stop-Process -Force
    }
    Start-Process -FilePath $installed
    Write-Host 'Installed and started.'
}
elseif ($running.Count) { Write-Host 'Installed. The Live that is open keeps running; close and reopen it to use the new version.' }
else { Write-Host 'Installed. Open Live to use the new version.' }
