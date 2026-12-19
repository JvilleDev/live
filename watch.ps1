# Rebuild and relaunch Live (debug) whenever the sources change, shown as a panel.
#   .\watch.ps1 -Release   the optimised build, for streaming (slower to compile).
#   .\watch.ps1          R rebuilds, A switches app log / warnings, Ctrl+C stops and closes the app.
#
# The app runs from a copy (target\watch\live.exe), so it stays open while cargo builds and is
# only restarted after a successful build. A restart ends any stream in progress.
# The panel shows a summary. watch.log, next to this script, has the status, cargo's output and the
# app's latest output as plain text; it starts over on every build. Raw logs: target\watch\logs.
#
# This file must keep its UTF-8 BOM: Windows PowerShell reads it as ANSI without one.

param([switch]$Release)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:SHERPA_ONNX_LIB_DIR = & (Join-Path $PSScriptRoot 'scripts\setup-sherpa-runtime.ps1')

$profileDir = if ($Release) { 'release' } else { 'debug' }
$built = Join-Path $PSScriptRoot "target\$profileDir\live.exe"
$runDir = Join-Path $PSScriptRoot 'target\watch'
$run = Join-Path $runDir 'live.exe'
$logDir = Join-Path $runDir 'logs'
$buildLog = Join-Path $logDir 'build.log'
$buildOut = Join-Path $logDir 'build.out.log'
$appLog = Join-Path $logDir 'app.log'
$appErr = Join-Path $logDir 'app.err.log'
$runLog = Join-Path $PSScriptRoot 'watch.log'

$script:runLogText = ''
$script:app = $null
$script:appStarted = $null
$script:cargo = $null
$script:lastStamp = ''
$script:quit = $false
$script:rebuild = $false
$script:showWarnings = $false
$script:screen = @()
$script:size = ''

# What the panel reports about the last (or current) build.
$script:build = @{
    State = 'none'      # none | running | ok | failed
    Started = $null
    Seconds = 0
    Finished = $null
    Crate = ''
    Crates = 0
    Errors = @()
    Warnings = @()
    Note = ''
    Low = $false
}

function Get-SourceStamp {
    # A file being saved can be missing for an instant; report "unchanged" instead of stopping.
    try {
        $files = @(Get-ChildItem crates -Recurse -File -Include *.rs, *.toml, *.hlsl)
        $files += Get-Item Cargo.toml, rust-toolchain.toml
        $latest = ($files | Measure-Object -Property LastWriteTimeUtc -Maximum).Maximum
        $script:lastStamp = "$($files.Count)|$($latest.Ticks)"
    }
    catch { }
    $script:lastStamp
}

# Last lines of a log that another process is still writing, without colour codes.
function Read-LogTail([string]$path, [int]$count, [int]$bytes = 65536) {
    if ($count -le 0 -or -not (Test-Path -LiteralPath $path)) { return }
    try {
        $stream = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
        try {
            if ($stream.Length -gt $bytes) { [void]$stream.Seek(-$bytes, 'End') }
            $text = (New-Object IO.StreamReader($stream, [Text.Encoding]::UTF8)).ReadToEnd()
        }
        finally { $stream.Dispose() }
    }
    catch { return }
    $text -replace "$([char]27)\[[0-9;]*[A-Za-z]", '' -split "`r?`n" |
        Where-Object { $_.Trim() } | Select-Object -Last $count
}

