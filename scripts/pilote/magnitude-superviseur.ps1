# Superviseur Magnitude pour le mode pilote de Sooavoice.
#
# Lancé caché à l'ouverture de session par la tâche planifiée \Sooavoice\Magnitude
# (conhost.exe --headless). Boucle sans fin :
#   1. vérifie que le service Magnitude répond (GET /health -> state._tag == Ready),
#      sinon démarre `magnitude serve` (chemin stable, jamais ~/.magnitude/cli/<version>) ;
#   2. vérifie que le modèle choisi (modele.txt) est chargé ; ne lance `models load`
#      que si sa résidence est Idle, Unloaded, Stopped ou absente (jamais s'il est Ready,
#      Resident, Loading ou Starting) ;
#   3. attend qu'il soit Ready, le réchauffe (1 jeton, reasoning_effort none) ;
#   4. écrit %LOCALAPPDATA%\Sooavoice\pilote\status.json ; revérifie toutes les 30 s.
#
# Il n'arrête jamais Magnitude et ne décharge jamais de modèle.

$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'

$ModeleParDefaut = 'hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf'
$Mag     = Join-Path $env:LOCALAPPDATA 'Programs\Magnitude CLI\magnitude.exe'
$Base    = 'http://127.0.0.1:10100'
$Dossier = Join-Path $env:LOCALAPPDATA 'Sooavoice\pilote'
$Journal = Join-Path $Dossier 'magnitude-superviseur.log'
$Statut  = Join-Path $Dossier 'status.json'
$FichierModele = Join-Path $Dossier 'modele.txt'
$Periode = 30            # secondes entre deux vérifications
$AttenteService = 180    # secondes max pour que serve réponde
$AttenteModele = 900     # secondes max pour un chargement (à froid mesuré ~3 min 12 s)
$TailleMaxJournal = 2MB

New-Item -ItemType Directory -Force $Dossier | Out-Null

function Write-Journal([string]$m) {
    try {
        if ((Test-Path $Journal) -and (Get-Item $Journal).Length -gt $TailleMaxJournal) {
            Move-Item -Force $Journal "$Journal.1"
        }
        $ligne = '[{0}] {1}' -f (Get-Date -Format o), $m
        # BOM écrit seulement à la création : Get-Content de PowerShell 5.1 lit alors les accents.
        [IO.File]::AppendAllText($Journal, $ligne + "`r`n", (New-Object Text.UTF8Encoding($true)))
    } catch { }
}

function Get-ModeleChoisi {
    try {
        if (Test-Path $FichierModele) {
            $l = Get-Content $FichierModele -Encoding UTF8 |
                ForEach-Object { $_.Trim() } |
                Where-Object { $_ -and -not $_.StartsWith('#') } |
                Select-Object -First 1
            if ($l) { return $l }
        }
    } catch { Write-Journal "lecture de modele.txt impossible : $_" }
    return $ModeleParDefaut
}

# Écrit status.json en UTF-8 sans BOM, de façon atomique (fichier temporaire puis remplacement).
function Write-Statut([string]$etat, [string]$modele, $residence, [string]$detail = '') {
    try {
        $o = [ordered]@{
            magnitude      = $etat
            modele         = $modele
            residence      = $residence
            detail         = $detail
            maj            = (Get-Date -Format o)
            pid_superviseur = $PID
        }
        $json = $o | ConvertTo-Json -Compress
        $tmp = "$Statut.tmp"
        [IO.File]::WriteAllText($tmp, $json, (New-Object Text.UTF8Encoding($false)))
        Move-Item -Force $tmp $Statut
    } catch { Write-Journal "écriture de status.json impossible : $_" }
}

function Test-ServicePret {
    try { (Invoke-RestMethod "$Base/health" -TimeoutSec 3).state._tag -eq 'Ready' } catch { $false }
}

# Renvoie @{ Trouve; Acquisition; Residence; Initialisation } pour le modèle, ou $null si la liste échoue.
function Get-EtatModele([string]$modele) {
    try {
        $raw = & $Mag models list --json 2>$null | Out-String
        if (-not $raw.Trim()) { return $null }
        $j = $raw | ConvertFrom-Json
        $m = $j.models | Where-Object { $_.modelId -eq $modele } | Select-Object -First 1
        return @{
            Trouve         = [bool]$m
            Acquisition    = if ($m) { $m.acquisitionState._tag } else { $null }
            Residence      = if ($m) { $m.acquisitionState.residencyState._tag } else { $null }
            Initialisation = [bool]$j.initializing
        }
    } catch { return $null }
}

