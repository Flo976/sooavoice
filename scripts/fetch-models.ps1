<#
.SYNOPSIS
  Télécharge les modèles dans %LOCALAPPDATA%\Sooavoice\models et vérifie taille + SHA-256.

.DESCRIPTION
  Fichiers simples (ggml, ONNX) posés à plat ; archives .tar.bz2 (voix du pilote) vérifiées puis
  extraites dans un sous-dossier du même nom, marqué par `.archive-sha256` (l'archive est ensuite
  supprimée). Toute entrée d'archive hors de ce sous-dossier fait refuser l'extraction.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1 -Candidates
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1 -Correcteur auto
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1 -Correcteur 4B -CorrecteurSeul
#>
param(
    [switch]$Candidates,  # télécharge aussi les variantes comparées lors des mesures
    # Modèle du correcteur (« Amboary », correction auto) : 2B (1,3 Go, processeur ou circuit
    # intégré), 4B (2,7 Go, carte NVIDIA), auto (réglage [correcteur] de config.toml, puis la carte,
    # comme l'appli)
    [ValidateSet('auto', '2B', '4B')][string]$Correcteur,
    [switch]$CorrecteurSeul  # avec -Correcteur : rien d'autre (modèles de la dictée non vérifiés)
)
$ErrorActionPreference = 'Stop'
$dest = Join-Path $env:LOCALAPPDATA 'Sooavoice\models'
New-Item -ItemType Directory -Force -Path $dest | Out-Null

$whisper = 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main'
$vad     = 'https://huggingface.co/ggml-org/whisper-vad/resolve/main'
$seg     = 'https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/main'
$spk     = 'https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf'   # révision figée : le fichier CAM++ a changé sur main (décembre 2026)
$ttsrel  = 'https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models'
$qwen2b  = 'https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/main'
$qwen4b  = 'https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main'

# Nom, URL de base, taille (octets), SHA-256 (valeurs de l'API Hugging Face, LFS)
$models = @(
    # Modèle GPU principal
    @{ Name = 'ggml-large-v3-turbo.bin';      Base = $whisper; Size = 1624555275; Sha = '1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69' }
    # Modèle CPU de secours
    @{ Name = 'ggml-small-q5_1.bin';          Base = $whisper; Size = 190085487;  Sha = 'ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb' }
    # VAD Silero (format ggml, utilisé par whisper.cpp)
    @{ Name = 'ggml-silero-v6.2.0.bin';       Base = $vad;     Size = 885098;     Sha = '2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987' }
    # Mode réunion : segmentation pyannote 3.0 (ONNX, sherpa-onnx), enregistré sous un nom explicite
    @{ Name = 'pyannote-segmentation-3-0.onnx'; Src = 'model.onnx'; Base = $seg; Size = 5992913; Sha = '220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079' }
    # Mode réunion : empreinte de locuteur 3D-Speaker CAM++ (diarisation et empreintes mémorisées)
    @{ Name = '3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx'; Base = $spk; Size = 28281164; Sha = 'aa3cfc16963a10586a9393f5035d6d6b57e98d358b347f80c2a30bf4f00ceba2' }
)
# Archives .tar.bz2 extraites dans <dest>\<Name>\ (taille et SHA-256 publiés par la release GitHub)
$archives = @(
    # Voix du pilote : Supertonic-3 int8, 31 langues dont le français, 10 voix, 44,1 kHz,
    # modèle sous licence BigScience OpenRAIL-M (usage commercial permis, restrictions d'usage).
    @{ Name = 'sherpa-onnx-supertonic-3-tts-int8-2026-05-11'; Base = $ttsrel; Size = 128774318; Sha = '82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427' }
)
if ($Candidates) {
    $models += @(
        @{ Name = 'ggml-large-v3-turbo-q5_0.bin'; Base = $whisper; Size = 574041195; Sha = '394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2' }
        @{ Name = 'ggml-large-v3-turbo-q8_0.bin'; Base = $whisper; Size = 874188075; Sha = '317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1' }
        @{ Name = 'ggml-base.bin';                Base = $whisper; Size = 147951465; Sha = '60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe' }
        @{ Name = 'ggml-base-q5_1.bin';           Base = $whisper; Size = 59707625;  Sha = '422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898' }
        # Empreintes de locuteur comparées pour le mode réunion
        @{ Name = 'wespeaker_en_voxceleb_resnet34_LM.onnx'; Base = $spk; Size = 26530550; Sha = 'e9848563da86f263117134dfd7ad63c92355b37de492b55e325400c9d9c39012' }
        @{ Name = '3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx'; Base = $spk; Size = 39593761; Sha = '1a331345f04805badbb495c775a6ddffcdd1a732567d5ec8b3d5749e3c7a5e4b' }
    )
}

if ($CorrecteurSeul) {
    if (-not $Correcteur) { throw '-CorrecteurSeul demande -Correcteur (auto, 2B ou 4B).' }
    $models = @()
    $archives = @()
}

