<#
.SYNOPSIS
  Copie l'exécutable compilé et ses DLL CUDA dans un dossier stable :
  %LOCALAPPDATA%\Programs\Sooavoice (pas d'installeur, pas de droits administrateur).

.DESCRIPTION
  À lancer après scripts\build.ps1. Lancer Sooavoice depuis ce dossier plutôt que depuis
  target\release : un « cargo clean » ou une recompilation ne casse alors ni l'appli en cours
  d'usage ni le démarrage avec Windows (la clé Run désigne l'exe copié ici).
  cuBLAS (cublas64_13.dll, cublasLt64_13.dll, ~500 Mo) est chargé en différé : sans ces DLL l'appli
  démarre quand même, en CPU de secours.
  Mode réunion : sherpa-onnx-c-api.dll et SON onnxruntime.dll (+ providers_shared) doivent être à
  côté de l'exe (Windows a un autre onnxruntime.dll dans System32, incompatible). Sans elles, la
  dictée marche et la réunion est refusée avec un message.
  Refuse de copier si Sooavoice tourne depuis ce dossier (le quitter d'abord : menu > Quitter).
  Correcteur (« Amboary », correction auto) : pose aussi scripts\fetch-models.ps1 (la bulle
  « modèle absent » le cite) et llama-server dans llama\vulkan et llama\cpu, par
  scripts\paquet-llama.ps1 (archives officielles de llama.cpp, taille et SHA-256 figés ; environ
  59 Mo téléchargés si elles ne sont pas déjà dans target\llama-b13559). -SansLlama : ne pas les
  poser (seule la correction simple s'appliquera).

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1 -SansLlama
#>
param(
    [switch]$SansLlama  # ne pas poser llama-server (correcteur sans modèle)
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$src = Join-Path $repo 'target\release'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\Sooavoice'
$exe = Join-Path $src 'sooavoice.exe'
if (-not (Test-Path $exe)) { throw "exe introuvable : $exe (lancer scripts\build.ps1)" }
$running = Get-Process -Name sooavoice -ErrorAction SilentlyContinue | Where-Object {
    try { $_.Path -and $_.Path.StartsWith($dest, [StringComparison]::OrdinalIgnoreCase) } catch { $false }
}
if ($running) { throw "Sooavoice tourne depuis $dest : le quitter d'abord (menu > Quitter)." }
New-Item -ItemType Directory -Force -Path $dest | Out-Null
foreach ($f in @('sooavoice.exe', 'cublas64_13.dll', 'cublasLt64_13.dll', 'sherpa-onnx-c-api.dll', 'onnxruntime.dll', 'onnxruntime_providers_shared.dll')) {
    $from = Join-Path $src $f
    if (-not (Test-Path $from)) { Write-Host "Absent (ignoré) : $f"; continue }
    $to = Join-Path $dest $f
    if ((Test-Path $to) -and (Get-Item $to).Length -eq (Get-Item $from).Length -and (Get-Item $to).LastWriteTime -ge (Get-Item $from).LastWriteTime) {
        Write-Host "À jour : $f"
        continue
    }
    Copy-Item -Force $from $to
    Write-Host "Copié : $f"
}
# Correcteur : le script de téléchargement du modèle, cité par la bulle « modèle absent ».
$scripts = Join-Path $dest 'scripts'
New-Item -ItemType Directory -Force -Path $scripts | Out-Null
Copy-Item -Force (Join-Path $PSScriptRoot 'fetch-models.ps1') (Join-Path $scripts 'fetch-models.ps1')
Write-Host "Copié : scripts\fetch-models.ps1"
# Correcteur : llama-server (variantes Vulkan et processeur), vérifié par paquet-llama.ps1.
$llamaOk = (Test-Path (Join-Path $dest 'llama\cpu\llama-server.exe')) -and (Test-Path (Join-Path $dest 'llama\vulkan\llama-server.exe'))
if ($llamaOk) {
    Write-Host "À jour : llama\vulkan, llama\cpu (pour les remplacer : scripts\paquet-llama.ps1 -Stage `"$dest`")"
} elseif ($SansLlama) {
    Write-Host "Correcteur : llama-server non posé (-SansLlama) : seule la correction simple s'appliquera."
} else {
    try {
        & (Join-Path $PSScriptRoot 'paquet-llama.ps1') -Stage $dest
        Write-Host "Posé : llama\vulkan, llama\cpu"
    } catch {
        Write-Warning "Correcteur : llama-server non posé ($_) : seule la correction simple s'appliquera. Pour réessayer :"
        Write-Warning "  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\paquet-llama.ps1 -Stage `"$dest`""
    }
}
Write-Host ""
Write-Host "Installé dans $dest"
Write-Host "Lancer : `"$dest\sooavoice.exe`""
Write-Host "Démarrage avec Windows : l'activer dans CETTE copie (Ouvrir Sooavoice > Réglages > Démarrage)."