# Errors and warnings of a cargo log, each with the source position that follows it.
function Get-Diagnostics([string]$path) {
    $errors = [ordered]@{}
    $warnings = [ordered]@{}
    $current = $null
    $summary = ''
    $lines = @()
    if (Test-Path -LiteralPath $path) { $lines = @(Get-Content -LiteralPath $path -Encoding UTF8) }
    foreach ($line in $lines) {
        if ($line -match '^(error|warning)(\[\w+\])?: (.+)$') {
            $kind = $Matches[1]
            $message = $Matches[3]
            $current = $null
            # Cargo's own totals are not diagnostics.
            if ($message -match 'generated \d+ warning|^build failed') { continue }
            if ($message -match '^could not compile') { $summary = $line; continue }
            $current = @{ Kind = $kind; Text = "$kind$($Matches[2]): $message"; At = '' }
        }
        elseif ($current -and $line -match '^\s*--> (.+)$') {
            $current.At = $Matches[1]
        }
        else { continue }
        $key = "$($current.Text)|$($current.At)"
        $list = if ($current.Kind -eq 'error') { $errors } else { $warnings }
        # The position arrives on a later line: replace the entry that did not have it yet.
        if ($current.At) { $list.Remove("$($current.Text)|") }
        $list[$key] = $current
    }
    if ($errors.Count -eq 0 -and $summary) { $errors[$summary] = @{ Kind = 'error'; Text = $summary; At = '' } }
    @{ Errors = @($errors.Values); Warnings = @($warnings.Values) }
}

function Format-Duration([TimeSpan]$span) {
    '{0:00}:{1:00}:{2:00}' -f [Math]::Floor($span.TotalHours), $span.Minutes, $span.Seconds
}

function New-Line([string]$text = '', [string]$color = 'Gray') {
    @{ Text = $text; Color = $color }
}

function New-Rule([string]$title, [int]$width) {
    $bar = [string][char]0x2500
    New-Line ("$bar$bar $title " + ($bar * [Math]::Max(0, $width - $title.Length - 4))) 'DarkCyan'
}

# One line of the app log: local time, level and message.
function Format-AppLine([string]$line) {
    $color = 'Gray'
    if ($line -match '^(\d{4}-\d\d-\d\dT[\d:.]+Z)\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+(.*)$') {
        $level = $Matches[2]
        $rest = $Matches[3]
        $time = ([DateTimeOffset]::Parse($Matches[1], [Globalization.CultureInfo]::InvariantCulture)).ToLocalTime().ToString('HH:mm:ss')
        $line = '{0}  {1,-5}  {2}' -f $time, $level, $rest
        if ($level -eq 'ERROR') { $color = 'Red' }
        elseif ($level -eq 'WARN') { $color = 'Yellow' }
        elseif ($level -ne 'INFO') { $color = 'DarkGray' }
    }
    New-Line " $line" $color
}