function Invoke-Rechauffage([string]$modele) {
    try {
        $corps = @{
            model = $modele
            messages = @(@{ role = 'user'; content = 'ping' })
            max_tokens = 1
            reasoning_effort = 'none'
        } | ConvertTo-Json -Depth 4
        $t = [Diagnostics.Stopwatch]::StartNew()
        Invoke-RestMethod "$Base/inference/v1/chat/completions" -Method Post -ContentType 'application/json' `
            -Body ([Text.Encoding]::UTF8.GetBytes($corps)) -TimeoutSec 180 | Out-Null
        Write-Journal ("modèle réchauffé en {0:N2} s" -f $t.Elapsed.TotalSeconds)
    } catch { Write-Journal "réchauffage échoué : $_" }
}

# Une seule instance du superviseur (tâche planifiée + lancement manuel, par exemple).
$creee = $false
$mutex = New-Object Threading.Mutex($true, 'Local\SooavoiceMagnitudeSuperviseur', [ref]$creee)
if (-not $creee) {
    Write-Journal "un autre superviseur tourne déjà (pid $PID quitte)"
    exit 0
}

if (-not (Test-Path $Mag)) {
    Write-Journal "magnitude.exe introuvable : $Mag"
    Write-Statut 'service-down' (Get-ModeleChoisi) $null 'magnitude.exe introuvable'
}

Write-Journal "démarrage du superviseur (pid $PID), modèle $(Get-ModeleChoisi)"
$dernierEtat = ''

while ($true) {
    $modele = Get-ModeleChoisi

    # 1. Service Magnitude
    if (-not (Test-ServicePret)) {
        $enCours = Get-CimInstance Win32_Process -Filter "Name='magnitude-service.exe'" -ErrorAction SilentlyContinue
        if (-not $enCours -and (Test-Path $Mag)) {
            Write-Journal 'service absent : lancement de magnitude serve'
            Write-Statut 'starting' $modele $null 'lancement de magnitude serve'
            try {
                # -NoNewWindow : serve hérite de la console cachée (conhost --headless).
                Start-Process -FilePath $Mag -ArgumentList 'serve' -NoNewWindow | Out-Null
            } catch { Write-Journal "lancement de serve échoué : $_" }
        } else {
            Write-Statut 'starting' $modele $null 'service en démarrage'
        }
        $limite = (Get-Date).AddSeconds($AttenteService)
        # status.json rafraîchi à chaque tour : Sooavoice l'ignore au-delà de 120 s (superviseur
        # présumé mort) ; un démarrage plus long doit rester « starting ».
        while ((Get-Date) -lt $limite -and -not (Test-ServicePret)) {
            Start-Sleep 2
            Write-Statut 'starting' $modele $null 'service en démarrage'
        }
        if (-not (Test-ServicePret)) {
            Write-Journal "service toujours indisponible après $AttenteService s"
            Write-Statut 'service-down' $modele $null "service indisponible après $AttenteService s"
            $dernierEtat = 'service-down'
            Start-Sleep $Periode
            continue
        }
        Write-Journal 'service Magnitude prêt'
    }

    # 2. Modèle
    $e = Get-EtatModele $modele
    $limite = (Get-Date).AddSeconds(60)
    while ($e -and $e.Initialisation -and (Get-Date) -lt $limite) { Start-Sleep 2; $e = Get-EtatModele $modele }

    if (-not $e) {
        if ($dernierEtat -ne 'list-failed') { Write-Journal 'models list --json a échoué' }
        $dernierEtat = 'list-failed'
        Start-Sleep $Periode
        continue
    }
    if (-not $e.Trouve -or $e.Acquisition -ne 'Installed') {
        $d = if ($e.Trouve) { "modèle non installé (acquisition=$($e.Acquisition))" } else { 'modèle inconnu de Magnitude' }
        if ($dernierEtat -ne 'model-missing') { Write-Journal "$d : $modele" }
        Write-Statut 'model-missing' $modele $e.Residence $d
        $dernierEtat = 'model-missing'
        Start-Sleep $Periode
        continue
    }

    if ($e.Residence -eq 'Ready') {
        if ($dernierEtat -ne 'ready') { Write-Journal "modèle prêt (déjà chargé, aucun rechargement) : $modele" }
        Write-Statut 'ready' $modele $e.Residence
        $dernierEtat = 'ready'
        Start-Sleep $Periode
        continue
    }

    # Pas prêt : on ne charge que si la résidence est Idle, Unloaded, Stopped (état final,
    # vu après une éviction par Magnitude) ou absente.
    $r = $e.Residence
    if (-not $r -or $r -eq 'Idle' -or $r -eq 'Unloaded' -or $r -eq 'Stopped') {
        Write-Journal "chargement du modèle (résidence=$(if ($r) { $r } else { 'absente' })) : $modele"
        Write-Statut 'loading' $modele $r 'chargement demandé'
        try {
            $sortie = & $Mag models load $modele --json 2>&1 | Out-String
            Write-Journal ("models load : " + ($sortie.Trim() -replace '\s+', ' '))
        } catch { Write-Journal "models load échoué : $_" }
    } else {
        Write-Journal "modèle en cours ($r) : attente sans relancer de chargement"
    }
    Write-Statut 'loading' $modele $r
    $dernierEtat = 'loading'

    $limite = (Get-Date).AddSeconds($AttenteModele)
    do {
        Start-Sleep 5
        $e = Get-EtatModele $modele
        $r = if ($e) { $e.Residence } else { $null }
        # Chargement à froid : ~3 min 12 s, plus que les 120 s de fraîcheur de status.json.
        if ($r -ne 'Ready') { Write-Statut 'loading' $modele $r }
    } while ($r -ne 'Ready' -and (Get-Date) -lt $limite)

    if ($r -ne 'Ready') {
        Write-Journal "modèle pas prêt après $AttenteModele s (résidence=$r)"
        Write-Statut 'model-failed' $modele $r "pas prêt après $AttenteModele s"
        $dernierEtat = 'model-failed'
        Start-Sleep 60
        continue
    }

    Write-Journal 'modèle chargé, réchauffage'
    Write-Statut 'loading' $modele $r 'réchauffage'
    Invoke-Rechauffage $modele
    Write-Statut 'ready' $modele 'Ready'
    $dernierEtat = 'ready'
    Start-Sleep $Periode
}
