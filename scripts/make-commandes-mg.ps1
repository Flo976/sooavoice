<#
.SYNOPSIS
  Mots-clés malgaches des commandes vocales lus par les voix françaises de Windows (graphies
  phonétiques), pour mesurer l'effet du prompt : testdata\commandes-mg\NN.wav + liste.tsv.

.DESCRIPTION
  Aucune voix malgache de synthèse : « Apétaou », « Fafaou daoulou », « Aléf »… lus par les voix
  OneCore fr-FR (Hortense, Julie, Paul) à deux débits. Mesure : docs/MESURES.md (transcrire avec
  sooavoice.exe transcribe --vocab --beam 5, puis voicecmd::tests::mesure_mots_malgaches_transcrits).

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-commandes-mg.ps1
#>
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'testdata\commandes-mg'
New-Item -ItemType Directory -Force -Path $out | Out-Null
Get-ChildItem $out -Filter '*.wav' | Remove-Item -Force
$mots = @(
  @{ k = 'apetaho'; t = 'Apétaou.' }, @{ k = 'apetaho'; t = 'Apétaho.' },
  @{ k = 'fafao'; t = 'Fafaou.' }, @{ k = 'fafao'; t = 'Fafao.' },
  @{ k = 'daholo'; t = 'Fafaou daoulou.' }, @{ k = 'daholo'; t = 'Fafao daholo.' },
  @{ k = 'alefa'; t = 'Aléf.' }, @{ k = 'alefa'; t = 'Aléfa.' }
)
$rates = @('90%', '115%')
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(); $task.Result }
$ws = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
$voices = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.Language -eq 'fr-FR' }
$lines = New-Object System.Collections.Generic.List[string]
$n = 0
foreach ($v in $voices) {
  $ws.Voice = $v
  $tag = ($v.DisplayName -replace '^Microsoft\s+', '' -replace '\s.*$', '')
  foreach ($r in $rates) { foreach ($m in $mots) {
    $n++
    $ssml = "<speak version=`"1.0`" xmlns=`"http://www.w3.org/2001/10/synthesis`" xml:lang=`"fr-FR`"><break time=`"600ms`"/><prosody rate=`"$r`">$([System.Security.SecurityElement]::Escape($m.t))</prosody><break time=`"900ms`"/></speak>"
    $stream = Await ($ws.SynthesizeSsmlToStreamAsync($ssml)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
    $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0))
    $size = [uint32]$stream.Size; $null = Await ($reader.LoadAsync($size)) ([uint32])
    $bytes = New-Object byte[] $size; $reader.ReadBytes($bytes)
    $name = ('{0:D2}.wav' -f $n)
    [IO.File]::WriteAllBytes((Join-Path $out $name), $bytes)
    $lines.Add("$name`t$tag $r`t$($m.k)`t$($m.t)")
    $reader.Dispose(); $stream.Dispose()
  } }
}
[IO.File]::WriteAllLines((Join-Path $out 'liste.tsv'), $lines, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "$n fichiers"
