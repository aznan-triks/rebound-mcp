# Guided bilingual installer for rebound-mcp (with or without Docker).
# Compatible with Windows PowerShell 5.1 and PowerShell 7 (launched by INSTALLER.cmd).
# Resumable, detects Docker/Podman/nerdctl/WSL2/Tailscale across PATH, registry, and standard locations,
# and lets users continue at their own risk on any non-fatal warning.
param(
  [switch]$Verifier,        # Check environment without installing or modifying
  [string]$BureauTest,      # Desktop shortcut & guide path override (tests)
  [string]$Langue = '',     # Optional language override: 'en' or 'fr'
  [string]$InstallDir = '', # Optional program installation folder override
  [string]$ConfigDir = ''   # Optional config/data folder override (default: ~/.easy-mcp)
)
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
try { [Console]::OutputEncoding = [Text.Encoding]::UTF8 } catch {}
$Paquet = Split-Path $PSScriptRoot
. (Join-Path $Paquet 'reglages\donnees.ps1')

function Test-WritableDir([string]$dir) {
  if (-not $dir -or -not $dir.Trim()) { return @{ Ok = $false; Err = 'empty path' } }
  try {
    $expanded = [Environment]::ExpandEnvironmentVariables($dir.Trim().Trim('"'))
    if (-not (Test-Path -LiteralPath $expanded -PathType Container)) {
      New-Item -ItemType Directory -Force -Path $expanded -ErrorAction Stop | Out-Null
    }
    $probe = Join-Path $expanded ".rebound-probe-$PID.tmp"
    [IO.File]::WriteAllText($probe, 'ok', [Text.UTF8Encoding]::new($false))
    Remove-Item -LiteralPath $probe -Force -ErrorAction SilentlyContinue
    return @{ Ok = $true; Path = $expanded; Err = '' }
  } catch {
    return @{ Ok = $false; Path = $dir; Err = $_.Exception.Message }
  }
}

function Ensure-WritableDir([string]$preferred, [string[]]$fallbacks) {
  $r = Test-WritableDir $preferred
  if ($r.Ok) { return $r.Path }
  Write-Host "  /!\ $(Get-Texte 'inst.paths.unwritable' @{ path = $preferred; err = $r.Err })" -ForegroundColor Yellow
  foreach ($fb in $fallbacks) {
    $rf = Test-WritableDir $fb
    if ($rf.Ok) {
      Write-Host "  /!\ $(Get-Texte 'inst.paths.fallback' @{ path = $rf.Path })" -ForegroundColor Yellow
      return $rf.Path
    }
  }
  Write-Host "  [ERR] $(Get-Texte 'inst.paths.unwritable' @{ path = $preferred; err = $r.Err })" -ForegroundColor Red
  return $preferred
}

$DefaultLocalBase = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'rebound-mcp' } else { Join-Path $HOME 'rebound-mcp' }
$Base = if ($InstallDir) { [Environment]::ExpandEnvironmentVariables($InstallDir.Trim().Trim('"')) } else { $DefaultLocalBase }
$Base = Ensure-WritableDir $Base @(
  (Join-Path $HOME 'rebound-mcp'),
  (Join-Path $Paquet 'rebound-install'),
  (Join-Path $env:TEMP 'rebound-mcp')
)
$App = Join-Path $Base 'app'
$EtatFichier = Join-Path $Base 'installation.txt'
$LogFichier = Join-Path $Base 'installation.log'
try { Start-Transcript -Path $LogFichier -Append -ErrorAction SilentlyContinue | Out-Null } catch {}
$Port = 9494
$Bureau = if ($BureauTest) { New-Item -ItemType Directory -Force $BureauTest | Out-Null; $BureauTest } else { [Environment]::GetFolderPath('Desktop') }
$ChosenConfigDir = if ($ConfigDir) { [Environment]::ExpandEnvironmentVariables($ConfigDir.Trim().Trim('"')) } else { Resolve-EasyMcpHome }

function Clear-Ecran { }

# ---- Language selection (bilingual EN/FR, saved once ConfigDir is finalized) ----
$ChosenLang = Get-Langue
if ($Langue -in 'en', 'fr') {
  $ChosenLang = $Langue
} elseif (-not $Verifier) {
  Clear-Ecran
  Write-Host ''
  Write-Host '  rebound-mcp - Language / Langue' -ForegroundColor Cyan
  Write-Host '  [1] English'
  Write-Host '  [2] Francais'
  $defChoice = if ($ChosenLang -eq 'fr') { '2' } else { '1' }
  $pick = Read-Host "  Choice / Choix [$defChoice]"
  if ($pick -eq '1') { $ChosenLang = 'en' } elseif ($pick -eq '2') { $ChosenLang = 'fr' }
}
function Get-Langue { return $ChosenLang }

function Titre($t) { Write-Host ''; Write-Host ('=' * 70) -ForegroundColor DarkCyan; Write-Host "  $t" -ForegroundColor Cyan; Write-Host ('=' * 70) -ForegroundColor DarkCyan }
function Ok($t) { Write-Host "  [OK] $t" -ForegroundColor Green }
function Info($t) { Write-Host "  $t" }
function Attention($t) { Write-Host "  /!\ $t" -ForegroundColor Yellow }
function Geste($t) { Write-Host ''; Write-Host "  $(Get-Texte 'inst.action_prefix' @{ msg = $t })" -ForegroundColor Magenta }
function Entree($t) { if (-not $t) { $t = Get-Texte 'inst.press_enter_done' }; [void](Read-Host "  $t") }
function OuiNon($q, $defaut) {
  $s = if ($defaut) { Get-Texte 'inst.yn_yes' } else { Get-Texte 'inst.yn_no' }
  $r = Read-Host "  $q $s"
  if (-not $r) { return $defaut }
  return ($r -match '^[oOyY]')
}
function Echec($t, [switch]$Bloquant) {
  Write-Host ''; Write-Host "  $(Get-Texte 'inst.problem' @{ msg = $t })" -ForegroundColor Red
  if (-not $Bloquant -and -not $Verifier) {
    if (OuiNon (Get-Texte 'inst.risk_ask') $false) {
      Attention "[RISK_ACCEPTED] $(Get-Texte 'inst.risk_continued')"
      return $true
    }
  }
  Write-Host "  $(Get-Texte 'inst.problem_hint')" -ForegroundColor Red
  Write-Host "  $(Get-Texte 'inst.full_log' @{ path = $LogFichier })"
  try { Stop-Transcript | Out-Null } catch {}
  Read-Host "`n  $(Get-Texte 'inst.press_enter_close')"; exit 1
}
function Fait($nom) { (Test-Path -LiteralPath $EtatFichier) -and ((Get-Content -LiteralPath $EtatFichier -ErrorAction SilentlyContinue) -contains $nom) }
function Marquer($nom) {
  if (-not $Verifier) {
    $par = Split-Path $EtatFichier
    if ($par -and -not (Test-Path -LiteralPath $par -PathType Container)) {
      New-Item -ItemType Directory -Force -Path $par -ErrorAction SilentlyContinue | Out-Null
    }
    try { Add-Content -LiteralPath $EtatFichier -Value $nom -ErrorAction Stop } catch {
      Attention "Could not update state file $EtatFichier ($($_.Exception.Message))"
    }
  }
}
function Rafraichir-Path { $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User') }

# Run a command with a timeout; returns combined stdout + stderr. Never hangs the installer.
function Sortie-Avec-Delai($exe, [string[]]$argv, $secondes) {
  $o = [IO.Path]::GetTempFileName(); $e = [IO.Path]::GetTempFileName()
  $p = Start-Process $exe -ArgumentList $argv -NoNewWindow -PassThru -RedirectStandardOutput $o -RedirectStandardError $e
  if (-not $p.WaitForExit($secondes * 1000)) { try { $p.Kill() } catch {} }
  $t = (Get-Content $o, $e -Raw -ErrorAction SilentlyContinue) -join "`n"
  Remove-Item $o, $e -ErrorAction SilentlyContinue
  return $t
}

function Test-CliOk($exe, [string[]]$argv, $timeoutSec = 6) {
  if (-not $exe) { return $false }
  $o = [IO.Path]::GetTempFileName(); $e = [IO.Path]::GetTempFileName()
  try {
    $p = Start-Process $exe -ArgumentList $argv -NoNewWindow -PassThru -RedirectStandardOutput $o -RedirectStandardError $e
    if (-not $p.WaitForExit($timeoutSec * 1000)) { try { $p.Kill() } catch {}; return $false }
    return ($p.ExitCode -eq 0)
  } catch {
    return $false
  } finally {
    Remove-Item $o, $e -ErrorAction SilentlyContinue
  }
}

# ---- Robust tool discovery (PATH, env vars, standard paths, Rancher Desktop, Registry Uninstall) ----
function Find-RegistryInstallDirs([string]$namePattern) {
  $dirs = [System.Collections.Generic.List[string]]::new()
  $roots = @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
  )
  foreach ($r in $roots) {
    Get-ItemProperty $r -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -match $namePattern } | ForEach-Object {
      if ($_.InstallLocation -and (Test-Path $_.InstallLocation)) { $dirs.Add($_.InstallLocation) }
      if ($_.DisplayIcon) {
        $ic = ($_.DisplayIcon -replace ',.*$', '').Trim('"')
        $par = Split-Path $ic -ErrorAction SilentlyContinue
        if ($par -and (Test-Path $par)) { $dirs.Add($par) }
      }
    }
  }
  return ($dirs | Select-Object -Unique)
}