function Get-PanelLines([int]$width, [int]$height) {
    $b = $script:build
    $lines = New-Object System.Collections.ArrayList

    [void]$lines.Add((New-Line ' LIVE · watch' 'White'))
    [void]$lines.Add((New-Line))

    $dot = [char]0x25CF
    if ($script:app -and -not $script:app.HasExited) {
        $up = Format-Duration ((Get-Date) - $script:appStarted)
        [void]$lines.Add((New-Line " App          $dot en marcha · pid $($script:app.Id) · activa $up" 'Green'))
    }
    elseif ($script:app) {
        $code = $script:app.ExitCode
        $color = if ($code -eq 0) { 'DarkGray' } else { 'Red' }
        [void]$lines.Add((New-Line " App          $dot cerrada (código $code)" $color))
    }
    else {
        [void]$lines.Add((New-Line " App          $dot sin arrancar" 'DarkGray'))
    }

    if ($b.State -eq 'running') {
        $seconds = [int]((Get-Date) - $b.Started).TotalSeconds
        $what = if ($b.Crate) { "$($b.Crate) ($($b.Crates) crates)" } else { 'preparando' }
        $low = if ($b.Low) { ' · prioridad baja (Valorant)' } else { '' }
        [void]$lines.Add((New-Line " Compilación  $dot compilando $what · $seconds s$low" 'Cyan'))
    }
    elseif ($b.State -eq 'ok') {
        $color = if ($b.Warnings.Count) { 'Yellow' } else { 'Green' }
        [void]$lines.Add((New-Line " Compilación  $dot correcta en $($b.Seconds) s · $($b.Finished) · avisos: $($b.Warnings.Count)" $color))
    }
    elseif ($b.State -eq 'failed') {
        [void]$lines.Add((New-Line " Compilación  $dot FALLÓ · $($b.Finished) · errores: $($b.Errors.Count) · avisos: $($b.Warnings.Count)" 'Red'))
    }
    if ($b.Note) { [void]$lines.Add((New-Line "              $($b.Note)" 'Red')) }
    [void]$lines.Add((New-Line))

    # Footer: blank line, keys, log folder.
    $room = $height - $lines.Count - 3

    $problems = @()
    $title = ''
    if ($b.State -eq 'failed') { $problems = $b.Errors; $title = 'Errores' }
    elseif ($script:showWarnings) { $problems = $b.Warnings; $title = 'Avisos' }

    if ($title) {
        [void]$lines.Add((New-Rule $title $width))
        $fit = [Math]::Max(1, [Math]::Floor(($room - 2) / 2))
        foreach ($p in ($problems | Select-Object -First $fit)) {
            $color = if ($p.Kind -eq 'error') { 'Red' } else { 'Yellow' }
            [void]$lines.Add((New-Line " $($p.Text)" $color))
            if ($p.At) { [void]$lines.Add((New-Line "   $($p.At)" 'DarkGray')) }
        }
        if ($problems.Count -gt $fit) {
            [void]$lines.Add((New-Line " ... y $($problems.Count - $fit) más en watch.log" 'DarkGray'))
        }
        elseif ($problems.Count -eq 0) {
            # A failure cargo did not report as a diagnostic: show what it said last.
            $tail = @(Read-LogTail $buildLog ($room - 1))
            if ($b.State -ne 'failed') { $tail = @(' ninguno') }
            foreach ($t in $tail) { [void]$lines.Add((New-Line " $t")) }
        }
    }
    else {
        $stderr = @(Read-LogTail $appErr ([Math]::Min(8, [Math]::Floor($room / 2))))
        $count = $room - 1
        if ($stderr.Count) { $count -= $stderr.Count + 1 }
        [void]$lines.Add((New-Rule 'Log de la app' $width))
        foreach ($t in @(Read-LogTail $appLog $count)) { [void]$lines.Add((Format-AppLine $t)) }
        if ($stderr.Count) {
            [void]$lines.Add((New-Rule 'stderr' $width))
            foreach ($t in $stderr) { [void]$lines.Add((New-Line " $t" 'Red')) }
        }
    }

    while ($lines.Count -lt $height - 3) { [void]$lines.Add((New-Line)) }
    [void]$lines.Add((New-Line))
    $other = if ($script:showWarnings) { 'log de la app' } else { 'avisos' }
    [void]$lines.Add((New-Line " [R] recompilar   [A] $other   [Ctrl+C] salir" 'White'))
    [void]$lines.Add((New-Line " Log: $runLog" 'DarkGray'))
    $lines | Select-Object -First $height
}

# Rewrite watch.log when something in it changed. No running clocks, so it stays still when idle.
function Save-RunLog {
    $b = $script:build
    $app = 'sin arrancar'
    if ($script:app -and -not $script:app.HasExited) {
        $app = "en marcha, pid $($script:app.Id), desde $($script:appStarted.ToString('HH:mm:ss'))"
    }
    elseif ($script:app) { $app = "cerrada, código $($script:app.ExitCode)" }
    $state = @{ none = 'sin empezar'; running = 'en curso'; ok = 'correcta'; failed = 'FALLÓ' }[$b.State]
    $started = if ($b.Started) { $b.Started.ToString('yyyy-MM-dd HH:mm:ss') } else { '-' }

    $text = @(
        "compilación: $state ($profileDir), iniciada $started, terminada $($b.Finished)"
        "app: $app"
        if ($b.Note) { "nota: $($b.Note)" }
        ''
        '== cargo =='
        Read-LogTail $buildLog 20000 4194304
        ''
        '== app (últimas líneas; completo en target\watch\logs\app.log) =='
        Read-LogTail $appLog 1000 262144
        ''
        '== app stderr =='
        Read-LogTail $appErr 300
    ) -join "`r`n"

    if ($text -ceq $script:runLogText) { return }
    # Someone may be holding the file open; the next pass tries again.
    try {
        [IO.File]::WriteAllText($runLog, "$text`r`n", (New-Object Text.UTF8Encoding $false))
        $script:runLogText = $text
    }
    catch { }
}

