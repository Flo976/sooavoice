<#
.SYNOPSIS
  Installe Sooavoice (kit d'essai, version sans carte graphique) sur un PC Windows 10/11 64 bits.

.DESCRIPTION
  À lancer depuis le dossier du kit déplié. Sans droits administrateur, sans rien compiler.
  1. vérifie le PC (Windows 64 bits x64, processeur AVX2, place sur le disque) ;
  2. vérifie l'empreinte SHA-256 de chaque fichier du kit (empreintes.txt) ;
  3. copie les fichiers dans %LOCALAPPDATA%\Programs\Sooavoice ;
  4. télécharge les modèles (reconnaissance de la parole et voix, environ 320 Mo) dans
     %LOCALAPPDATA%\Sooavoice\models, taille et SHA-256 vérifiés ;
  5. fait un essai complet sans micro : la voix écrit une phrase dans un fichier son, la
     reconnaissance la relit.
  Ne lance pas Sooavoice, n'active pas le démarrage avec Windows, ne touche à aucun réglage.
  Relançable sans risque : un modèle déjà en place et correct n'est pas retéléchargé.
  Code de sortie : 0 tout est vérifié ; 1 échec (le motif est affiché).

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File installer.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File installer.ps1 -Verifier
#>
param(
    [switch]$Verifier  # ne copie et ne télécharge rien : refait seulement l'essai de l'étape 5
)
$ErrorActionPreference = 'Stop'
$kit = $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\Sooavoice'
$modeles = Join-Path $env:LOCALAPPDATA 'Sooavoice\models'
$exe = Join-Path $dest 'sooavoice.exe'

function Arret($motif) {
    Write-Host ""
    Write-Host "ÉCHEC : $motif" -ForegroundColor Red
    exit 1
}
# Toute erreur imprévue (fichier verrouillé, disque plein…) finit aussi par « ÉCHEC : motif ».
trap { Arret "$($_.Exception.Message) (ligne $($_.InvocationInfo.ScriptLineNumber))" }

# ------------------------------------------------------------------ 1. le PC
if (-not $Verifier) {
    # PROCESSOR_ARCHITEW6432 : architecture réelle quand ce PowerShell est lui-même en 32 bits.
    $archi = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if (-not [Environment]::Is64BitOperatingSystem -or $archi -ne 'AMD64') {
        Arret "il faut Windows 64 bits sur processeur Intel ou AMD (x64) ; ici : $archi."
    }
    if ([Environment]::OSVersion.Version.Major -lt 10) { Arret "il faut Windows 10 ou 11." }
    # PF_AVX2_INSTRUCTIONS_AVAILABLE = 40 : la reconnaissance de la parole est compilée pour AVX2.
    # Simple avertissement : ce contrôle peut être bloqué (PC d'entreprise) ou ignoré d'un ancien
    # Windows 10. Sans AVX2, c'est l'essai de l'étape 5 qui échoue, avec ce motif.
    try {
        $k32 = Add-Type -Name K32 -Namespace SooavoiceKit -PassThru -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool IsProcessorFeaturePresent(uint f);'
        if (-not $k32::IsProcessorFeaturePresent(40)) { Write-Host "Attention : Windows ne signale pas les instructions AVX2 sur ce processeur ; l'essai final tranchera." -ForegroundColor Yellow }
    } catch { Write-Host "Contrôle AVX2 impossible ici ; l'essai final tranchera." }
    $lecteur = (Get-Item -LiteralPath $env:LOCALAPPDATA).PSDrive
    if ($lecteur -and $null -ne $lecteur.Free -and $lecteur.Free -lt 1GB) { Arret "moins de 1 Go libre sur le lecteur $($lecteur.Name): (il en faut 1)." }
    foreach ($outil in 'curl.exe', 'tar.exe') {
        if (-not (Test-Path (Join-Path $env:SystemRoot "System32\$outil"))) { Arret "$outil manque dans Windows (il faut Windows 10 version 1803 ou plus récent)." }
    }
    Write-Host "PC : conforme."

    # -------------------------------------------------------------- 2. le kit
    $liste = Join-Path $kit 'empreintes.txt'
    if (-not (Test-Path -LiteralPath $liste)) { Arret "empreintes.txt manque : le kit n'a pas été déplié en entier." }
    $fichiers = @()
    foreach ($ligne in Get-Content -LiteralPath $liste) {
        if ($ligne -notmatch '^([0-9a-f]{64})  (.+)$') { continue }
        $nom = $matches[2]; $attendu = $matches[1]
        $chemin = Join-Path $kit $nom
        if (-not (Test-Path -LiteralPath $chemin)) { Arret "$nom manque dans le kit." }
        if ((Get-FileHash -Algorithm SHA256 -LiteralPath $chemin).Hash.ToLower() -ne $attendu) { Arret "$nom est abîmé ou modifié (empreinte différente) : retélécharger le kit." }
        $fichiers += $nom
    }
    if ($fichiers -notcontains 'sooavoice.exe') { Arret "sooavoice.exe n'est pas dans empreintes.txt." }
    Write-Host "Kit : $($fichiers.Count) fichiers vérifiés."

    # -------------------------------------------------------------- 3. la copie
    $actif = Get-Process -Name sooavoice -ErrorAction SilentlyContinue | Where-Object {
        try { $_.Path -and $_.Path.StartsWith($dest, [StringComparison]::OrdinalIgnoreCase) } catch { $false }
    }
    if ($actif) { Arret "Sooavoice tourne déjà depuis $dest : le quitter (clic droit sur son icône > Quitter), puis relancer." }
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    foreach ($nom in $fichiers) {
        $vers = Join-Path $dest $nom
        Copy-Item -Force -LiteralPath (Join-Path $kit $nom) -Destination $vers
        # Un kit reçu par Internet porte la marque « fichier téléchargé » : on la retire de la copie.
        Unblock-File -LiteralPath $vers
    }
    Write-Host "Copié dans : $dest"

    # -------------------------------------------------------------- 4. les modèles
    New-Item -ItemType Directory -Force -Path $modeles | Out-Null
    $whisper = 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main'
    $vad     = 'https://huggingface.co/ggml-org/whisper-vad/resolve/main'
    $ttsrel  = 'https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models'
    # Mêmes fichiers et mêmes empreintes que scripts\fetch-models.ps1 du dépôt.
    $simples = @(
        @{ Name = 'ggml-small-q5_1.bin';    Base = $whisper; Size = 190085487; Sha = 'ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb' }
        @{ Name = 'ggml-silero-v6.2.0.bin'; Base = $vad;     Size = 885098;    Sha = '2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987' }
    )
    $archives = @(
        @{ Name = 'sherpa-onnx-supertonic-3-tts-int8-2026-05-11'; Base = $ttsrel; Size = 128774318; Sha = '82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427'
           Fichiers = @('duration_predictor.int8.onnx', 'text_encoder.int8.onnx', 'vector_estimator.int8.onnx', 'vocoder.int8.onnx', 'tts.json', 'unicode_indexer.bin', 'voice.bin') }
    )
    function Test-Modele($chemin, $m) {
        if (-not (Test-Path $chemin)) { return $false }
        if ((Get-Item $chemin).Length -ne $m.Size) { return $false }
        return ((Get-FileHash -Algorithm SHA256 $chemin).Hash.ToLower() -eq $m.Sha)
    }
    function Get-Verifie($chemin, $url, $m) {
        Write-Host "Téléchargement de $($m.Name) ($([math]::Round($m.Size / 1MB)) Mo, plusieurs minutes possibles, sans affichage)..."
        $tmp = "$chemin.part"
        # Reste d'un essai précédent : complet, on le garde tel quel ; trop gros, on repart de zéro.
        $deja = if (Test-Path $tmp) { (Get-Item $tmp).Length } else { 0 }
        if ($deja -gt $m.Size) { Remove-Item $tmp; $deja = 0 }
        if ($deja -ne $m.Size) {
        # -sS : pas de barre de progression (illisible dans un journal), les erreurs restent affichées.
        # Une connexion qui cale plus d'une minute est abandonnée (la relance reprend).
        & (Join-Path $env:SystemRoot 'System32\curl.exe') -sS -L --fail --retry 3 --connect-timeout 30 --speed-limit 1000 --speed-time 60 -C - -o $tmp $url
        if ($LASTEXITCODE -ne 0) { Arret "téléchargement de $($m.Name) impossible (connexion Internet ? pare-feu ? proxy ?). Relancer reprend où il s'est arrêté." }
        }
        Move-Item -Force $tmp $chemin
        if (-not (Test-Modele $chemin $m)) { Remove-Item $chemin; Arret "$($m.Name) : taille ou empreinte incorrecte après téléchargement. Relancer le retélécharge en entier." }
    }
    foreach ($m in $simples) {
        $chemin = Join-Path $modeles $m.Name
        if (Test-Modele $chemin $m) { Write-Host "Modèle déjà en place : $($m.Name)"; continue }
        Get-Verifie $chemin "$($m.Base)/$($m.Name)" $m
        Write-Host "Modèle vérifié : $($m.Name)"
    }
    $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
    foreach ($m in $archives) {
        $dossier = Join-Path $modeles $m.Name
        $marque = Join-Path $dossier '.archive-sha256'
        # En place = marque correcte ET tous les fichiers que la voix charge (un antivirus a pu en retirer).
        $complet = (Test-Path $marque) -and (([string](Get-Content -Raw $marque)).Trim() -eq $m.Sha)
        foreach ($f in $m.Fichiers) { if (-not (Test-Path (Join-Path $dossier $f))) { $complet = $false } }
        if ($complet) { Write-Host "Modèle déjà en place : $($m.Name)"; continue }
        $arc = Join-Path $modeles "$($m.Name).tar.bz2"
        if (-not (Test-Modele $arc $m)) { Get-Verifie $arc "$($m.Base)/$($m.Name).tar.bz2" $m }
        # Chaque entrée doit rester sous <Name>/ (ni chemin absolu, ni « .. »).
        $entrees = & $tar -tf $arc
        if ($LASTEXITCODE -ne 0) { Arret "archive illisible : $($m.Name)." }
        $hors = @($entrees | Where-Object { -not ($_ -eq "$($m.Name)/" -or $_.StartsWith("$($m.Name)/")) -or $_ -match '(^|[\\/])\.\.([\\/]|$)' })
        if ($hors.Count -gt 0) { Arret "archive refusée, entrée hors de son dossier : $($hors[0])." }
        if (Test-Path $dossier) { Remove-Item -Recurse -Force $dossier }
        & $tar -xf $arc -C $modeles
        if ($LASTEXITCODE -ne 0) { Arret "extraction impossible : $($m.Name)." }
        Set-Content -Path $marque -Value $m.Sha -Encoding ascii
        Remove-Item $arc
        Write-Host "Modèle vérifié : $($m.Name)"
    }
}

# ------------------------------------------------------------------ 5. l'essai
if (-not (Test-Path $exe)) { Arret "$exe est absent : lancer d'abord l'installation (sans -Verifier)." }
$ErrorActionPreference = 'Continue'
$version = (& $exe --version 2>$null | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or -not $version) { Arret "sooavoice.exe ne démarre pas (code $LASTEXITCODE). Un antivirus l'a peut-être bloqué." }
# -1073741795 = instruction illégale : le processeur n'a pas AVX2.
function Motif-Code($code) { if ($code -eq -1073741795) { "ce processeur n'a pas les instructions AVX2 (processeur d'avant 2013-2015)" } else { "code $code" } }
Write-Host "Version : $version"

$son = Join-Path $env:TEMP "sooavoice-essai-$PID.wav"
$phrase = 'Bonjour, ceci est un essai de la voix.'
$sortie = (& $exe voix-essai $phrase --wav $son 2>&1 | Out-String)
if ($LASTEXITCODE -ne 0 -or -not (Test-Path $son)) { Write-Host $sortie; Arret "la voix n'a pas pu écrire le fichier son ($(Motif-Code $LASTEXITCODE))." }
if ($sortie -match 'Supertonic indisponible') { Remove-Item $son; Arret "le modèle de voix n'est pas chargé (voix de Windows prise à la place) : relancer l'installation." }
Write-Host "Voix : fichier son écrit."

$journal = Join-Path $env:TEMP "sooavoice-essai-$PID.txt"
$texte = (& $exe transcribe $son 2>$journal | Out-String).Trim()
$code = $LASTEXITCODE
$details = if (Test-Path $journal) { (Get-Content $journal | Out-String).Trim() } else { '' }
Remove-Item $son, $journal -ErrorAction SilentlyContinue
if ($code -ne 0) { Write-Host $details; Arret "la reconnaissance de la parole a échoué ($(Motif-Code $code))." }
Write-Host "Reconnaissance : « $texte »"
if ($texte -notmatch '(?i)essai') { Arret "la reconnaissance n'a pas retrouvé la phrase dite (mot « essai » attendu)." }

Write-Host ""
Write-Host "Sooavoice est installé et vérifié : $exe" -ForegroundColor Green
exit 0
