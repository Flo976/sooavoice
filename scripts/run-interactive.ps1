<#
.SYNOPSIS
  Lance sooavoice.exe (une sous-commande) DANS LA SESSION DE L'UTILISATEUR, sans fenêtre de console,
  attend sa fin et recopie sa sortie.

.DESCRIPTION
  Les processus Windows lancés depuis WSL tournent en session 0 : pas de bureau, donc ni frappe
  simulée, ni premier plan, ni icône de notification. Ce script passe par une tâche planifiée
  temporaire (utilisateur courant, interactive) qui lance l'exe caché (wscript, fenêtre de style 0),
  puis supprime la tâche et les fichiers temporaires.

  -Detach : lance sans attendre (pour l'application elle-même) ; affiche le nom de la tâche et le
  fichier « .done » à surveiller ; le nettoyage se fait avec -Cleanup <id>.

  Les arguments sont vérifiés (lettres, chiffres, espaces, . - _ \ / : = , et accents seulement) :
  ils sont recopiés dans un .cmd, où & | < > ^ % " permettraient d'injecter des commandes.
  Les fichiers de travail (.cmd, .vbs, .log : la sortie peut contenir du texte transcrit) sont
  dans %LOCALAPPDATA%\Sooavoice\interactive, lisible par l'utilisateur seul.

.EXAMPLE
  scripts\run-interactive.ps1 -Arguments 'essai-saisie testdata\banc-tts\001.wav'
  scripts\run-interactive.ps1 -Arguments 'quitter'
  scripts\run-interactive.ps1 -Detach -Env 'SOOAVOICE_ESSAI_PLANTAGE_S=8'
#>
param(
    [string]$Arguments = '',
    [int]$TimeoutSec = 180,
    [switch]$Detach,
    [string]$Cleanup = '',
    # Variables d'environnement NOM=valeur (essais), même contrôle que les arguments.
    [string[]]$Env = @()
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$work = Join-Path $env:LOCALAPPDATA 'Sooavoice\interactive'
New-Item -ItemType Directory -Force -Path $work | Out-Null
$safe = '^[\p{L}\p{N} ._\-\\/:=,]*$'
if ($Arguments -notmatch $safe) { throw "Arguments refusés (caractères spéciaux) : $Arguments" }
foreach ($e in $Env) { if ($e -notmatch '^[A-Za-z_][A-Za-z0-9_]*=[\p{L}\p{N} ._\-\\/:,]*$') { throw "Variable refusée : $e" } }
if ($Cleanup -and $Cleanup -notmatch '^[0-9\-]+$') { throw "Identifiant invalide : $Cleanup" }

function Remove-Run([string]$id) {
    Unregister-ScheduledTask -TaskName "Sooavoice-run-$id" -Confirm:$false -ErrorAction SilentlyContinue
    foreach ($ext in @('cmd', 'vbs', 'log', 'done')) {
        Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $work "run-$id.$ext")
    }
}

if ($Cleanup) {
    $log = Join-Path $work "run-$Cleanup.log"
    if (Test-Path $log) { Get-Content -Encoding UTF8 $log | ForEach-Object { Write-Host $_ } }
    Remove-Run $Cleanup
    exit 0
}

$exe = Join-Path $repo 'target\release\sooavoice.exe'
if (-not (Test-Path $exe)) { throw "exe introuvable : $exe (lancer scripts\build.ps1)" }
$id = "$PID-$(Get-Date -Format 'HHmmssfff')"
$log = Join-Path $work "run-$id.log"
$done = Join-Path $work "run-$id.done"
$cmdFile = Join-Path $work "run-$id.cmd"
$vbsFile = Join-Path $work "run-$id.vbs"
$envLines = ($Env | ForEach-Object { "set `"$_`"" }) -join "`r`n"
@"
@echo off
chcp 65001 >nul
$envLines
cd /d "$repo"
"$exe" $Arguments > "$log" 2>&1
echo %ERRORLEVEL% > "$done"
"@ | Set-Content -Encoding UTF8 $cmdFile
# cmd.exe lit le .cmd dans la page de code OEM au départ : on retire le BOM éventuel.
$bytes = [IO.File]::ReadAllBytes($cmdFile)
if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF) { [IO.File]::WriteAllBytes($cmdFile, $bytes[3..($bytes.Length - 1)]) }
"CreateObject(""WScript.Shell"").Run ""cmd.exe /c """"$cmdFile"""""", 0, True" | Set-Content -Encoding Ascii $vbsFile

$task = "Sooavoice-run-$id"
$action = New-ScheduledTaskAction -Execute 'wscript.exe' -Argument "`"$vbsFile`""
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Seconds ([Math]::Max($TimeoutSec, 60)))
Register-ScheduledTask -TaskName $task -Action $action -Principal $principal -Settings $settings | Out-Null
Start-ScheduledTask -TaskName $task
if ($Detach) {
    Write-Output "id=$id"
    Write-Output "done=$done"
    exit 0
}
try {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while (-not (Test-Path $done) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
    if (Test-Path $log) { Get-Content -Encoding UTF8 $log | ForEach-Object { Write-Host $_ } }
    if (-not (Test-Path $done)) { Write-Host "Délai dépassé ($TimeoutSec s)"; $rc = 124 }
    else { $rc = [int]((Get-Content $done | Select-Object -First 1).Trim()) }
}
finally {
    Remove-Run $id
}
exit $rc
