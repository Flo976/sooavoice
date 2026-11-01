<#
.SYNOPSIS
  Fabrique une session de banc « parole difficile » en voix de synthèse : une phrase continue de
  plus de 20 s sans pause (coupe forcée du VAD) et des phrases avec une pause d'hésitation de
  700 ms au milieu (« Je pense que … nous devrions »), pour mesurer la ponctuation parasite.

.DESCRIPTION
  Sortie : testdata\banc-long\NNN.wav + session.json (format du banc), hors versionnement.
  Voix : SAPI Hortense et OneCore Julie si disponible. Aucun son joué, aucune fenêtre ouverte.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-bench-long.ps1
  sooavoice.exe bench --replay testdata\banc-long
#>
param([int]$HesitationMs = 700)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'testdata\banc-long'
New-Item -ItemType Directory -Force -Path $out | Out-Null
Get-ChildItem $out -Filter '*.wav' | Remove-Item -Force

# Chaque passage : morceaux lus d'un trait, séparés par une pause d'hésitation.
$passages = @(
    ,@('Pour la mise en production de la nouvelle plateforme nous allons d''abord sauvegarder la base de données puis déployer la version sur le serveur de préproduction et vérifier que les paiements les inscriptions et les notifications fonctionnent correctement avant de basculer le trafic vers les nouveaux serveurs et de surveiller les journaux pendant toute la matinée afin de pouvoir revenir en arrière très rapidement si un problème important apparaissait chez les utilisateurs.')
    ,@('Je pense que', 'nous devrions relancer le client demain matin.')
    ,@('Il faut envoyer le devis à', 'la nouvelle responsable des achats avant vendredi.')
    ,@('On a vu avec l''équipe et', 'tout le monde est d''accord pour décaler la livraison.')
    ,@('Le problème vient de la', 'configuration du serveur de messagerie.')
    ,@('Merci pour votre retour sur le', 'prototype que nous avons présenté hier.')
)
$items = New-Object System.Collections.Generic.List[object]
$n = 0

Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$fr = $synth.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -eq 'fr-FR' -and $_.Enabled } | Select-Object -First 1
if (-not $fr) { throw 'Aucune voix SAPI fr-FR installée' }
$synth.SelectVoice($fr.VoiceInfo.Name)
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$culture = [System.Globalization.CultureInfo]::GetCultureInfo('fr-FR')
foreach ($p in $passages) {
    $n++
    $pb = New-Object System.Speech.Synthesis.PromptBuilder($culture)
    for ($k = 0; $k -lt $p.Count; $k++) {
        if ($k -gt 0) { $pb.AppendBreak([TimeSpan]::FromMilliseconds($HesitationMs)) }
        $pb.AppendText($p[$k])
    }
    $name = ('{0:D3}.wav' -f $n)
    $synth.SetOutputToWaveFile((Join-Path $out $name), $fmt)
    $synth.Speak($pb)
    $synth.SetOutputToNull()
    $items.Add([ordered]@{ index = $n; reference = ($p -join ' '); wav = $name; voix = 'sapi-hortense' })
}
$synth.Dispose()

try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
    $null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
    function Await($op, [Type]$t) {
        $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(); $task.Result
    }
    $ws = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
    $v = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.Language -eq 'fr-FR' -and $_.DisplayName -match 'Julie' } | Select-Object -First 1
    if ($v) {
        $ws.Voice = $v
        foreach ($p in $passages) {
            $n++
            $body = ($p | ForEach-Object { [System.Security.SecurityElement]::Escape($_) }) -join "<break time=`"$($HesitationMs)ms`"/>"
            $ssml = "<speak version=`"1.0`" xmlns=`"http://www.w3.org/2001/10/synthesis`" xml:lang=`"fr-FR`">$body</speak>"
            $stream = Await ($ws.SynthesizeSsmlToStreamAsync($ssml)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
            $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0))
            $size = [uint32]$stream.Size
            $null = Await ($reader.LoadAsync($size)) ([uint32])
            $bytes = New-Object byte[] $size
            $reader.ReadBytes($bytes)
            $name = ('{0:D3}.wav' -f $n)
            [IO.File]::WriteAllBytes((Join-Path $out $name), $bytes)
            $items.Add([ordered]@{ index = $n; reference = ($p -join ' '); wav = $name; voix = 'onecore-julie' })
            $reader.Dispose(); $stream.Dispose()
        }
    }
    $ws.Dispose()
} catch {
    Write-Warning "Voix OneCore indisponibles : $($_.Exception.Message)"
}

$session = [ordered]@{
    version = 1
    created = (Get-Date).ToString('o')
    source  = "synthèse vocale Windows : phrase continue > 20 s et pauses d'hésitation de $HesitationMs ms"
    items   = $items
}
$json = $session | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $out 'session.json'), $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "$($items.Count) fichiers WAV et session.json dans $out"