function Find-DockerCli {
  if ($env:EASY_MCP_DOCKER -and (Test-Path $env:EASY_MCP_DOCKER)) { return $env:EASY_MCP_DOCKER }
  $cmd = Get-Command docker -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cmd -and (Test-Path $cmd.Source)) { return $cmd.Source }
  $cands = @(
    'C:\Program Files\Docker\Docker\resources\bin\docker.exe',
    (Join-Path $env:ProgramFiles 'Docker\Docker\resources\bin\docker.exe'),
    (Join-Path $env:LOCALAPPDATA 'Docker\resources\bin\docker.exe'),
    (Join-Path $env:LOCALAPPDATA 'Programs\Rancher Desktop\resources\resources\win32\bin\docker.exe'),
    (Join-Path $env:ProgramFiles 'Rancher Desktop\resources\resources\win32\bin\docker.exe'),
    (Join-Path $env:USERPROFILE 'scoop\shims\docker.exe'),
    'C:\ProgramData\chocolatey\bin\docker.exe'
  )
  foreach ($c in $cands) { if ($c -and (Test-Path $c)) { return $c } }
  foreach ($d in (Find-RegistryInstallDirs 'Docker Desktop|Rancher Desktop')) {
    foreach ($sub in 'resources\bin\docker.exe', 'resources\resources\win32\bin\docker.exe', 'docker.exe') {
      $p = Join-Path $d $sub
      if (Test-Path $p) { return $p }
    }
  }
  return $null
}

function Find-DockerDesktopExe {
  $cands = @(
    'C:\Program Files\Docker\Docker\Docker Desktop.exe',
    (Join-Path $env:ProgramFiles 'Docker\Docker\Docker Desktop.exe'),
    (Join-Path $env:LOCALAPPDATA 'Docker\Docker Desktop.exe')
  )
  foreach ($c in $cands) { if ($c -and (Test-Path $c)) { return $c } }
  foreach ($d in (Find-RegistryInstallDirs 'Docker Desktop')) {
    $p = Join-Path $d 'Docker Desktop.exe'
    if (Test-Path $p) { return $p }
  }
  return $null
}

function Find-PodmanCli {
  if ($env:EASY_MCP_PODMAN -and (Test-Path $env:EASY_MCP_PODMAN)) { return $env:EASY_MCP_PODMAN }
  $cmd = Get-Command podman -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cmd -and (Test-Path $cmd.Source)) { return $cmd.Source }
  foreach ($c in 'C:\Program Files\RedHat\Podman\podman.exe', 'C:\Program Files\Podman\podman.exe') {
    if (Test-Path $c) { return $c }
  }
  return $null
}

function Find-NerdctlCli {
  if ($env:EASY_MCP_NERDCTL -and (Test-Path $env:EASY_MCP_NERDCTL)) { return $env:EASY_MCP_NERDCTL }
  $cmd = Get-Command nerdctl -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cmd -and (Test-Path $cmd.Source)) { return $cmd.Source }
  $cands = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Rancher Desktop\resources\resources\win32\bin\nerdctl.exe'),
    (Join-Path $env:ProgramFiles 'Rancher Desktop\resources\resources\win32\bin\nerdctl.exe')
  )
  foreach ($c in $cands) { if ($c -and (Test-Path $c)) { return $c } }
  return $null
}

function Find-TailscaleCli {
  if ($env:EASY_MCP_TAILSCALE -and (Test-Path $env:EASY_MCP_TAILSCALE)) { return $env:EASY_MCP_TAILSCALE }
  $cmd = Get-Command tailscale -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($cmd -and (Test-Path $cmd.Source)) { return $cmd.Source }
  foreach ($c in 'C:\Program Files\Tailscale\tailscale.exe', 'C:\Program Files (x86)\Tailscale\tailscale.exe') {
    if (Test-Path $c) { return $c }
  }
  foreach ($d in (Find-RegistryInstallDirs 'Tailscale')) {
    $p = Join-Path $d 'tailscale.exe'
    if (Test-Path $p) { return $p }
  }
  return $null
}

function Find-NativeExe([string]$rootDir) {
  foreach ($rel in 'rebound-mcp.exe', 'rebound-mcp-windows-x64.exe', 'easy-mcp.exe', 'rust\target\release\easy-mcp.exe', 'rust\target\release\rebound-mcp.exe') {
    $p = Join-Path $rootDir $rel
    if (Test-Path $p) { return $p }
  }
  return $null
}

function Get-WingetExe {
  $w = Get-Command winget -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($w) { return $w.Source }
  $p = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\winget.exe'
  if (Test-Path $p) { return $p }
  return $null
}