# Rewrite only the lines that changed, so the panel does not flicker or scroll.
function Show-Panel {
    Save-RunLog
    $width = 100
    $height = 30
    try {
        $width = [Console]::WindowWidth - 1
        $height = [Console]::WindowHeight - 1
    }
    catch { }
    $width = [Math]::Max(20, $width)
    $height = [Math]::Max(10, $height)
    if ("$width x $height" -ne $script:size) {
        $script:size = "$width x $height"
        $script:screen = @()
        try { Clear-Host } catch { }
    }
    $lines = @(Get-PanelLines $width $height)
    $screen = New-Object string[] $lines.Count
    for ($i = 0; $i -lt $lines.Count; $i++) {
        # Tabs, control characters and surrogate pairs would break the column count.
        $text = $lines[$i].Text -replace '\t', '    ' -replace '[\x00-\x1F\x7F]', '' -replace '[\uD800-\uDBFF][\uDC00-\uDFFF]', '?'
        if ($text.Length -gt $width) { $text = $text.Substring(0, $width - 1) + [char]0x2026 }
        $text = $text.PadRight($width)
        $screen[$i] = "$($lines[$i].Color)|$text"
        if ($i -lt $script:screen.Count -and $script:screen[$i] -ceq $screen[$i]) { continue }
        try { [Console]::SetCursorPosition(0, $i) } catch { }
        Write-Host $text -ForegroundColor $lines[$i].Color -NoNewline
    }
    $script:screen = $screen
}

# Ctrl+C is read as a key: as a signal it would kill the app before it saves its layout.
function Read-Keys {
    try {
        while ([Console]::KeyAvailable) {
            $key = [Console]::ReadKey($true)
            if ($key.Key -eq 'C' -and ($key.Modifiers -band [ConsoleModifiers]::Control)) { $script:quit = $true }
            elseif ($key.Key -eq 'R') { $script:rebuild = $true }
            elseif ($key.Key -eq 'A') { $script:showWarnings = -not $script:showWarnings }
        }
    }
    catch { }
}

function Stop-App {
    if ($script:app -and -not $script:app.HasExited) {
        # Ask politely first so the workspace layout is saved.
        [void]$script:app.CloseMainWindow()
        if (-not $script:app.WaitForExit(4000)) { $script:app.Kill(); $script:app.WaitForExit() }
    }
    $script:app = $null
}

function Stop-Build {
    if ($script:cargo -and -not $script:cargo.HasExited) {
        # /T also ends the rustc processes cargo started.
        try { & taskkill.exe /PID $script:cargo.Id /T /F | Out-Null } catch { }
    }
    $script:cargo = $null
}

function Start-App {
    # Windows can keep the old image locked for a moment after the process exits.
    for ($try = 1; ; $try++) {
        try { Copy-Item $built $run -Force; break }
        catch {
            if ($try -ge 40) {
                $script:build.Note = "No se puede reemplazar $run (¿hay otra copia abierta?)"
                return
            }
            Start-Sleep -Milliseconds 250
        }
    }
    # The virtual camera, which Live looks for next to itself.
    Copy-Item (Join-Path (Split-Path $built) 'live_vcam.dll') $runDir -Force -ErrorAction SilentlyContinue
    # The debug build is a console program: without -NoNewWindow it opens its own terminal.
    try {
        $script:app = Start-Process $run -PassThru -NoNewWindow -RedirectStandardOutput $appLog -RedirectStandardError $appErr
        # Without holding the handle, Windows PowerShell loses the exit code.
        $null = $script:app.Handle
        $script:appStarted = Get-Date
    }
    catch { $script:build.Note = "No se pudo arrancar la app: $($_.Exception.Message)" }
}

