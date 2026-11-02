<#
.SYNOPSIS
  Essai de bout en bout du mode réunion sur fichiers, sans micro ni visio :
  réunion synthétique n° 1 (3 voix + « Moi ») → passe finale, WER, attribution, durée, puis
  mémorisation des trois voix → réunion n° 2 (mêmes voix + une voix inconnue) → reconnaissance.

.DESCRIPTION
  Fabrique les réunions avec scripts\make-reunion-tts.ps1 si besoin, puis appelle
  `sooavoice.exe reunion-fichier`. Tout est écrit sous testdata\reunion-out (non versionné) :
  transcriptions dans testdata\reunion-out\transcriptions, empreintes de test (chiffrées) dans
  testdata\reunion-out\voix — jamais dans les dossiers réels de l'utilisateur.
  -Heure : ajoute la réunion n° 1 répétée 12 fois (~1 h) pour mesurer la durée de la passe finale.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\essai-reunion.ps1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\essai-reunion.ps1 -Heure -Faisceau 1
#>
param(
    [switch]$Heure,
    [int]$Faisceau = 0   # 0 = réglage de la configuration
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $repo 'target\release\sooavoice.exe'
if (-not (Test-Path $exe)) { throw "exe introuvable : $exe (lancer scripts\build.ps1)" }
$out = Join-Path $repo 'testdata\reunion-out'
$make = Join-Path $PSScriptRoot 'make-reunion-tts.ps1'
$sets = @('1', '2')
if ($Heure) { $sets += '1-x12' }
foreach ($s in $sets) {
    if (-not (Test-Path (Join-Path $out "$s\reference.json"))) {
        if ($s -eq '1-x12') { & $make -Dialogue 1 -Repeat 12 } else { & $make -Dialogue $s }
    }
}
$common = @('--sortie', (Join-Path $out 'transcriptions'))
if ($Faisceau -gt 0) { $common += @('--faisceau', "$Faisceau") }
$voix = Join-Path $out 'voix'
if (Test-Path $voix) { Remove-Item -Recurse -Force $voix }

Write-Host "`n=== Réunion 1 : passe finale, puis mémorisation des trois voix ==="
& $exe reunion-fichier (Join-Path $out '1\micro.wav') (Join-Path $out '1\systeme.wav') --titre 'Réunion synthétique 1' `
    --reference (Join-Path $out '1\reference.json') --empreintes $voix --memoriser 's1=Julie,s2=Paul,s3=Hortense' @common
Write-Host "`n=== Réunion 2 : reconnaissance (Zira = voix inconnue) ==="
& $exe reunion-fichier (Join-Path $out '2\micro.wav') (Join-Path $out '2\systeme.wav') --titre 'Réunion synthétique 2' `
    --reference (Join-Path $out '2\reference.json') --empreintes $voix @common
if ($Heure) {
    Write-Host "`n=== Réunion d'une heure : durée de la passe finale ==="
    & $exe reunion-fichier (Join-Path $out '1-x12\micro.wav') (Join-Path $out '1-x12\systeme.wav') --titre 'Réunion synthétique 1 h' `
        --reference (Join-Path $out '1-x12\reference.json') --empreintes (Join-Path $out 'voix-vide') @common
}