function Installer-Paquet($id, $nom, [scriptblock]$present) {
  if (& $present) { Ok (Get-Texte 'inst.pkg_installed_already' @{ name = $nom }); return $true }
  if ($Verifier) { Attention (Get-Texte 'inst.pkg_missing' @{ name = $nom }); return $false }
  $w = Get-WingetExe
  if (-not $w) {
    [void](Echec (Get-Texte 'inst.winget_missing_store'))
    return $false
  }
  if (-not (OuiNon (Get-Texte 'inst.pkg_ask' @{ name = $nom }) $true)) {
    [void](Echec (Get-Texte 'inst.pkg_required' @{ name = $nom }))
    return $false
  }
  Info (Get-Texte 'inst.pkg_installing' @{ name = $nom })
  & $w install --id $id -e --source winget --accept-package-agreements --accept-source-agreements --silent
  Rafraichir-Path
  if (-not (& $present)) {
    [void](Echec (Get-Texte 'inst.pkg_failed' @{ name = $nom; code = $LASTEXITCODE }))
    return $false
  }
  Ok (Get-Texte 'inst.pkg_ok' @{ name = $nom })
  return $true
}

# ---- Welcome banner ----
Clear-Ecran
Titre (Get-Texte 'inst.banner_title')
Info (Get-Texte 'inst.banner_1')
Info (Get-Texte 'inst.banner_2')
Info (Get-Texte 'inst.banner_3')
Info ''
Info (Get-Texte 'inst.banner_4')
Info (Get-Texte 'inst.banner_5')
if ($Verifier) { Attention (Get-Texte 'inst.verify_mode') }
if (-not $Verifier) { Entree (Get-Texte 'inst.start_prompt') }

# ---- Comprehensive machine scan ----
Rafraichir-Path
Titre (Get-Texte 'inst.detect.title')
$Docker = Find-DockerCli
$DockerDesktop = Find-DockerDesktopExe
$DockerRunning = if ($Docker) { Test-CliOk $Docker @('info', '--format', '{{.ServerVersion}}') 5 } else { $false }
$Podman = Find-PodmanCli
$Nerdctl = Find-NerdctlCli
$Tailscale = Find-TailscaleCli
$NodeCmd = Get-Command node -ErrorAction SilentlyContinue | Select-Object -First 1
$PwshCmd = Get-Command pwsh -ErrorAction SilentlyContinue | Select-Object -First 1
$NativeExe = Find-NativeExe $Paquet
$WslOk = $false
if (Get-Command wsl.exe -ErrorAction SilentlyContinue) {
  $null = & wsl.exe --status 2>&1
  $WslOk = ($LASTEXITCODE -eq 0)
}

if ($DockerRunning) { Ok (Get-Texte 'inst.detect.docker_running' @{ path = $Docker }) }
elseif ($Docker) { Attention (Get-Texte 'inst.detect.docker_stopped' @{ path = $Docker }) }
else { Info (Get-Texte 'inst.detect.docker_missing') }
if ($Podman) { Ok (Get-Texte 'inst.detect.podman_ok' @{ path = $Podman }) }
if ($Nerdctl) { Ok (Get-Texte 'inst.detect.nerdctl_ok' @{ path = $Nerdctl }) }
if ($WslOk) { Ok (Get-Texte 'inst.detect.wsl_ok') } else { Info (Get-Texte 'inst.detect.wsl_missing') }
if ($Tailscale) { Ok (Get-Texte 'inst.detect.ts_ok' @{ path = $Tailscale }) } else { Info (Get-Texte 'inst.detect.ts_missing') }
if ($NodeCmd) {
  $nv = (& $NodeCmd.Source --version 2>$null | Out-String).Trim()
  Ok (Get-Texte 'inst.detect.node_ok' @{ ver = $nv })
} else { Attention (Get-Texte 'inst.detect.node_missing') }
if ($PwshCmd) { Ok (Get-Texte 'inst.detect.pwsh_ok') } else { Attention (Get-Texte 'inst.detect.pwsh_missing') }
if ($NativeExe) { Ok (Get-Texte 'inst.detect.native_ok' @{ path = $NativeExe }) }

# ---- Mode & Tunnel selection ----
$ChosenEngine = 'none'
$CustomCli = ''
$ChosenTunnel = if ($Tailscale) { 'funnel' } else { 'cloudflare' }