# Correcteur : Qwen3.5 Q4_K_M (Apache-2.0), taille et SHA-256 de l'API Hugging Face (LFS).
# auto : d'abord le réglage [correcteur] de %APPDATA%\Sooavoice\config.toml, comme l'appli
# (src/correct.rs, choisir_palier) : modele = l'un des deux fichiers -> celui-là ; autre fichier ->
# rien ; materiel = "sans-modele" -> rien ; "cpu" -> 2B. Puis la carte : NVIDIA -> 4B, sinon 2B.
# Le nom WMI ne dit pas tout (circuit intégré, sonde de l'appli sans résultat) : l'appli prend
# alors l'autre modèle livré s'il est seul présent (plan_autre_modele), jamais rien de plus.
if ($Correcteur -eq 'auto') {
    $materiel = 'auto'
    $modele = ''
    $cfg = Join-Path $env:APPDATA 'Sooavoice\config.toml'
    if (Test-Path $cfg) {
        $section = ''
        foreach ($l in (Get-Content -Encoding UTF8 $cfg)) {
            if ($l -match '^\s*\[([^\]]+)\]') { $section = $Matches[1].Trim(); continue }
            if ($section -ne 'correcteur') { continue }
            if ($l -match '^\s*materiel\s*=\s*"([^"]*)"') { $materiel = $Matches[1].Trim().ToLower() }
            if ($l -match '^\s*modele\s*=\s*"([^"]*)"') { $modele = $Matches[1].Trim() }
        }
    }
    $cartes = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    $nomModele = if ($modele) { Split-Path -Leaf $modele } else { '' }
    if ($nomModele -eq 'Qwen3.5-2B-Q4_K_M.gguf') { $Correcteur = '2B' }
    elseif ($nomModele -eq 'Qwen3.5-4B-Q4_K_M.gguf') { $Correcteur = '4B' }
    elseif ($nomModele) { $Correcteur = '' ; Write-Host "Réglage modele : fichier choisi à la main ($nomModele), rien à télécharger pour le correcteur." }
    elseif (@('sans-modele', 'sans-modèle', 'sans_modele', 'aucun') -contains $materiel) { $Correcteur = '' ; Write-Host "Réglage materiel = $materiel : rien à télécharger pour le correcteur." }
    elseif (@('cpu', 'processeur') -contains $materiel) { $Correcteur = '2B' }
    elseif ($cartes -match 'NVIDIA') { $Correcteur = '4B' }
    else { $Correcteur = '2B' }
    if ($Correcteur) { Write-Host "Réglage materiel = $materiel ; carte graphique : $($cartes -join ', ') -> correcteur $Correcteur" }
}
if ($Correcteur -eq '2B') {
    $models += @{ Name = 'Qwen3.5-2B-Q4_K_M.gguf'; Base = $qwen2b; Size = 1280835840; Sha = 'aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223' }
} elseif ($Correcteur -eq '4B') {
    $models += @{ Name = 'Qwen3.5-4B-Q4_K_M.gguf'; Base = $qwen4b; Size = 2740937888; Sha = '00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4' }
}

function Test-Model($path, $m) {
    if (-not (Test-Path $path)) { return $false }
    if ((Get-Item $path).Length -ne $m.Size) { return $false }
    return ((Get-FileHash -Algorithm SHA256 $path).Hash.ToLower() -eq $m.Sha)
}

# Télécharge $url vers $path (reprise par .part), puis vérifie taille + SHA-256.
function Get-Verified($path, $url, $m) {
    Write-Host "Téléchargement $($m.Name) ($([math]::Round($m.Size / 1MB)) Mo)..."
    $tmp = "$path.part"
    & curl.exe -L --fail --retry 3 -C - -o $tmp $url
    if ($LASTEXITCODE -ne 0) { Write-Warning "Échec du téléchargement : $($m.Name)"; return $false }
    Move-Item -Force $tmp $path
    if (Test-Model $path $m) { return $true }
    Write-Warning "Taille ou SHA-256 incorrect : $($m.Name)"
    Remove-Item $path
    return $false
}

$failed = 0
foreach ($m in $models) {
    $path = Join-Path $dest $m.Name
    if (Test-Model $path $m) { Write-Host "OK (déjà présent) $($m.Name)"; continue }
    $src = if ($m.Src) { $m.Src } else { $m.Name }
    if (Get-Verified $path "$($m.Base)/$src" $m) { Write-Host "OK (vérifié) $($m.Name)" } else { $failed++ }
}

# tar de Windows (bsdtar : .tar.bz2 natif, refuse les chemins absolus) ; pas celui de Git.
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
foreach ($m in $archives) {
    $dir = Join-Path $dest $m.Name
    $marker = Join-Path $dir '.archive-sha256'
    if ((Test-Path $marker) -and ((Get-Content -Raw $marker).Trim() -eq $m.Sha)) {
        Write-Host "OK (déjà extrait) $($m.Name)"; continue
    }
    $arc = Join-Path $dest "$($m.Name).tar.bz2"
    if (-not (Test-Model $arc $m)) {
        if (-not (Get-Verified $arc "$($m.Base)/$($m.Name).tar.bz2" $m)) { $failed++; continue }
    }
    # Chaque entrée doit rester sous <Name>/ (ni chemin absolu, ni « .. »).
    $entries = & $tar -tf $arc
    if ($LASTEXITCODE -ne 0) { Write-Warning "Archive illisible : $($m.Name)"; $failed++; continue }
    $bad = @($entries | Where-Object { -not ($_ -eq "$($m.Name)/" -or $_.StartsWith("$($m.Name)/")) -or $_ -match '(^|[\\/])\.\.([\\/]|$)' })
    if ($bad.Count -gt 0) { Write-Warning "Entrée hors du dossier $($m.Name) : $($bad[0])"; $failed++; continue }
    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    & $tar -xf $arc -C $dest
    if ($LASTEXITCODE -ne 0) { Write-Warning "Échec de l'extraction : $($m.Name)"; $failed++; continue }
    Set-Content -Path $marker -Value $m.Sha -Encoding ascii
    Remove-Item $arc
    Write-Host "OK (vérifié, extrait) $($m.Name)"
}
Write-Host "Modèles dans : $dest"
exit $failed
