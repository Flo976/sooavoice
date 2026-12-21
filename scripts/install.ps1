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

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
#>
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
if (-not (Test-Path (Join-Path $dest 'llama\cpu\llama-server.exe'))) {
    Write-Host "Correcteur : llama-server absent (seule la correction simple s'appliquera). Pour l'ajouter :"
    Write-Host "  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\paquet-llama.ps1 -Stage `"$dest`""
}
Write-Host ""
Write-Host "Installé dans $dest"
Write-Host "Lancer : `"$dest\sooavoice.exe`""
Write-Host "Démarrage avec Windows : l'activer depuis le menu de CETTE copie (clic droit sur l'icône)."