if (-not $Verifier) {
  Titre (Get-Texte 'inst.mode.title')
  Info (Get-Texte 'inst.mode.opt1')
  Info (Get-Texte 'inst.mode.opt2')
  Info (Get-Texte 'inst.mode.opt3')
  Info (Get-Texte 'inst.mode.opt4')
  Info (Get-Texte 'inst.mode.opt5')
  Info (Get-Texte 'inst.mode.opt6')
  $defMode = if ($DockerRunning -or $Docker) { '3' } elseif ($Podman) { '4' } elseif ($Nerdctl) { '5' } else { '1' }
  $mPick = Read-Host "  $(Get-Texte 'inst.mode.prompt' @{ def = $defMode })"
  if (-not $mPick) { $mPick = $defMode }
  switch ($mPick.Trim()) {
    '1' { $ChosenEngine = 'none' }
    '2' { $ChosenEngine = 'wsl-bwrap' }
    '3' { $ChosenEngine = 'docker' }
    '4' { $ChosenEngine = 'podman' }
    '5' { $ChosenEngine = 'nerdctl' }
    '6' {
      $ChosenEngine = 'custom'
      $CustomCli = (Read-Host "  $(Get-Texte 'inst.mode.custom_prompt')").Trim()
    }
    default { $ChosenEngine = 'none' }
  }
  Ok (Get-Texte 'inst.mode.selected' @{ mode = $ChosenEngine })

  Titre (Get-Texte 'inst.tun.title')
  Info (Get-Texte 'inst.tun.opt1')
  Info (Get-Texte 'inst.tun.opt2')
  Info (Get-Texte 'inst.tun.opt3')
  $defTun = if ($Tailscale) { '2' } else { '1' }
  $tPick = Read-Host "  $(Get-Texte 'inst.tun.prompt' @{ def = $defTun })"
  if (-not $tPick) { $tPick = $defTun }
  switch ($tPick.Trim()) {
    '2' { $ChosenTunnel = 'funnel' }
    '3' { $ChosenTunnel = 'none' }
    default { $ChosenTunnel = 'cloudflare' }
  }
  Ok (Get-Texte 'inst.tun.selected' @{ tunnel = $ChosenTunnel })

  # ---- Install & Config directory selection (customizable, verified writable upfront) ----
  Titre (Get-Texte 'inst.paths.title')
  if (-not $InstallDir) {
    $pickBase = (Read-Host "  $(Get-Texte 'inst.paths.app_prompt' @{ def = $Base })").Trim().Trim('"')
    if ($pickBase) {
      $Base = Ensure-WritableDir $pickBase @($Base, (Join-Path $HOME 'rebound-mcp'), (Join-Path $env:TEMP 'rebound-mcp'))
      $App = Join-Path $Base 'app'
      $EtatFichier = Join-Path $Base 'installation.txt'
    }
  }
  $App = Ensure-WritableDir $App @(
    (Join-Path $Base 'app'),
    (Join-Path $HOME 'rebound-mcp\app'),
    (Join-Path $env:TEMP 'rebound-mcp\app')
  )
  Ok (Get-Texte 'inst.paths.app_ok' @{ path = $App })

  if (-not $ConfigDir) {
    $pickCfg = (Read-Host "  $(Get-Texte 'inst.paths.cfg_prompt' @{ def = $ChosenConfigDir })").Trim().Trim('"')
    if ($pickCfg) { $ChosenConfigDir = [Environment]::ExpandEnvironmentVariables($pickCfg) }
  }
  $ChosenConfigDir = Ensure-WritableDir $ChosenConfigDir @(
    (Join-Path $Base 'config'),
    (Join-Path $HOME '.easy-mcp'),
    (Join-Path $env:TEMP 'rebound-mcp-config')
  )
  $cfgCheck = Test-WritableDir $ChosenConfigDir
  if (-not $cfgCheck.Ok) {
    [void](Echec (Get-Texte 'inst.paths.unwritable' @{ path = $ChosenConfigDir; err = $cfgCheck.Err }) -Bloquant)
  }
  Ok (Get-Texte 'inst.paths.cfg_ok' @{ path = $ChosenConfigDir })

  # Persist custom config directory pointer when different from ~/.easy-mcp, and clean up stale pointers on reset
  $defaultCfgDir = Join-Path $HOME '.easy-mcp'
  $ptrDir = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'rebound-mcp' } else { Join-Path $HOME 'AppData\Local\rebound-mcp' }
  $ptrFile = Join-Path $ptrDir 'data-dir.txt'
  $portablePtrFile = Join-Path $App 'rebound-home.txt'
  if ($ChosenConfigDir.TrimEnd('\','/') -ine $defaultCfgDir.TrimEnd('\','/')) {
    try {
      New-Item -ItemType Directory -Force -Path $ptrDir -ErrorAction Stop | Out-Null
      [IO.File]::WriteAllText($ptrFile, $ChosenConfigDir + "`n", [Text.UTF8Encoding]::new($false))
    } catch {
      Attention "Could not save OS pointer file ($ptrFile): $($_.Exception.Message)"
    }
    try {
      [IO.File]::WriteAllText($portablePtrFile, $ChosenConfigDir + "`n", [Text.UTF8Encoding]::new($false))
    } catch {}
  } else {
    if (Test-Path -LiteralPath $ptrFile) { Remove-Item -LiteralPath $ptrFile -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $portablePtrFile) { Remove-Item -LiteralPath $portablePtrFile -Force -ErrorAction SilentlyContinue }
  }
  $env:REBOUND_MCP_HOME = $ChosenConfigDir
  $EasyMcpHome = $ChosenConfigDir
  $ThemeChoixFichier = Join-Path $ChosenConfigDir 'interface.json'
  try { Set-Interface 'langue' $ChosenLang } catch {
    Attention "Could not save language preference in $($ThemeChoixFichier): $($_.Exception.Message)"
  }
} else {
  $ChosenEngine = if ($Docker) { 'docker' } elseif ($Podman) { 'podman' } elseif ($Nerdctl) { 'nerdctl' } elseif ($WslOk) { 'wsl-bwrap' } else { 'none' }
}

# 0: Optional Gemini connector eligibility check (skippable for other AI clients)
if (-not (Fait 'gemini-possible') -and -not $Verifier) {
  Titre (Get-Texte 'inst.s0.title')
  if (OuiNon (Get-Texte 'inst.s0.ask_gemini') $false) {
    Info (Get-Texte 'inst.s0.info1')
    Info (Get-Texte 'inst.s0.info2')
    Info (Get-Texte 'inst.s0.info3')
    Start-Process 'https://gemini.google.com/customize/connectors'
    Geste (Get-Texte 'inst.s0.gesture')
    if (-not (OuiNon (Get-Texte 'inst.s0.ask') $true)) { [void](Echec (Get-Texte 'inst.s0.fail')) }
    Marquer 'gemini-possible'
  } else {
    Info (Get-Texte 'inst.s0.skip_other')
  }
}

# 1: PC checks (relaxed in Direct mode; risk-tolerant in Sandbox mode)
Titre (Get-Texte 'inst.s1.title')
$os = Get-CimInstance Win32_OperatingSystem
$build = [int]$os.BuildNumber
Info (Get-Texte 'inst.s1.os' @{ caption = $os.Caption; build = $build })
if (-not [Environment]::Is64BitOperatingSystem) { [void](Echec (Get-Texte 'inst.s1.win64')) }
$ram = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
$libre = [math]::Round((Get-PSDrive C).Free / 1GB)
if ($ChosenEngine -eq 'none') {
  Ok (Get-Texte 'inst.s1.ram_ok' @{ ram = $ram })
  Ok (Get-Texte 'inst.s1.disk_ok' @{ free = $libre })
  Info (Get-Texte 'inst.s1.direct_light')
} else {
  if ($build -lt 19045) { [void](Echec (Get-Texte 'inst.s1.winver')) }
  if ($ram -lt 12) { [void](Echec (Get-Texte 'inst.s1.ram_fail' @{ ram = $ram })) } else { Ok (Get-Texte 'inst.s1.ram_ok' @{ ram = $ram }) }
  $virt = (Get-CimInstance Win32_Processor | Select-Object -First 1).VirtualizationFirmwareEnabled
  $hyper = (Get-CimInstance Win32_ComputerSystem).HypervisorPresent
  if (-not $virt -and -not $hyper) { [void](Echec (Get-Texte 'inst.s1.virt_fail')) } else { Ok (Get-Texte 'inst.s1.virt_ok') }
  if ($libre -lt 15) { [void](Echec (Get-Texte 'inst.s1.disk_fail' @{ free = $libre })) } else { Ok (Get-Texte 'inst.s1.disk_ok' @{ free = $libre }) }
}

# 2: DNS filter check (tailored to selected mode/tunnel)
Titre (Get-Texte 'inst.s2.title')
Info (Get-Texte 'inst.s2.info')
$sites = [System.Collections.Generic.List[string]]::new()
$sites.Add('github.com')
if ($ChosenTunnel -eq 'funnel') { $sites.AddRange([string[]]@('pkgs.tailscale.com', 'login.tailscale.com', 'controlplane.tailscale.com', 'derp1.tailscale.com')) }
if ($ChosenEngine -in 'docker', 'podman', 'nerdctl') { $sites.AddRange([string[]]@('registry-1.docker.io', 'deb.debian.org')) }
$bloques = @()
foreach ($s in $sites) {
  try { $ip = (Resolve-DnsName $s -Type A -DnsOnly -ErrorAction Stop | Where-Object IPAddress | Select-Object -First 1).IPAddress } catch { $ip = $null }
  if (-not $ip -or $ip -eq '0.0.0.0' -or $ip -like '127.*') { $bloques += $s }
}
if ($bloques) {
  Attention (Get-Texte 'inst.s2.blocked' @{ sites = ($bloques -join ', ') })
  Info (Get-Texte 'inst.s2.allow1')
  Info (Get-Texte 'inst.s2.allow2')
  if (-not $Verifier -and -not (OuiNon (Get-Texte 'inst.s2.ask') $false)) { [void](Echec (Get-Texte 'inst.s2.fail')) }
} else { Ok (Get-Texte 'inst.s2.ok') }

