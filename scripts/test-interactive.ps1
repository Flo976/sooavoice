<#
.SYNOPSIS
  Lance les tests (cargo test) DANS LA SESSION DE L'UTILISATEUR, sans fenêtre visible.

.DESCRIPTION
  Les processus Windows lancés depuis WSL tournent en session 0 (celle des services) :
  pas de bureau interactif, donc RegisterHotKey échoue (« Accès refusé »), GetForegroundWindow
  renvoie 0, SendInput ne touche aucune fenêtre et le presse-papiers n'est pas celui de l'utilisateur.

  Ce script compile les tests, puis les exécute dans la session interactive au moyen d'une tâche
  planifiée temporaire (/IT, utilisateur courant) qui lance le binaire de test caché (wscript,
  fenêtre de style 0). La tâche est supprimée à la fin ; la sortie est recopiée ici.

  ATTENTION : les tests marqués #[ignore] (avec -IncludeIgnored) agissent sur le vrai bureau
  (presse-papiers modifié puis restauré, etc.) : à lancer quand l'utilisateur est prévenu.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\test-interactive.ps1 -Filter win::
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\test-interactive.ps1 -Filter win::clipboard -IncludeIgnored
#>
param(
    [string]$Filter = 'win::',
    [switch]$IncludeIgnored,
    [switch]$NoCapture,   # affiche les eprintln! des tests
    [switch]$Cpu,
    [int]$TimeoutSec = 300
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

. (Join-Path $PSScriptRoot 'env.ps1') -Cpu:$Cpu
Set-Location $repo

# 1. Compilation des tests ; cargo indique le chemin du binaire sur stderr.
$cargoArgs = @('test', '--release', '--no-run')
if ($Cpu) { $cargoArgs += '--no-default-features' }
$ErrorActionPreference = 'Continue'
$out = & "$cargoBin\cargo.exe" @cargoArgs 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
$out | Where-Object { $_ -match 'error|Executable' } | ForEach-Object { Write-Host $_ }
if ($code -ne 0) { Write-Host ($out -join "`n"); exit $code }
$exeLine = $out | Where-Object { $_ -match 'Executable unittests src[\\/]main\.rs \((.+)\)' } | Select-Object -Last 1
if (-not ($exeLine -match '\((.+)\)')) { throw "binaire de test introuvable dans la sortie de cargo" }
$testExe = Join-Path $repo $matches[1]

# 2. Lanceur caché : cmd (PATH avec les DLL CUDA) piloté par wscript en fenêtre invisible.
$work = Join-Path $env:LOCALAPPDATA 'Sooavoice\interactive'
New-Item -ItemType Directory -Force -Path $work | Out-Null
if ($Filter -notmatch '^[A-Za-z0-9_:]*$') { throw "Filtre refusé : $Filter" }
$id = "$PID-$(Get-Date -Format 'HHmmss')"
$log = Join-Path $work "test-$id.log"
$done = Join-Path $work "test-$id.done"
$cmdFile = Join-Path $work "test-$id.cmd"
$vbsFile = Join-Path $work "test-$id.vbs"
$testArgs = @($Filter, '--test-threads=1')
if ($IncludeIgnored) { $testArgs += '--include-ignored' }
if ($NoCapture) { $testArgs += '--nocapture' }
$cudaBin = 'C:\Program Files\NVIDIA GPU Computing Toolkit\CUDA\v13.1\bin\x64'
@"
@echo off
chcp 65001 >nul
set "PATH=$repo\target\release;$cudaBin;%PATH%"
cd /d "$repo"
"$testExe" $($testArgs -join ' ') > "$log" 2>&1
echo %ERRORLEVEL% > "$done"
"@ | Set-Content -Encoding Ascii $cmdFile
"CreateObject(""WScript.Shell"").Run ""cmd.exe /c """"$cmdFile"""""", 0, True" | Set-Content -Encoding Ascii $vbsFile

# 3. Tâche planifiée interactive temporaire pour l'utilisateur courant.
$task = "Sooavoice-tests-$id"
$action = New-ScheduledTaskAction -Execute 'wscript.exe' -Argument "`"$vbsFile`""
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Seconds $TimeoutSec)
Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Settings $settings | Out-Null
try {
    Start-ScheduledTask -TaskName $task
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while (-not (Test-Path $done) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
    if (Test-Path $log) { Get-Content -Encoding UTF8 $log | ForEach-Object { Write-Host $_ } }
    if (-not (Test-Path $done)) { Write-Host "Délai dépassé ($TimeoutSec s)"; $rc = 124 }
    else { $rc = [int]((Get-Content $done | Select-Object -First 1).Trim()) }
}
finally {
    Unregister-ScheduledTask -TaskName $task -Confirm:$false -ErrorAction SilentlyContinue
    Remove-Item -Force -ErrorAction SilentlyContinue $cmdFile, $vbsFile, $log, $done
}
exit $rc
