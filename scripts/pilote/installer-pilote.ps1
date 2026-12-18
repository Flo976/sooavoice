# Installe (ou désinstalle) le démarrage automatique de Magnitude pour le mode pilote.
#
#   powershell -ExecutionPolicy Bypass -File scripts\pilote\installer-pilote.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\pilote\installer-pilote.ps1 -Desinstaller [-RestaurerReglages]
#
# Installation :
#   - copie magnitude-superviseur.ps1 dans %LOCALAPPDATA%\Sooavoice\pilote\ ;
#   - crée modele.txt (Qwen4 par défaut) s'il n'existe pas ;
#   - `magnitude memory set --vram-reserve 3G` (réglage enregistré, serve n'est pas relancé) ;
#   - "modelIdleTimeoutMinutes": null dans %USERPROFILE%\.magnitude\config.json (copie de
#     sauvegarde d'abord ; pris en compte au prochain démarrage de serve) ;
#   - tâche planifiée \Sooavoice\Magnitude (ouverture de session +15 s, cachée, sans admin).
#     Si l'enregistrement est refusé, repli sur une valeur HKCU Run « SooavoiceMagnitude ».
# Aucun admin requis. N'arrête jamais Magnitude.

param(
    [switch]$Desinstaller,
    [switch]$RestaurerReglages,   # avec -Desinstaller : remet vram-reserve à auto et retire modelIdleTimeoutMinutes
    [switch]$SansDemarrer         # ne pas lancer la tâche après l'installation
)

$ErrorActionPreference = 'Stop'

$Source   = Join-Path $PSScriptRoot 'magnitude-superviseur.ps1'
$Dossier  = Join-Path $env:LOCALAPPDATA 'Sooavoice\pilote'
$Script   = Join-Path $Dossier 'magnitude-superviseur.ps1'
$Modele   = Join-Path $Dossier 'modele.txt'
$Mag      = Join-Path $env:LOCALAPPDATA 'Programs\Magnitude CLI\magnitude.exe'
$ConfMag  = Join-Path $env:USERPROFILE '.magnitude\config.json'
$Conhost  = Join-Path $env:WINDIR 'System32\conhost.exe'
$PwSh     = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
$CheminTache = '\Sooavoice\'
$NomTache    = 'Magnitude'
$CleRun      = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$ValeurRun   = 'SooavoiceMagnitude'

$Qwen4 = 'hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf'
$Holo4 = 'hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf'

$Utf8SansBom = New-Object Text.UTF8Encoding($false)
$LigneCommande = "--headless `"$PwSh`" -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$Script`""

function Write-Etape([string]$m) { Write-Host "[pilote] $m" }

function Stop-Superviseur {
    # Arrête seulement le superviseur (et son conhost), jamais Magnitude.
    $ps = Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" |
        Where-Object { $_.CommandLine -like '*magnitude-superviseur.ps1*' }
    foreach ($p in $ps) {
        $parent = Get-CimInstance Win32_Process -Filter "ProcessId=$($p.ParentProcessId)" -ErrorAction SilentlyContinue
        Write-Etape "arrêt du superviseur pid $($p.ProcessId)"
        Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
        if ($parent -and $parent.Name -eq 'conhost.exe' -and $parent.CommandLine -like '*magnitude-superviseur.ps1*') {
            Stop-Process -Id $parent.ProcessId -Force -ErrorAction SilentlyContinue
        }
    }
}

# Lit config.json, applique $modif (scriptblock recevant l'objet), réécrit en UTF-8 sans BOM.
function Update-ConfigMagnitude([scriptblock]$modif) {
    if (-not (Test-Path $ConfMag)) {
        New-Item -ItemType Directory -Force (Split-Path $ConfMag) | Out-Null
        [IO.File]::WriteAllText($ConfMag, '{}', $Utf8SansBom)
    }
    $sauvegarde = "$ConfMag.avant-pilote-$(Get-Date -Format yyyyMMdd-HHmmss).bak"
    Copy-Item $ConfMag $sauvegarde
    Write-Etape "sauvegarde : $sauvegarde"
    $obj = [IO.File]::ReadAllText($ConfMag) | ConvertFrom-Json
    & $modif $obj
    $json = $obj | ConvertTo-Json -Depth 64
    $null = $json | ConvertFrom-Json   # contrôle : le résultat se relit
    $tmp = "$ConfMag.tmp"
    [IO.File]::WriteAllText($tmp, $json, $Utf8SansBom)
    Move-Item -Force $tmp $ConfMag
}

if ($Desinstaller) {
    Write-Etape 'désinstallation'
    $t = Get-ScheduledTask -TaskPath $CheminTache -TaskName $NomTache -ErrorAction SilentlyContinue
    if ($t) {
        Unregister-ScheduledTask -TaskPath $CheminTache -TaskName $NomTache -Confirm:$false
        Write-Etape "tâche $CheminTache$NomTache supprimée"
    }
    if (Get-ItemProperty $CleRun -Name $ValeurRun -ErrorAction SilentlyContinue) {
        Remove-ItemProperty $CleRun -Name $ValeurRun
        Write-Etape "valeur HKCU Run $ValeurRun supprimée"
    }
    Stop-Superviseur
    foreach ($f in @($Script, (Join-Path $Dossier 'status.json'))) {
        if (Test-Path $f) { Remove-Item -Force $f }
    }
    if ($RestaurerReglages) {
        if (Test-Path $Mag) { & $Mag memory set --vram-reserve auto }
        if (Test-Path $ConfMag) {
            Update-ConfigMagnitude { param($o) $o.PSObject.Properties.Remove('modelIdleTimeoutMinutes') }
            Write-Etape 'modelIdleTimeoutMinutes retiré (délai par défaut : 60 min au prochain serve)'
        }
    }
    Write-Etape "terminé (modele.txt et journaux conservés dans $Dossier ; Magnitude n'a pas été arrêté)"
    exit 0
}