function Download-NativeBinary([string]$destDir) {
  $baseUrl = 'https://github.com/aznan-triks/rebound-mcp/releases/latest/download'
  $asset = 'rebound-mcp-windows-x64.exe'
  $readyDir = Ensure-WritableDir $destDir @((Join-Path $HOME 'rebound-mcp\app'), (Join-Path $env:TEMP 'rebound-mcp\app'))
  $outExe = Join-Path $readyDir 'rebound-mcp.exe'
  $tmpExe = "$outExe.tmp"
  try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    Info (Get-Texte 'inst.native.downloading')
    $downloaded = $false
    try {
      Invoke-WebRequest -Uri "$baseUrl/$asset" -OutFile $tmpExe -UseBasicParsing -TimeoutSec 120 -ErrorAction Stop
      $downloaded = (Test-Path -LiteralPath $tmpExe) -and ((Get-Item -LiteralPath $tmpExe).Length -gt 100000)
    } catch {
      $curl = Get-Command curl.exe -ErrorAction SilentlyContinue
      if ($curl) {
        & $curl.Source -fsSL --retry 2 --connect-timeout 20 -o $tmpExe "$baseUrl/$asset"
        $downloaded = ($LASTEXITCODE -eq 0) -and (Test-Path -LiteralPath $tmpExe) -and ((Get-Item -LiteralPath $tmpExe).Length -gt 100000)
      }
      if (-not $downloaded) { throw }
    }
    if (-not $downloaded) { throw "Downloaded file missing or incomplete ($tmpExe)" }

    $sums = ''
    try {
      $respSums = Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS.txt" -UseBasicParsing -TimeoutSec 20 -ErrorAction Stop
      if ($respSums.Content -is [byte[]]) {
        $sums = [Text.Encoding]::UTF8.GetString($respSums.Content)
      } else {
        $sums = [string]$respSums.Content
      }
    } catch {
      $sums = ''
    }
    if (-not $sums -or $sums -notmatch '[0-9a-fA-F]{64}') {
      $curl = Get-Command curl.exe -ErrorAction SilentlyContinue
      if ($curl) { $sums = (& $curl.Source -fsSL --connect-timeout 15 "$baseUrl/SHA256SUMS.txt" 2>$null | Out-String) }
    }
    $sums = ([string]$sums).TrimStart([char]0xFEFF)
    $expected = $null
    foreach ($ln in ($sums -split "`r?`n")) {
      if ($ln -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+)$') {
        if ($Matches[2].Trim().ToLowerInvariant().EndsWith($asset)) { $expected = $Matches[1].ToLowerInvariant(); break }
      }
    }
    if (-not $expected) {
      Remove-Item -LiteralPath $tmpExe -Force -ErrorAction SilentlyContinue
      throw "SHA-256 checksum unavailable for $asset (refusing unverified download)"
    }
    $actual = (Get-FileHash -LiteralPath $tmpExe -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
      Remove-Item -LiteralPath $tmpExe -Force -ErrorAction SilentlyContinue
      throw "SHA-256 mismatch (expected $expected, got $actual)"
    }
    Move-Item -LiteralPath $tmpExe -Destination $outExe -Force
    Ok (Get-Texte 'inst.native.verified')
    return $outExe
  } catch {
    Remove-Item -LiteralPath $tmpExe -Force -ErrorAction SilentlyContinue
    [void](Echec (Get-Texte 'inst.native.download_fail' @{ err = $_.Exception.Message }))
    return $null
  }
}

# 3: Native binary or CLI tools (only what is actually needed)
Titre (Get-Texte 'inst.s3.title')
$winget = Get-WingetExe
if ($winget) { Ok (Get-Texte 'inst.s3.winget_ok') } else { Attention (Get-Texte 'inst.s3.winget_optional') }
if (-not $NativeExe -and -not $Verifier) {
  if (OuiNon (Get-Texte 'inst.native.download_ask') $true) {
    $dl = Download-NativeBinary $App
    if ($dl) { $NativeExe = $dl }
  }
}
if (-not $NativeExe) {
  [void](Installer-Paquet 'Microsoft.PowerShell' 'PowerShell 7' { [bool](Get-Command pwsh -ErrorAction SilentlyContinue) })
  [void](Installer-Paquet 'OpenJS.NodeJS.LTS' 'Node.js' { [bool](Get-Command node -ErrorAction SilentlyContinue) })
}
if ($ChosenTunnel -eq 'funnel') {
  [void](Installer-Paquet 'Tailscale.Tailscale' 'Tailscale' { [bool](Find-TailscaleCli) })
  $Tailscale = Find-TailscaleCli
}

# 4: WSL (only for Docker or WSL2+bwrap)
if ($ChosenEngine -in 'docker', 'wsl-bwrap') {
  Titre (Get-Texte 'inst.s4.title')
  $null = & wsl.exe --status 2>&1
  if ($LASTEXITCODE -eq 0) { Ok (Get-Texte 'inst.s4.ok') }
  elseif ($Verifier) { Attention (Get-Texte 'inst.s4.missing') }
  else {
    Info (Get-Texte 'inst.s4.info')
    if (OuiNon (Get-Texte 'inst.s4.ask') $true) {
      Start-Process wsl.exe -ArgumentList '--install', '--no-distribution' -Verb RunAs -Wait
      Geste (Get-Texte 'inst.s4.reboot')
      Stop-Transcript | Out-Null; Read-Host "`n  $(Get-Texte 'inst.press_enter_close')"; exit 0
    } else {
      [void](Echec (Get-Texte 'inst.s4.fail'))
    }
  }
}

