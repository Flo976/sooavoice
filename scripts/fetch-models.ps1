<#
.SYNOPSIS
  Télécharge les modèles ggml dans %LOCALAPPDATA%\Sooavoice\models et vérifie taille + SHA-256.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1 -Candidates
#>
param(
    [switch]$Candidates  # télécharge aussi les variantes comparées lors des mesures
)
$ErrorActionPreference = 'Stop'
$dest = Join-Path $env:LOCALAPPDATA 'Sooavoice\models'
New-Item -ItemType Directory -Force -Path $dest | Out-Null

$whisper = 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main'
$vad     = 'https://huggingface.co/ggml-org/whisper-vad/resolve/main'

# Nom, URL de base, taille (octets), SHA-256 (valeurs de l'API Hugging Face, LFS)
$models = @(
    # Modèle GPU principal
    @{ Name = 'ggml-large-v3-turbo.bin';      Base = $whisper; Size = 1624555275; Sha = '1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69' }
    # Modèle CPU de secours
    @{ Name = 'ggml-small-q5_1.bin';          Base = $whisper; Size = 190085487;  Sha = 'ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb' }
    # VAD Silero (format ggml, utilisé par whisper.cpp)
    @{ Name = 'ggml-silero-v6.2.0.bin';       Base = $vad;     Size = 885098;     Sha = '2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987' }
)
if ($Candidates) {
    $models += @(
        @{ Name = 'ggml-large-v3-turbo-q5_0.bin'; Base = $whisper; Size = 574041195; Sha = '394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2' }
        @{ Name = 'ggml-large-v3-turbo-q8_0.bin'; Base = $whisper; Size = 874188075; Sha = '317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1' }
        @{ Name = 'ggml-base.bin';                Base = $whisper; Size = 147951465; Sha = '60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe' }
        @{ Name = 'ggml-base-q5_1.bin';           Base = $whisper; Size = 59707625;  Sha = '422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898' }
    )
}

function Test-Model($path, $m) {
    if (-not (Test-Path $path)) { return $false }
    if ((Get-Item $path).Length -ne $m.Size) { return $false }
    return ((Get-FileHash -Algorithm SHA256 $path).Hash.ToLower() -eq $m.Sha)
}

$failed = 0
foreach ($m in $models) {
    $path = Join-Path $dest $m.Name
    if (Test-Model $path $m) { Write-Host "OK (déjà présent) $($m.Name)"; continue }
    Write-Host "Téléchargement $($m.Name) ($([math]::Round($m.Size / 1MB)) Mo)..."
    $tmp = "$path.part"
    & curl.exe -L --fail --retry 3 -C - -o $tmp "$($m.Base)/$($m.Name)"
    if ($LASTEXITCODE -ne 0) { Write-Warning "Échec du téléchargement : $($m.Name)"; $failed++; continue }
    Move-Item -Force $tmp $path
    if (Test-Model $path $m) { Write-Host "OK (vérifié) $($m.Name)" }
    else { Write-Warning "Taille ou SHA-256 incorrect : $($m.Name)"; Remove-Item $path; $failed++ }
}
Write-Host "Modèles dans : $dest"
exit $failed