# --- Installation ---
if (-not (Test-Path $Source)) { throw "script source introuvable : $Source" }
if (-not (Test-Path $Mag)) { throw "Magnitude CLI introuvable : $Mag" }

New-Item -ItemType Directory -Force $Dossier | Out-Null
# Copie avec BOM UTF-8 : Windows PowerShell 5.1 lit sinon les accents en ANSI.
$texte = [IO.File]::ReadAllText($Source)
[IO.File]::WriteAllText($Script, $texte, (New-Object Text.UTF8Encoding($true)))
Write-Etape "superviseur copié : $Script"

if (-not (Test-Path $Modele)) {
    $contenu = @(
        '# Modèle Magnitude chargé par le superviseur du mode pilote.',
        '# Seule la première ligne non vide et non commentée compte. Exemples :',
        "#   $Qwen4",
        "#   $Holo4",
        $Qwen4
    ) -join "`r`n"
    [IO.File]::WriteAllText($Modele, $contenu + "`r`n", $Utf8SansBom)
    Write-Etape "modele.txt créé (Qwen4)"
} else {
    Write-Etape "modele.txt existant conservé"
}

# Réserve de VRAM pour Whisper. Attention : `memory set` applique la limite à chaud et
# DÉCHARGE le modèle actif (constaté le 17/12/2026 : residency « releasing », UserStop) ;
# le superviseur le recharge ensuite (~3 min). On ne le lance donc que si la réserve
# n'est pas déjà de 3 Go.
$reserveVoulue = 3GB
$reserveActuelle = $null
try {
    $mem = & $Mag memory show --json 2>$null | Out-String | ConvertFrom-Json
    $reserveActuelle = $mem.limits.vram.reserveBytes
} catch { }
if ($reserveActuelle -eq $reserveVoulue) {
    Write-Etape 'réserve VRAM déjà à 3 Go : memory set non relancé'
} else {
    Write-Etape 'magnitude memory set --vram-reserve 3G (décharge le modèle actif, le superviseur le recharge)'
    & $Mag memory set --vram-reserve 3G
    if ($LASTEXITCODE -ne 0) { Write-Warning "memory set a renvoyé $LASTEXITCODE" }
}

# Pas de déchargement après 1 h d'inactivité (après memory set, qui réécrit aussi config.json).
Update-ConfigMagnitude {
    param($o)
    if ($o.PSObject.Properties['modelIdleTimeoutMinutes']) { $o.modelIdleTimeoutMinutes = $null }
    else { $o | Add-Member -NotePropertyName modelIdleTimeoutMinutes -NotePropertyValue $null }
}
Write-Etape '"modelIdleTimeoutMinutes": null écrit (effectif au prochain démarrage de serve)'

# Tâche planifiée.
$moi = "$env:USERDOMAIN\$env:USERNAME"
$enregistree = $false
try {
    $action = New-ScheduledTaskAction -Execute $Conhost -Argument $LigneCommande -WorkingDirectory $Dossier
    $declencheur = New-ScheduledTaskTrigger -AtLogOn -User $moi
    $declencheur.Delay = 'PT15S'   # Sooavoice (clé Run) prend sa VRAM d'abord
    $principal = New-ScheduledTaskPrincipal -UserId $moi -LogonType Interactive -RunLevel Limited
    $reglages = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
        -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable `
        -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -Priority 4
    Register-ScheduledTask -TaskPath $CheminTache -TaskName $NomTache -Action $action -Trigger $declencheur `
        -Principal $principal -Settings $reglages `
        -Description 'Sooavoice mode pilote : démarre Magnitude, charge et réchauffe le modèle (superviseur caché).' `
        -Force | Out-Null
    $enregistree = $true
    Write-Etape "tâche $CheminTache$NomTache enregistrée"
    if (Get-ItemProperty $CleRun -Name $ValeurRun -ErrorAction SilentlyContinue) {
        Remove-ItemProperty $CleRun -Name $ValeurRun   # ancien repli devenu inutile
    }
} catch {
    Write-Warning "enregistrement de la tâche refusé : $_"
}

if (-not $enregistree) {
    # Repli : lanceur caché dans HKCU Run (pas de relance automatique, mais le superviseur boucle).
    Set-ItemProperty $CleRun -Name $ValeurRun -Value "`"$Conhost`" $LigneCommande"
    Write-Etape "repli : valeur HKCU Run $ValeurRun écrite"
}

if (-not $SansDemarrer) {
    if ($enregistree) {
        Start-ScheduledTask -TaskPath $CheminTache -TaskName $NomTache
        Write-Etape 'tâche démarrée'
    } else {
        Start-Process -FilePath $Conhost -ArgumentList $LigneCommande -WindowStyle Hidden
        Write-Etape 'superviseur démarré'
    }
}
Write-Etape "état : $Dossier\status.json ; journal : $Dossier\magnitude-superviseur.log"