# 5: Sandbox engine setup (Direct / WSL2+bwrap / Docker / Podman / nerdctl / Custom)
Titre (Get-Texte 'inst.s5.title')
if ($ChosenEngine -eq 'none') {
  Ok (Get-Texte 'inst.s5.direct_skip')
} elseif ($ChosenEngine -eq 'wsl-bwrap') {
  if (-not $Verifier -and (OuiNon (Get-Texte 'inst.s5.wsl_setup_ask') $true)) {
    $psBin = if ($PwshCmd) { $PwshCmd.Source } else { 'powershell.exe' }
    & $psBin -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Paquet 'bac-a-sable\installer-wsl.ps1')
    if ($LASTEXITCODE -eq 0) { Ok (Get-Texte 'inst.s5.wsl_setup_ok') }
    else { [void](Echec (Get-Texte 'inst.s4.fail')) }
  }
} elseif ($ChosenEngine -eq 'docker') {
  $Docker = Find-DockerCli
  if (-not $Docker) {
    [void](Installer-Paquet 'Docker.DockerDesktop' 'Docker Desktop' { [bool](Find-DockerCli) })
    $Docker = Find-DockerCli
    $DockerDesktop = Find-DockerDesktopExe
  } else {
    Ok (Get-Texte 'inst.s5.docker_found' @{ path = $Docker })
  }
  if (-not $Verifier -and $Docker) {
    if (Test-CliOk $Docker @('info', '--format', '{{.ServerVersion}}') 6) {
      Ok (Get-Texte 'inst.s5.docker_daemon_ok')
    } else {
      if ($DockerDesktop) {
        Start-Process $DockerDesktop
        Geste (Get-Texte 'inst.s5.gesture')
        Info (Get-Texte 'inst.s5.info1')
        Info (Get-Texte 'inst.s5.info2')
        $pret = $false
        for ($i = 0; $i -lt 60 -and -not $pret; $i++) { Start-Sleep 3; $pret = Test-CliOk $Docker @('info', '--format', '{{.ServerVersion}}') 5 }
        if (-not $pret) { [void](Echec (Get-Texte 'inst.s5.fail')) } else { Ok (Get-Texte 'inst.s5.ok') }
      } else {
        Geste (Get-Texte 'inst.s5.docker_start_manual' @{ path = $Docker })
        Entree
        if (Test-CliOk $Docker @('info', '--format', '{{.ServerVersion}}') 6) { Ok (Get-Texte 'inst.s5.ok') }
        else { [void](Echec (Get-Texte 'inst.s5.fail')) }
      }
    }
  }
} elseif ($ChosenEngine -eq 'podman') {
  $Podman = Find-PodmanCli
  if (-not $Podman) {
    [void](Installer-Paquet 'RedHat.Podman' 'Podman' { [bool](Find-PodmanCli) })
    $Podman = Find-PodmanCli
  }
  if ($Podman) {
    if (Test-CliOk $Podman @('info') 6) { Ok (Get-Texte 'inst.s5.alt_ok' @{ engine = 'Podman'; path = $Podman }) }
    else { Attention (Get-Texte 'inst.s5.alt_stopped' @{ engine = 'Podman'; path = $Podman }) }
  } else {
    [void](Echec (Get-Texte 'inst.s5.alt_missing' @{ engine = 'Podman' }))
  }
} elseif ($ChosenEngine -eq 'nerdctl') {
  $Nerdctl = Find-NerdctlCli
  if ($Nerdctl) {
    if (Test-CliOk $Nerdctl @('info') 6) { Ok (Get-Texte 'inst.s5.alt_ok' @{ engine = 'nerdctl'; path = $Nerdctl }) }
    else { Attention (Get-Texte 'inst.s5.alt_stopped' @{ engine = 'nerdctl'; path = $Nerdctl }) }
  } else {
    [void](Echec (Get-Texte 'inst.s5.alt_missing' @{ engine = 'nerdctl (Rancher Desktop)' }))
  }
} elseif ($ChosenEngine -eq 'custom') {
  if ($CustomCli) {
    Ok (Get-Texte 'inst.s5.alt_ok' @{ engine = 'custom'; path = $CustomCli })
  } else {
    [void](Echec (Get-Texte 'inst.s5.alt_missing' @{ engine = 'custom CLI' }))
  }
}

