<#
.SYNOPSIS
  Voix de synthèse de scripts/linux/essai-complet.sh : testdata\essai-linux\*.wav, hors versionnement.
  Aucun son n'est joué. Voix OneCore fr-FR Julie et Hortense.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-essai-linux.ps1
#>
param([string]$Sortie = (Join-Path (Split-Path -Parent $PSScriptRoot) 'testdata\essai-linux'))
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $Sortie | Out-Null
$textes = [ordered]@{
  dictee  = 'Bonjour, je voudrais réserver une table pour ce soir.'
  efface  = 'Le rendez-vous est déplacé à jeudi prochain.'
  corrige = "Les factures que tu m'as envoyé hier sont arrivé ce matin."
  fafao   = 'Fafao.'
  amboary = 'Ambô ari.'   # aucune voix malgache : graphie que Whisper entend « Amboary »
}
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(); $task.Result }
$ws = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
$voix = @{}
foreach ($q in 'Julie', 'Hortense') {
  $voix[$q] = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.DisplayName -match $q } | Select-Object -First 1
  if (-not $voix[$q]) { throw "Voix $q (fr-FR) absente" }
}
foreach ($nom in $textes.Keys) {
  # Hortense est la seule dont Whisper entende bien « Amboary ».
  $ws.Voice = $voix[$(if ($nom -eq 'amboary') { 'Hortense' } else { 'Julie' })]
  $ssml = "<speak version=`"1.0`" xmlns=`"http://www.w3.org/2001/10/synthesis`" xml:lang=`"fr-FR`"><break time=`"300ms`"/><prosody rate=`"95%`">$($textes[$nom])</prosody><break time=`"300ms`"/></speak>"
  $flux = Await ($ws.SynthesizeSsmlToStreamAsync($ssml)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
  $lecteur = New-Object Windows.Storage.Streams.DataReader($flux.GetInputStreamAt(0))
  $taille = [uint32]$flux.Size; $null = Await ($lecteur.LoadAsync($taille)) ([uint32])
  $octets = New-Object byte[] $taille; $lecteur.ReadBytes($octets)
  [IO.File]::WriteAllBytes((Join-Path $Sortie "$nom.wav"), $octets)
  $lecteur.Dispose(); $flux.Dispose()
}
Write-Host "$($textes.Count) fichiers dans $Sortie"
