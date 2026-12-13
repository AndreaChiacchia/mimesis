<#
.SYNOPSIS
    Mimesis launcher: pick a profile (a set of LARP_ switches) at each start, then play.

.DESCRIPTION
    Started by mimesis.cmd in the Larp folder. It starts the game exactly as
    bin\launch.ps1 does (game-dir.txt, options.ini, cache\, data\, logs\play.log),
    plus the switches of the profile you pick. bin\launch.ps1, series-x.cmd and
    series-s.cmd are not changed and still work as before.

    Press Enter at a question to keep the answer you gave last time (kept in
    data\redlarp-last.txt, the name RedLarp gave it, so an earlier choice carries over).

.EXAMPLE
    mimesis.cmd
    mimesis.cmd -Profile 1 -SeriesS
    mimesis.cmd -Profile 2 -WorldMenu -DryRun
#>
[CmdletBinding()]
param(
    [ValidateRange(0, 7)]
    [Alias('Profile')]
    [int]$Pick = 0,
    [switch]$SeriesS,
    [switch]$SeriesX,
    [switch]$WorldMenu,
    [switch]$Intro,
    [ValidateSet('', 'auto', 'portable', 'znver5')]
    [string]$Exe = '',
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
$bin = $PSScriptRoot
$here = Split-Path -Parent $bin

# --- Profiles -----------------------------------------------------------------
$profiles = [ordered]@{
    '1' = @{ Name = 'Recommended'; About = 'this build as it comes (start here)'; Env = @{} }
    '2' = @{ Name = 'Safe'; About = "this version's switchable GPU changes off; the new buffer heaps stay on (try it if the game crashes or misbehaves)"
           Env = @{ LARP_KILLS_GO_ON = '0'; LARP_SCOPED_COPY_BARRIER = '0'; LARP_OVERBUDGET_RECLAIM = '0'; LARP_DETILE_DEFER = '0'
                 LARP_INFLATE = 'zlib'; LARP_ARENA_KEEP = '0'; LARP_WEATHER_RAIN_SKY = '0'; LARP_WEATHER_RAIN_LINEAR = '0'
                 LARP_HAIR_TABLES = '0' }; Recompile = $true }
    '3' = @{ Name = 'Foliage fix off'; About = 'only the AMD foliage-outline fix off (if the card is lost with it)'
           Env = @{ LARP_KILLS_GO_ON = '0' }; Recompile = $true }
    '4' = @{ Name = 'GPU crash capture'; About = 'Recommended + D3D12 DRED: a lost card is described in the log'
           Env = @{ LARP_D3D12_DRED = '1' } }
    '5' = @{ Name = 'Measure GPU time'; About = "Recommended + the card's time by kind of work in the log (LARP_CARD_TIMES)"
           Env = @{ LARP_CARD_TIMES = '1' } }
    '6' = @{ Name = 'AMD uniform loads'; About = 'experimental: fewer GPU registers in compute programs (LARP_UNIFORM_LOADS=1)'
           Env = @{ LARP_UNIFORM_LOADS = '1' }; Recompile = $true }
    '7' = @{ Name = 'CPU priorities'; About = 'experimental, for a busy or slower processor: keeps Windows wake boosts and raises the game''s render threads'
           Env = @{ LARP_PRIORITY_BOOST = 'keep'; LARP_JOIN_WAKE = '1'; LARP_RECORD_PRIORITY = 'above' } }
}

# --- What was chosen last time -----------------------------------------------
$dataDir = Join-Path $here 'data'
$lastFile = Join-Path $dataDir 'redlarp-last.txt'
$last = @{ profile = '1'; console = 'x'; exe = 'auto'; world = 'n' }
if (Test-Path $lastFile) {
    foreach ($line in Get-Content $lastFile) {
        $k, $v = $line -split '=', 2
        if ($v -and $last.ContainsKey($k.Trim())) { $last[$k.Trim()] = $v.Trim() }
    }
}

# --- The game and options.ini (as bin\launch.ps1) -----------------------------
$gameFile = Join-Path $here 'game-dir.txt'
if (-not (Test-Path $gameFile)) { throw 'no game-dir.txt: run configure.cmd first' }
$gameDir = (Get-Content $gameFile -TotalCount 1).Trim()
$title = Join-Path $gameDir 'game_scarlett_master.exe'
if (-not (Test-Path $title)) { throw "no game at ${title}: run configure.cmd again" }

$ini = Join-Path $here 'options.ini'
$opt = @{ frame_rate = '60'; stream_budget = 'default'; fsr_fg_version = 'default' }
if (Test-Path $ini) {
    foreach ($line in Get-Content $ini) {
        $t = ($line -replace '[;#].*$', '').Trim()
        if (-not $t) { continue }
        $k, $v = $t -split '=', 2 | ForEach-Object { $_.Trim().ToLowerInvariant() }
        if ($null -eq $v -or -not $opt.ContainsKey($k)) { Write-Warning "${ini}: skipped, not an option of this version: $line"; continue }
        $opt[$k] = $v
    }
}
if ($opt['frame_rate'] -notin '30', '40', '60') { throw "${ini}: frame_rate is 30, 40 or 60, not $($opt['frame_rate'])" }
if ($opt['stream_budget'] -notmatch '^(default|[1-9][0-9]{0,6})$') { throw "${ini}: stream_budget is default or a number of MB (as 2000), not $($opt['stream_budget'])" }
if ($opt['fsr_fg_version'] -notmatch '^(default|[0-9]+(\.[0-9]+){0,2})$') { throw "${ini}: fsr_fg_version is default or a version (as 3.1), not $($opt['fsr_fg_version'])" }

# --- Which larp.exe ------------------------------------------------------------
# bin\larp-znver5.exe (only in the znver5 package) is built for AMD Zen 5
# processors (Ryzen 9000, Ryzen AI 300) and stops at once on any other.
$cpu = ''
try { $cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim() } catch { }
$zen5 = $cpu -match 'Ryzen [3579] 9\d{3}' -or $cpu -match 'Ryzen AI'
$portableExe = Join-Path $bin 'larp.exe'
$znverExe = Join-Path $bin 'larp-znver5.exe'
$hasZnver = Test-Path $znverExe

# --- Menu ----------------------------------------------------------------------
$asked = $Pick -ne 0
if (-not $asked) {
    Write-Host ''
    Write-Host '=== Mimesis - choose a profile ===' -ForegroundColor Cyan
    foreach ($n in $profiles.Keys) {
        $p = $profiles[$n]
        $mark = if ("$n" -eq $last['profile']) { '*' } else { ' ' }
        Write-Host ("  {0}[{1}] {2,-20} {3}" -f $mark, $n, $p.Name, $p.About)
    }
    Write-Host "  (* = last time; Enter keeps it. Ctrl+C quits.)" -ForegroundColor DarkGray
    do {
        $ans = "$(Read-Host "Profile [$($last['profile'])]")".Trim()
        if (-not $ans) { $ans = $last['profile'] }
        if ($ans -notmatch '^[1-7]$') { Write-Host "  Type a number from 1 to 7." -ForegroundColor Yellow }
    } until ($ans -match '^[1-7]$')
    $Pick = [int]$ans
}
$chosen = $profiles["$Pick"]

if ($SeriesS) { $console = 's' } elseif ($SeriesX) { $console = 'x' }
elseif ($asked) { $console = $last['console'] }
else {
    do {
        $ans = "$(Read-Host "Console: X = Xbox Series X, S = Series S (6-12 GB cards) [$($last['console'].ToUpper())]")".Trim().ToLowerInvariant()
        if (-not $ans) { $ans = $last['console'] }
        if ($ans -notin 'x', 's') { Write-Host "  Type X or S." -ForegroundColor Yellow }
    } until ($ans -in 'x', 's')
    $console = $ans
}

if (-not $Exe) {
    $Exe = $last['exe']
    if ($hasZnver -and $zen5 -and -not $asked) {
        $def = if ($Exe -eq 'portable') { 'P' } else { 'Z' }
        $ans = "$(Read-Host "Program: Z = built for your Zen 5 processor (faster), P = portable [$def]")".Trim().ToLowerInvariant()
        if ($ans -eq 'p') { $Exe = 'portable' } elseif ($ans -eq 'z') { $Exe = 'znver5' }
    }
}
$useZnver = $hasZnver -and $zen5 -and $Exe -ne 'portable'
if ($Exe -eq 'znver5' -and -not $useZnver) {
    Write-Warning "larp-znver5.exe needs an AMD Zen 5 processor and the znver5 package ($cpu): the portable larp.exe runs instead."
}
$larpExe = if ($useZnver) { $znverExe } else { $portableExe }
if (-not (Test-Path $larpExe)) { throw "no $larpExe" }

if ($WorldMenu) { $world = 'y' }
elseif ($asked) { $world = $last['world'] }
else {
    do {
        $ans = "$(Read-Host "World menu in F10 (weather, time, vehicle/player): Y = yes, N = no [$($last['world'].ToUpper())]")".Trim().ToLowerInvariant()
        if (-not $ans) { $ans = $last['world'] }
        if ($ans -notin 'y', 'n') { Write-Host "  Type Y or N." -ForegroundColor Yellow }
    } until ($ans -in 'y', 'n')
    $world = $ans
}

New-Item -ItemType Directory -Force $dataDir | Out-Null
Set-Content -Path $lastFile -Encoding ASCII -Value @(
    "profile=$Pick", "console=$console", "exe=$(if ($Exe -in 'portable', 'znver5') { $Exe } else { 'auto' })", "world=$world")

# --- Environment (as bin\launch.ps1, plus the profile) -------------------------
Get-ChildItem env:LARP_* | ForEach-Object { Remove-Item "env:$($_.Name)" }
$env:LARP_CACHE_DIR = Join-Path $here 'cache'
$env:LARP_DATA_DIR = $dataDir
$env:LARP_FRAME_RATE = $opt['frame_rate']
$env:LARP_DLSS_PATH = Join-Path $bin 'dlss'
$env:LARP_FSR_PATH = Join-Path $bin 'fsr'
$env:LARP_DS_TRIGGERS = '1'
$env:LARP_PROMPTS = 'auto'
if ($opt['fsr_fg_version'] -ne 'default') { $env:LARP_FSR_FG_VERSION = $opt['fsr_fg_version'] }
if ($world -eq 'y') { $env:LARP_WORLD_MENU = '1' }
# From dasidk/bandaid, at its launcher's values: zlib streams inflated with
# libdeflate, and up to 256 MB of streamed memory given back kept committed.
# Profile [2] Safe turns both off.
$env:LARP_INFLATE = 'libdeflate'
$env:LARP_ARENA_KEEP = '256'
foreach ($k in $chosen.Env.Keys) { Set-Item "env:$k" $chosen.Env[$k] }

$args_ = @('run', "`"$title`"", '--execute')
if ($console -eq 's') { $args_ += @('--console', 'series-s') }
if ($opt['stream_budget'] -ne 'default') { $args_ += @('--stream-budget', $opt['stream_budget']) }
$args_ += '--'
if (-not $Intro) { $args_ += '-skipToIIS' }

$logs = Join-Path $here 'logs'
$log = Join-Path $logs 'play.log'
Write-Host ''
Write-Host ("profile: [{0}] {1}" -f $Pick, $chosen.Name) -ForegroundColor Cyan
Write-Host "game:    $title, as an Xbox Series $($console.ToUpper())"
Write-Host "program: $larpExe"
Write-Host "options: $($opt['frame_rate']) frames a second, stream budget $($opt['stream_budget']), FSR frame generation $($opt['fsr_fg_version']), world menu $(if ($world -eq 'y') { 'on' } else { 'off' })"
Write-Host "log:     $log"
$switches = @(Get-ChildItem env:LARP_* | Where-Object { $chosen.Env.ContainsKey($_.Name) } | Sort-Object Name)
foreach ($s in $switches) { Write-Host ("  {0}={1}" -f $s.Name, $s.Value) -ForegroundColor DarkGray }
if ($chosen.Recompile) {
    Write-Host '  This profile translates some shaders differently: the first start with it compiles them again.' -ForegroundColor Yellow
}
if ($DryRun) {
    Write-Host 'dry run: the game is not started.' -ForegroundColor Yellow
    Get-ChildItem env:LARP_* | Sort-Object Name | ForEach-Object { Write-Output ("{0}={1}" -f $_.Name, $_.Value) }
    exit 0
}

# --- Run ---------------------------------------------------------------------------
New-Item -ItemType Directory -Force $env:LARP_CACHE_DIR, $logs | Out-Null
Set-Location $here
$p = Start-Process -FilePath $larpExe -ArgumentList $args_ -NoNewWindow -PassThru `
    -RedirectStandardOutput $log -RedirectStandardError "$log.err"
$null = $p.Handle
$p.WaitForExit()
if (Test-Path "$log.err") {
    Get-Content "$log.err" | Add-Content $log
    Remove-Item -LiteralPath "$log.err"
}

# --- Summary: the frame-time lines of the log (the first window, loading, left out) --
$rx = 'over (\d+) frames: shortest [\d.]+ ms, median ([\d.]+), 95th percentile ([\d.]+), 99th ([\d.]+), longest ([\d.]+)'
$all = foreach ($l in Get-Content $log) {
    $m = [regex]::Match(($l -replace '\x1b\[[0-9;]*m', ''), $rx)
    if ($m.Success) { [pscustomobject]@{ Median = [double]$m.Groups[2].Value; P99 = [double]$m.Groups[4].Value; Longest = [double]$m.Groups[5].Value } }
}
$rows = @($all | Select-Object -Skip 1)
if ($rows.Count -gt 0) {
    $med = ($rows.Median | Sort-Object)[[int][math]::Floor($rows.Count / 2)]
    $p99 = ($rows.P99 | Sort-Object)[[int][math]::Floor($rows.Count / 2)]
    $hitches = @($rows | Where-Object { $_.Longest -gt 100 }).Count
    Write-Host ''
    Write-Host ("whole run: median frame {0} ms (about {1} fps), typical 99th percentile {2} ms, {3} stretches with a stall over 100 ms" -f `
        $med, [math]::Round(1000 / [math]::Max($med, 0.1)), $p99, $hitches) -ForegroundColor Yellow
}
if ($p.ExitCode -ne 0) {
    Write-Host ''
    Write-Host "The game ended with code $($p.ExitCode). To report it, run in this folder:" -ForegroundColor Red
    Write-Host "  bin\larp.exe zip-logs" -ForegroundColor Red
    Write-Host "and attach the zip it makes (review it first), saying which profile you used ([$Pick] $($chosen.Name))." -ForegroundColor Red
}
Write-Host "exit $($p.ExitCode)"
exit $p.ExitCode