# 6: Install program files & write chosen engine / tunnel config
Titre (Get-Texte 'inst.s6.title')
$skipRepoCopy = ($NativeExe -and ($ChosenEngine -eq 'none'))
if (-not $Verifier) {
  $App = Ensure-WritableDir $App @((Join-Path $HOME 'rebound-mcp\app'), (Join-Path $env:TEMP 'rebound-mcp\app'))
  $easyDir = Ensure-WritableDir $ChosenConfigDir @((Join-Path $Base 'config'), (Join-Path $HOME '.easy-mcp'))
  $ChosenConfigDir = $easyDir
  $env:REBOUND_MCP_HOME = $ChosenConfigDir
  $portablePtrFile = Join-Path $App 'rebound-home.txt'
  if ($ChosenConfigDir.TrimEnd('\','/') -ine $defaultCfgDir.TrimEnd('\','/')) {
    try {
      New-Item -ItemType Directory -Force -Path $ptrDir -ErrorAction Stop | Out-Null
      [IO.File]::WriteAllText($ptrFile, $ChosenConfigDir + "`n", [Text.UTF8Encoding]::new($false))
    } catch {}
    try {
      [IO.File]::WriteAllText($portablePtrFile, $ChosenConfigDir + "`n", [Text.UTF8Encoding]::new($false))
    } catch {}
  } else {
    if (Test-Path -LiteralPath $ptrFile) { Remove-Item -LiteralPath $ptrFile -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $portablePtrFile) { Remove-Item -LiteralPath $portablePtrFile -Force -ErrorAction SilentlyContinue }
  }
  if ($NativeExe -and (Split-Path $NativeExe) -ine $App) {
    $destExe = Join-Path $App 'rebound-mcp.exe'
    try {
      Copy-Item -LiteralPath $NativeExe -Destination $destExe -Force -ErrorAction Stop
      $NativeExe = $destExe
    } catch {
      [void](Echec "Could not copy native binary to $destExe (close running rebound-mcp first): $($_.Exception.Message)")
    }
  }

  if (-not $skipRepoCopy) {
    $skipNames = @('installer', 'INSTALLER.cmd', '.git', '.github', 'medias', 'jury', 'archives', 'anciens-raccourcis', 'rust', 'nul')
    Get-ChildItem -LiteralPath $Paquet -Force | Where-Object { $skipNames -notcontains $_.Name } | ForEach-Object {
      try { Copy-Item -LiteralPath $_.FullName -Destination $App -Recurse -Force -ErrorAction Stop } catch {
        Attention "Skipped copy of $($_.Name): $($_.Exception.Message)"
      }
    }
    $icoSrc = Join-Path $Paquet 'rust\icone.ico'
    if (Test-Path -LiteralPath $icoSrc) {
      New-Item -ItemType Directory -Force -Path (Join-Path $App 'rust') -ErrorAction SilentlyContinue | Out-Null
      Copy-Item -LiteralPath $icoSrc -Destination (Join-Path $App 'rust\icone.ico') -Force -ErrorAction SilentlyContinue
    }
    $cfgDir = Join-Path $App 'bac-a-sable'
    New-Item -ItemType Directory -Force -Path $cfgDir -ErrorAction SilentlyContinue | Out-Null
    $cfgFichier = Join-Path $cfgDir 'config.json'
    if (-not (Test-Path -LiteralPath $cfgFichier) -and (Test-Path -LiteralPath (Join-Path $cfgDir 'config.exemple.json'))) {
      Copy-Item -LiteralPath (Join-Path $cfgDir 'config.exemple.json') -Destination $cfgFichier -Force
    }
    if (Test-Path -LiteralPath $cfgFichier) {
      $Cfg = Get-Content -LiteralPath $cfgFichier -Raw | ConvertFrom-Json
      $Cfg | Add-Member -Force moteur $ChosenEngine
      $Cfg | Add-Member -Force binaireConteneur $CustomCli
      [IO.File]::WriteAllText($cfgFichier, ($Cfg | ConvertTo-Json -Depth 10) + "`n", [Text.UTF8Encoding]::new($false))
    }
  } else {
    $sbStandalone = Join-Path $ChosenConfigDir 'sandbox.json'
    $sbObj = if (Test-Path -LiteralPath $sbStandalone) { try { Get-Content -LiteralPath $sbStandalone -Raw | ConvertFrom-Json } catch { [pscustomobject]@{} } } else { [pscustomobject]@{} }
    $sbObj | Add-Member -Force moteur $ChosenEngine
    $sbObj | Add-Member -Force binaireConteneur $CustomCli
    [IO.File]::WriteAllText($sbStandalone, ($sbObj | ConvertTo-Json -Depth 10) + "`n", [Text.UTF8Encoding]::new($false))
  }

  # Save chosen tunnel & golden comfort defaults into chosen config directory
  $easyPath = Join-Path $easyDir 'config.json'
  $easyObj = if (Test-Path -LiteralPath $easyPath) { try { Get-Content -LiteralPath $easyPath -Raw | ConvertFrom-Json } catch { [pscustomobject]@{} } } else { [pscustomobject]@{} }
  $easyObj | Add-Member -Force tunnel $ChosenTunnel
  if (-not $easyObj.PSObject.Properties['trustMode'] -or -not $easyObj.trustMode) {
    $easyObj | Add-Member -Force trustMode 'undoable'
  }
  if (-not $easyObj.PSObject.Properties['ui'] -or -not $easyObj.ui) {
    $easyObj | Add-Member -Force ui ([pscustomobject]@{ trayIcon = $true })
  }
  [IO.File]::WriteAllText($easyPath, ($easyObj | ConvertTo-Json -Depth 10) + "`n", [Text.UTF8Encoding]::new($false))
}
if ($skipRepoCopy) {
  Ok (Get-Texte 'inst.s6.native_direct_ok' @{ path = $App })
  Ok (Get-Texte 'inst.paths.cfg_ok' @{ path = $ChosenConfigDir })
} else {
  $cfgFichier = Join-Path $App 'bac-a-sable\config.json'
  if (-not (Test-Path -LiteralPath $cfgFichier)) {
    if ($Verifier) { Attention (Get-Texte 'inst.s6.fail') } else { [void](Echec (Get-Texte 'inst.s6.fail')) }
  } else {
    $Cfg = Get-Content -LiteralPath $cfgFichier -Raw | ConvertFrom-Json
    $Port = if ($Cfg.port) { $Cfg.port } else { 9494 }
    $Travail = [Environment]::ExpandEnvironmentVariables($Cfg.dossierTravail)
    if (-not $Verifier -and $Travail) { New-Item -ItemType Directory -Force -Path $Travail -ErrorAction SilentlyContinue | Out-Null }
    Ok (Get-Texte 'inst.s6.ok_app' @{ path = $App })
    Ok (Get-Texte 'inst.s6.ok_work' @{ path = $Travail })
  }
}

# 7: Tunnel setup (Tailscale / Cloudflare / Local)
Titre (Get-Texte 'inst.s7.title')
if ($ChosenTunnel -eq 'cloudflare') {
  Ok (Get-Texte 'inst.s7.cf_info')
} elseif ($ChosenTunnel -eq 'none') {
  Ok (Get-Texte 'inst.s7.local_info')
} else {
  $Tailscale = Find-TailscaleCli
  if (-not $Tailscale) {
    if ($Verifier) { Attention (Get-Texte 'inst.s7.missing') } else { [void](Echec (Get-Texte 'inst.s7.fail')) }
  } else {
    $etatTs = $null
    try { $etatTs = (& $Tailscale status --json 2>$null | Out-String | ConvertFrom-Json).BackendState } catch {}
    if ($etatTs -ne 'Running') {
      if ($Verifier) { Attention (Get-Texte 'inst.s7.missing') } else {
        Info (Get-Texte 'inst.s7.info')
        $t = Sortie-Avec-Delai $Tailscale @('login', '--timeout=5s') 10
        if ($t -match '(https://login\.tailscale\.com/\S+)') { Start-Process $Matches[1] } else { Start-Process 'https://login.tailscale.com/start' }
        Geste (Get-Texte 'inst.s7.gesture')
        $ok = $false
        for ($i = 0; $i -lt 100 -and -not $ok; $i++) { Start-Sleep 3; try { $ok = ((& $Tailscale status --json 2>$null | Out-String | ConvertFrom-Json).BackendState -eq 'Running') } catch {} }
        if (-not $ok) { [void](Echec (Get-Texte 'inst.s7.fail')) } else { Ok (Get-Texte 'inst.s7.ok') }
      }
    } else {
      Ok (Get-Texte 'inst.s7.ok')
    }
    if (-not (Fait 'funnel') -and -not $Verifier) {
      $env:Path = "$(Split-Path $Tailscale);$env:Path"
      $t = Sortie-Avec-Delai $Tailscale @('funnel', '--bg', "$Port") 20
      if ($t -match 'not enabled' -and $t -match '(https://login\.tailscale\.com/\S+)') {
        Start-Process $Matches[1]
        Geste (Get-Texte 'inst.s7.funnel_gesture')
        Entree
        $t = Sortie-Avec-Delai $Tailscale @('funnel', '--bg', "$Port") 20
      }
      if ($t -notmatch 'https://\S+\.ts\.net') {
        Write-Host $t
        [void](Echec (Get-Texte 'inst.s7.funnel_fail'))
      } else {
        & $Tailscale funnel reset 2>&1 | Out-Null
        Marquer 'funnel'
        Ok (Get-Texte 'inst.s7.funnel_ok')
      }
    } elseif ($Verifier) {
      if (Fait 'funnel') { Ok (Get-Texte 'inst.s7.funnel_ok') } else { Attention (Get-Texte 'inst.s7.funnel_missing') }
    } else {
      Ok (Get-Texte 'inst.s7.funnel_ok')
    }
  }
}

# 8: Security checks (skipped in native Direct mode where repo files are not copied)
if (-not $skipRepoCopy) {
  Titre (Get-Texte 'inst.s8.title')
  if (Fait 'tests') { Ok (Get-Texte 'inst.s8.done') }
  elseif ($Verifier) { Attention (Get-Texte 'inst.s8.pending') }
  else {
    $nodeBin = Get-Command node -ErrorAction SilentlyContinue
    if ($nodeBin -and (Test-Path -LiteralPath (Join-Path $App 'test-durci.js'))) {
      Push-Location $App
      Info (Get-Texte 'inst.s8.srv_info')
      $r1 = & node test-durci.js 2>&1 | Out-String
      $r2 = & node test-multi.js 2>&1 | Out-String
      Pop-Location
      if ($r1 -match 'ECHEC|FAIL' -or ([regex]::Matches($r1, '(?m)^OK ')).Count -lt 15) { Write-Host $r1; [void](Echec (Get-Texte 'inst.s8.srv_fail')) }
      elseif ($r2 -match 'ECHEC|FAIL') { Write-Host $r2; [void](Echec (Get-Texte 'inst.s8.multi_fail')) }
      else { Ok (Get-Texte 'inst.s8.srv_ok') }
    }
    if ($ChosenEngine -eq 'docker' -and (Find-DockerCli) -and (Get-Command pwsh -ErrorAction SilentlyContinue)) {
      Info (Get-Texte 'inst.s8.box_info')
      & pwsh -NoProfile -File (Join-Path $App 'bac-a-sable\tester.ps1')
      if ($LASTEXITCODE -ne 0) { [void](Echec (Get-Texte 'inst.s8.box_fail')) } else { Ok (Get-Texte 'inst.s8.box_ok') }
    } else {
      Info (Get-Texte 'inst.s8.skip_direct')
    }
    Marquer 'tests'
  }
}

# 9: Desktop shortcut (prefers native Rust binary, falls back to pwsh web UI)
Titre (Get-Texte 'inst.s9.title')
$InstalledNative = if ($NativeExe -and (Test-Path -LiteralPath $NativeExe)) { $NativeExe } else { Find-NativeExe $App }
if (-not $Verifier) {
  $ws = New-Object -ComObject WScript.Shell
  $l = $ws.CreateShortcut((Join-Path $Bureau 'rebound-mcp.lnk'))
  $icoPath = Join-Path $App 'rust\icone.ico'
  if ($InstalledNative) {
    $l.TargetPath = $InstalledNative
    $l.Arguments = ''
    $l.WorkingDirectory = Split-Path $InstalledNative
    $l.IconLocation = if (Test-Path $icoPath) { $icoPath } else { $InstalledNative }
    $l.Save()
    Ok (Get-Texte 'inst.s9.ok_native')
  } elseif (Get-Command pwsh -ErrorAction SilentlyContinue) {
    $pw = (Get-Command pwsh).Source
    $l.TargetPath = $pw
    $l.Arguments = "-NoProfile -STA -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$(Join-Path $App 'interface\serveur.ps1')`""
    $l.WorkingDirectory = Join-Path $App 'interface'
    if (Test-Path $icoPath) { $l.IconLocation = $icoPath }
    $l.Save()
    . (Join-Path $App 'superviseur\logique.ps1')
    [void](Set-DemarrageWindows $true)
    Start-Process $pw -ArgumentList '-NoProfile', '-STA', '-WindowStyle', 'Hidden', '-ExecutionPolicy', 'Bypass', '-File', "`"$(Join-Path $App 'superviseur\superviseur.ps1')`""
    Ok (Get-Texte 'inst.s9.ok')
  } else {
    Attention (Get-Texte 'inst.detect.pwsh_missing')
  }
} else {
  Ok (Get-Texte 'inst.s9.ok')
}

# 10: Optional live AI connector test (only if Docker + Tailscale and user wants to test now)
if (-not $Verifier -and $ChosenEngine -eq 'docker' -and $ChosenTunnel -eq 'funnel' -and (Get-Command pwsh -ErrorAction SilentlyContinue)) {
  Titre (Get-Texte 'inst.s10.title')
  if (Fait 'gemini') { Ok (Get-Texte 'inst.s10.done') }
  elseif (OuiNon (Get-Texte 'inst.s10.ask_now') $false) {
    Info (Get-Texte 'inst.s10.starting')
    & pwsh -NoProfile -File (Join-Path $App 'bac-a-sable\allumer.ps1') -SansPause
    if (-not (Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)) { [void](Echec (Get-Texte 'inst.s10.start_fail')) }
    else {
      if (Fait 'gemini-possible') {
        Attention (Get-Texte 'inst.s10.warn')
        Start-Process 'https://gemini.google.com/customize/connectors'
      }
      Geste (Get-Texte 'inst.s10.gesture1')
      Info (Get-Texte 'inst.s10.wait_dns')
      Entree
      $preuve = Join-Path $Travail (Get-Texte 'inst.s10.proof_file')
      Remove-Item $preuve -ErrorAction SilentlyContinue
      Geste (Get-Texte 'inst.s10.gesture2')
      Write-Host (Get-Texte 'inst.s10.prompt_line') -ForegroundColor White
      Info (Get-Texte 'inst.s10.allow_info')
      Info (Get-Texte 'inst.s10.waiting')
      $vu = $false
      for ($i = 0; $i -lt 100 -and -not $vu; $i++) { Start-Sleep 3; $vu = (Test-Path $preuve) }
      if (-not $vu) { [void](Echec (Get-Texte 'inst.s10.fail')) }
      else { Ok (Get-Texte 'inst.s10.ok' @{ text = (Get-Content $preuve -Raw).Trim() }); Marquer 'gemini' }
      Titre (Get-Texte 'inst.stop_title')
      & pwsh -NoProfile -File (Join-Path $App 'bac-a-sable\eteindre.ps1') -SansPause
    }
  } else {
    Info (Get-Texte 'inst.s10.skip_now')
  }
}

# 11: Optional Google Drive sync
if ($Cfg -and -not $Verifier) {
  Titre (Get-Texte 'inst.s11.title')
  if ($Cfg.drive.distant) { Ok (Get-Texte 'inst.s11.configured' @{ remote = $Cfg.drive.distant }) }
  elseif (OuiNon (Get-Texte 'inst.s11.ask') $false) {
    [void](Installer-Paquet 'Rclone.Rclone' 'rclone' { [bool](Get-Command rclone -ErrorAction SilentlyContinue) })
    if (Get-Command rclone -ErrorAction SilentlyContinue) {
      $argsCfg = @('config', 'create', 'bac', 'drive', 'scope=drive', 'config_is_local=true')
      Info (Get-Texte 'inst.s11.key_info1')
      Info (Get-Texte 'inst.s11.key_info2')
      if (OuiNon (Get-Texte 'inst.s11.ask_key') $true) {
        Start-Process (Join-Path $Paquet (Get-Texte 'inst.guide_ref'))
        Start-Process 'https://console.cloud.google.com'
        $id = Read-Host (Get-Texte 'inst.s11.paste_id')
        $sec = Read-Host (Get-Texte 'inst.s11.paste_secret')
        if ($id -and $sec) { $argsCfg += "client_id=$id", "client_secret=$sec" }
      }
      Geste (Get-Texte 'inst.s11.gesture')
      & rclone @argsCfg
      & rclone mkdir 'bac:bac-a-sable'
      if ($LASTEXITCODE -ne 0) { [void](Echec (Get-Texte 'inst.s11.fail')) }
      else {
        $Cfg.drive.distant = 'bac:bac-a-sable'
        [IO.File]::WriteAllText($cfgFichier, ($Cfg | ConvertTo-Json -Depth 10) + "`n", [Text.UTF8Encoding]::new($false))
        Ok (Get-Texte 'inst.s11.ok')
      }
    }
  } else { Info (Get-Texte 'inst.s11.skip') }
}

$guideName = Get-Texte 'inst.desktop_guide_name'
if (-not $Verifier) {
  $workDisp = if ($Travail) { $Travail } else { Join-Path $HOME 'rebound-sandbox\work' }
  $mode = Get-Texte 'inst.desktop_guide' @{ work = $workDisp; log = $LogFichier }
  [IO.File]::WriteAllText((Join-Path $Bureau $guideName), $mode + "`r`n", [Text.UTF8Encoding]::new($true))
}
Titre (Get-Texte 'inst.done_title')
Info (Get-Texte 'inst.done_info' @{ name = $guideName })
if (-not $Verifier -and $InstalledNative -and (OuiNon (Get-Texte 'inst.done_launch_ask') $true)) {
  Start-Process $InstalledNative
}
try { Stop-Transcript | Out-Null } catch {}
if (-not $Verifier) { Read-Host "`n  $(Get-Texte 'inst.press_enter_close')" }
