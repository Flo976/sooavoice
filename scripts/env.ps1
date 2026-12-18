<#
.SYNOPSIS
  Pose l'environnement de compilation complet (MSVC, CMake/Ninja, LLVM, CUDA, cargo).
  À dot-sourcer : . "$PSScriptRoot\env.ps1" [-Cpu]
  Tous les chemins sont explicites : les processus Windows lancés depuis WSL
  n'héritent pas toujours du PATH Windows à jour.
#>
param([switch]$Cpu, [switch]$Vulkan)
$ErrorActionPreference = 'Stop'

# --- Chemins des outils (à ajuster ici si une version change) ---
$vcvars    = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat'
$cudaPath  = 'C:\Program Files\NVIDIA GPU Computing Toolkit\CUDA\v13.1'
$llvmBin   = 'C:\Program Files\LLVM\bin'
$cargoBin  = Join-Path $env:USERPROFILE '.cargo\bin'
$vsCmake   = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin'
$vsNinja   = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja'
$cmakeBin  = if (Test-Path 'C:\Program Files\CMake\bin\cmake.exe') { 'C:\Program Files\CMake\bin' } else { $vsCmake }

foreach ($p in @($vcvars, $llvmBin, $cargoBin, $cmakeBin, $vsNinja)) {
    if (-not (Test-Path $p)) { throw "Outil introuvable : $p" }
}

# --- Import de l'environnement MSVC (vcvars64) dans ce processus PowerShell ---
$envDump = & cmd.exe /c "`"$vcvars`" >nul 2>&1 && set"
if ($LASTEXITCODE -ne 0) { throw "vcvars64.bat a échoué" }
foreach ($line in $envDump) {
    if ($line -match '^([^=]+)=(.*)$') {
        [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process')
    }
}

$prepend = @($cargoBin, $cmakeBin, $vsNinja, $llvmBin)
if ($Vulkan) {
    # Backend Vulkan (Radeon, Arc) : SDK Vulkan (winget install KhronosGroup.VulkanSDK), sans CUDA.
    # Version figée : le glslc des SDK 1.4.370 refuse des shaders de whisper.cpp 1.8.3
    # (« RoundingModeRTE … specified multiple times »), et ggml ne se lie alors plus.
    $sdk = Get-Item 'C:\VulkanSDK\1.4.335.0' -ErrorAction SilentlyContinue
    if (-not $sdk) { throw 'SDK Vulkan 1.4.335.0 introuvable : winget install KhronosGroup.VulkanSDK --version 1.4.335.0' }
    $env:VULKAN_SDK = $sdk.FullName
    $prepend += @("$($sdk.FullName)\Bin")
} elseif (-not $Cpu) {
    if (-not (Test-Path $cudaPath)) { throw "CUDA introuvable : $cudaPath" }
    $env:CUDA_PATH = $cudaPath
    $env:CUDA_TOOLKIT_ROOT_DIR = $cudaPath
    $env:CudaToolkitDir = $cudaPath
    # RTX 5070 Ti = Blackwell grand public, sm_120
    # Architectures CUDA : celle de cette machine par défaut ; scripts\package.ps1 en demande plusieurs.
    $env:CMAKE_CUDA_ARCHITECTURES = if ($env:SOOAVOICE_CUDA_ARCH) { $env:SOOAVOICE_CUDA_ARCH } else { '120' }
    $prepend += @("$cudaPath\bin", "$cudaPath\bin\x64")
}
$env:PATH = (($prepend + @($env:PATH)) -join ';')
$env:LIBCLANG_PATH = $llvmBin
# nvcc (CUDA 13.1) passe le chemin de TEMP SANS guillemets à cl.exe : avec
# « C:\Users\Florent Didelot\... » la compilation échoue en silence (code 2).
# On impose donc un dossier temporaire sans espace.
# C:\ProgramData est lisible par tous les comptes locaux : le dossier est réservé à
# l'utilisateur courant (plus SYSTEM et Administrateurs) à sa création.
$buildRoot = 'C:\ProgramData\sooavoice-build'
$buildTmp = Join-Path $buildRoot 'tmp'
if (-not (Test-Path $buildRoot)) {
    New-Item -ItemType Directory -Force -Path $buildRoot | Out-Null
}
$acl = (& icacls.exe $buildRoot) -join ' '
if ($acl -match 'BUILTIN\\(Users|Utilisateurs)') {
    & icacls.exe $buildRoot /inheritance:r /grant:r "$($env:USERNAME):(OI)(CI)F" '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Null
}
New-Item -ItemType Directory -Force -Path $buildTmp | Out-Null
$env:TEMP = $buildTmp
$env:TMP = $buildTmp
# Ninja : pas besoin de l'intégration CUDA de MSBuild (absente des Build Tools)
$env:CMAKE_GENERATOR = 'Ninja'

