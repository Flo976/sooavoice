<#
.SYNOPSIS
  Compile Sooavoice (Windows natif, MSVC + CUDA) avec un environnement complet et explicite.

.DESCRIPTION
  Les processus Windows lancés depuis WSL n'héritent pas toujours du PATH Windows à jour :
  tous les chemins des outils sont donc posés explicitement ici.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Cpu
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Run -- transcribe test.wav
#>
param(
    [switch]$Cpu,        # compile sans CUDA (backend CPU seul)
    [switch]$DebugBuild, # profil debug au lieu de release
    [switch]$Run,        # cargo run au lieu de cargo build
    [switch]$Test,       # cargo test au lieu de cargo build
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

. (Join-Path $PSScriptRoot 'env.ps1') -Cpu:$Cpu

Set-Location $repo
$cargoArgs = @()
$cargoArgs += if ($Run) { 'run' } elseif ($Test) { 'test' } else { 'build' }
if (-not $DebugBuild) { $cargoArgs += '--release' }
if ($Cpu) { $cargoArgs += '--no-default-features' }
if ($Rest) { $cargoArgs += $Rest }

Write-Host "cargo $($cargoArgs -join ' ')"
& "$cargoBin\cargo.exe" @cargoArgs
$code = $LASTEXITCODE
if ($code -eq 0 -and -not $Cpu -and -not $Run -and -not $Test) {
    # cudart est lié statiquement, mais cuBLAS reste une DLL : on la copie à côté du .exe
    # pour qu'il démarre sans dépendre du PATH (environ 500 Mo, dossier target non versionné).
    $outDir = Join-Path $repo ('target\' + $(if ($DebugBuild) { 'debug' } else { 'release' }))
    foreach ($dll in @('cublas64_13.dll', 'cublasLt64_13.dll')) {
        $src = Join-Path $cudaPath "bin\x64\$dll"
        $dst = Join-Path $outDir $dll
        if (-not (Test-Path $dst) -or (Get-Item $dst).Length -ne (Get-Item $src).Length) {
            Copy-Item -Force $src $dst
            Write-Host "Copié : $dll"
        }
    }
}
exit $code
