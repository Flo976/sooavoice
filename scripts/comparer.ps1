<#
.SYNOPSIS
  Compare la carte graphique et le processeur sur ce PC : temps par phrase et erreurs.

.DESCRIPTION
  Fabrique trois phrases avec la voix de synthese, puis les fait transcrire cinq fois par la carte
  graphique (gros modele) et par le processeur (petit modele). Rien n'est tape ni envoye.
  A lancer Sooavoice installe et les modeles telecharges. 

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Sooavoice\scripts\comparer.ps1"
#>
$ErrorActionPreference = 'Stop'
$exe = Join-Path (Split-Path -Parent $PSScriptRoot) 'sooavoice.exe'
if (-not (Test-Path $exe)) { throw "sooavoice.exe introuvable : $exe" }
$dir = Join-Path $env:TEMP 'sooavoice-comparer'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
# Les programmes écrivent leur journal sur la sortie d'erreur : elle ne doit pas arrêter le script.
$ErrorActionPreference = 'Continue'
# Sooavoice écrit en UTF-8 : sans ceci, les accents sortent abîmés (« mod├¿le »).
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$OutputEncoding = [Text.Encoding]::UTF8

$phrases = @(
    'Bonjour, je voudrais réserver une table pour quatre personnes demain soir.',
    'Le rapport sera transmis au client avant la fin de la semaine.',
    'Peux-tu regarder si la facture a bien été payée par virement ?'
)
$refs = @()
for ($i = 0; $i -lt $phrases.Count; $i++) {
    $wav = Join-Path $dir "p$i.wav"
    & $exe voix-essai $phrases[$i] --wav $wav 2>$null | Out-Null
    if (-not (Test-Path $wav)) { throw 'La voix de synthese n''a rien produit (modeles telecharges ?).' }
    $refs += "p$i.wav`t$($phrases[$i])"
}
$tsv = Join-Path $dir 'refs.tsv'
[IO.File]::WriteAllLines($tsv, $refs, (New-Object Text.UTF8Encoding($false)))

Write-Host 'Cartes vues par Sooavoice :'
(& $exe devices 2>$null | Out-String).Trim() | Write-Host
foreach ($cas in @(@{ Nom = 'CARTE GRAPHIQUE (gros modele)'; Args = @('--beam', '5') }, @{ Nom = 'PROCESSEUR (petit modele)'; Args = @('--cpu') })) {
    Write-Host ''
    Write-Host "=== $($cas.Nom)"
    $extra = $cas.Args
    $out = (& $exe bench-fichiers $tsv --repeat 5 --quiet @extra 2>$null | Out-String) -split "`r?`n"
    $out | Where-Object { $_ -match '^Backend|WER|^Latence|^Chargement' } | ForEach-Object { Write-Host $_ }
}
Write-Host ''
Write-Host 'Lire : "Backend" dit ce qui a vraiment servi (GPU ou CPU), "Latence" le temps par phrase,'
Write-Host '"WER" le taux d''erreurs. La carte est mesurée avec le faisceau de la dictée réelle (5).'
Remove-Item -Recurse -Force $dir
