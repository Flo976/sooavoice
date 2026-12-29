<#
.SYNOPSIS
  Fabrique l'installateur Windows : target\installateur\Sooavoice-Setup-<version>.exe et son .sha256.
  Avec -Vulkan : Sooavoice-Setup-<version>-vulkan.exe, pour les cartes Radeon et Arc.

.DESCRIPTION
  1. Compile en release pour toutes les cartes NVIDIA que CUDA 13 connaît (RTX 20 à 50), et non
     pour la seule carte de cette machine comme scripts\build.ps1.
  2. Rassemble l'exe, ses DLL (cuBLAS, sherpa-onnx, ONNX Runtime, exécution Visual C++), le script
     des modèles et les licences dans target\paquet.
  2 bis. Ajoute llama-server du correcteur (llama.cpp b13559 officiel, Vulkan et processeur) dans
     target\paquet\llama : archives vérifiées par SHA-256, réduites au nécessaire
     (scripts\paquet-llama.ps1, archives gardées dans target\llama-b13559).
  3. Lance Inno Setup (installer\sooavoice.iss). L'installer : winget install JRSoftware.InnoSetup

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1 -SansCompilation
#>
param(
    [switch]$SansCompilation,
    [switch]$Vulkan   # variante pour cartes Radeon et Arc : backend Vulkan, sans les DLL NVIDIA
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo

$env:SOOAVOICE_CUDA_ARCH = '75;80;86;89;120'
. (Join-Path $PSScriptRoot 'env.ps1') -Vulkan:$Vulkan
# Dossiers à part : cargo ne voit pas changer SOOAVOICE_CUDA_ARCH et reprendrait la compilation de
# build.ps1, faite pour la seule carte de cette machine.
$targetDir = if ($Vulkan) { 'target\vulkan' } else { 'target\cuda' }
$suffix = if ($Vulkan) { '-vulkan' } else { '' }

$version = (Select-String -Path (Join-Path $repo 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw 'version introuvable dans Cargo.toml' }

if (-not $SansCompilation) {
    $cargoArgs = @('build', '--release', '--target-dir', $targetDir)
    if ($Vulkan) { $cargoArgs += @('--no-default-features', '--features', 'vulkan') }
    & "$cargoBin\cargo.exe" @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw 'compilation en échec' }
}
if (-not $Vulkan) {
    $cache = Get-ChildItem (Join-Path $repo "$targetDir\release\build\whisper-rs-sys-*\out\build\CMakeCache.txt") -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $cache -or -not (Select-String -Path $cache.FullName -SimpleMatch "=$($env:SOOAVOICE_CUDA_ARCH)" -Quiet)) {
        throw "compilation CUDA faite pour d'autres cartes que $($env:SOOAVOICE_CUDA_ARCH) : supprimer $targetDir et relancer"
    }
}

$rel = Join-Path $repo "$targetDir\release"
$stage = Join-Path $repo "target\paquet$suffix"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'scripts') | Out-Null

# cuBLAS vient du CUDA Toolkit, le reste est posé par cargo à côté de l'exe.
$crt = Get-ChildItem 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT' |
    Sort-Object FullName | Select-Object -Last 1
if (-not $crt) { throw 'bibliothèques Visual C++ redistribuables introuvables' }
$files = @(
    (Join-Path $rel 'sooavoice.exe'),
    (Join-Path $rel 'sherpa-onnx-c-api.dll'),
    (Join-Path $rel 'onnxruntime.dll'),
    (Join-Path $rel 'onnxruntime_providers_shared.dll'),
    (Join-Path $crt.FullName 'msvcp140.dll'),
    (Join-Path $crt.FullName 'vcruntime140.dll'),
    (Join-Path $crt.FullName 'vcruntime140_1.dll'),
    (Join-Path $repo 'installer\LICENCES-TIERS.txt'),
    (Join-Path $repo 'LICENSE.md')
)
if (-not $Vulkan) {
    $files += @((Join-Path $cudaPath 'bin\x64\cublas64_13.dll'), (Join-Path $cudaPath 'bin\x64\cublasLt64_13.dll'))
}
foreach ($f in $files) {
    if (-not (Test-Path $f)) { throw "fichier manquant : $f" }
    Copy-Item -Force $f $stage
}
Copy-Item -Force (Join-Path $PSScriptRoot 'fetch-models.ps1') (Join-Path $stage 'scripts')
Copy-Item -Force (Join-Path $PSScriptRoot 'comparer.ps1') (Join-Path $stage 'scripts')
# Correcteur : llama-server dans llama\vulkan et llama\cpu (les deux variantes de l'installateur).
& (Join-Path $PSScriptRoot 'paquet-llama.ps1') -Stage $stage

$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe') |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup introuvable : winget install JRSoftware.InnoSetup' }
$out = Join-Path $repo 'target\installateur'
& $iscc /Qp "/DAppVersion=$version" "/DSuffixe=$suffix" "/DStage=$stage" "/O$out" (Join-Path $repo 'installer\sooavoice.iss')
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup en échec' }

$setup = Join-Path $out "Sooavoice-Setup-$version$suffix.exe"
$hash = (Get-FileHash -Algorithm SHA256 $setup).Hash.ToLower()
# ASCII sans BOM : lu tel quel par install.ps1 et par sha256sum.
[IO.File]::WriteAllText("$setup.sha256", "$hash  Sooavoice-Setup-$version$suffix.exe`n", (New-Object Text.ASCIIEncoding))
Write-Host ''
Write-Host "Installateur : $setup ($([math]::Round((Get-Item $setup).Length / 1MB)) Mo)"
Write-Host "SHA-256      : $hash"