function Update-App {
    $b = $script:build
    $b.State = 'running'
    $b.Started = Get-Date
    $b.Crate = ''
    $b.Crates = 0
    $b.Errors = @()
    $b.Warnings = @()
    $b.Note = ''
    $b.Finished = $null

    $exe = @(Get-Command cargo -CommandType Application)[0].Source
    $arguments = @('build', '-p', 'live-app', '-p', 'live-vcam', '--color', 'never')
    if ($Release) { $arguments += '--release' }
    # While Valorant is open, compile at low priority so the game comes first. Processes inherit it
    # from their parent, so it is set here before cargo starts and put back right after: the app is
    # launched from this script too and must run at the normal one.
    $b.Low = [bool](Get-Process 'VALORANT-Win64-Shipping' -ErrorAction SilentlyContinue)
    $self = [Diagnostics.Process]::GetCurrentProcess()
    $priority = $self.PriorityClass
    try {
        if ($b.Low) { $self.PriorityClass = 'Idle' }
        $script:cargo = Start-Process $exe -ArgumentList $arguments `
            -PassThru -NoNewWindow -RedirectStandardOutput $buildOut -RedirectStandardError $buildLog
    }
    finally { $self.PriorityClass = $priority }
    $null = $script:cargo.Handle

    while (-not $script:cargo.HasExited) {
        Read-Keys
        if ($script:quit) { Stop-Build; return }
        $compiling = @(Read-LogTail $buildLog 200 | Where-Object { $_ -match '^\s+Compiling (\S+)' })
        if ($compiling.Count) {
            $null = $compiling[-1] -match '^\s+Compiling (\S+)'
            $b.Crate = $Matches[1]
            $b.Crates = @(Select-String -LiteralPath $buildLog -Pattern '^\s+Compiling ').Count
        }
        Show-Panel
        Start-Sleep -Milliseconds 200
    }
    $script:cargo.WaitForExit()
    $code = $script:cargo.ExitCode
    $script:cargo = $null

    $found = Get-Diagnostics $buildLog
    $b.Errors = $found.Errors
    $b.Warnings = $found.Warnings
    $b.Seconds = [int]((Get-Date) - $b.Started).TotalSeconds
    $b.Finished = (Get-Date).ToString('HH:mm:ss')
    if ($code -ne 0) {
        $b.State = 'failed'
        if ($script:app -and -not $script:app.HasExited) { $b.Note = 'Sigue abierta la versión anterior.' }
        return
    }
    $b.State = 'ok'
    Stop-App
    Start-App
}

try {
    New-Item -ItemType Directory -Force $logDir | Out-Null
    # Logs of an earlier session would look like this one's.
    Remove-Item $buildLog, $appLog, $appErr -Force -ErrorAction SilentlyContinue
    try { [Console]::TreatControlCAsInput = $true } catch { }
    try { [Console]::CursorVisible = $false } catch { }

    $stamp = Get-SourceStamp
    Update-App
    while (-not $script:quit) {
        Show-Panel
        Start-Sleep -Milliseconds 500
        Read-Keys
        if ($script:quit) { break }
        $new = Get-SourceStamp
        if ($new -eq $stamp -and -not $script:rebuild) { continue }
        # Wait until the files stop changing (editors often write several in a row).
        do { $stamp = $new; Start-Sleep -Milliseconds 400; $new = Get-SourceStamp } while ($new -ne $stamp)
        $script:rebuild = $false
        Update-App
    }
}
finally {
    Stop-Build
    # Keep the app's last words (written while closing) in watch.log.
    $closing = $script:app
    Stop-App
    $script:app = $closing
    try { Save-RunLog } catch { }
    try { [Console]::TreatControlCAsInput = $false } catch { }
    try { [Console]::CursorVisible = $true } catch { }
    try { [Console]::SetCursorPosition(0, $script:screen.Count) } catch { }
    Write-Host ''
}
