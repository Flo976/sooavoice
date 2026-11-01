<#
.SYNOPSIS
  Fabrique une session de banc « synthèse vocale » : plusieurs phrases par fichier, séparées par
  de vraies pauses, pour tester la chaîne complète (VAD → moteur) sans micro.

.DESCRIPTION
  Les phrases de testdata\phrases.txt sont groupées par 3 ; chaque groupe est lu d'un trait par
  une voix française Windows avec une pause de -PauseMs entre les phrases (la pause doit dépasser
  les 500 ms du VAD pour couper). Voix : SAPI Hortense (16 kHz) et, si disponibles, OneCore
  (Julie, Paul ; 24 kHz natif, ce qui teste aussi le rééchantillonnage).
  Sortie : testdata\banc-tts\NNN.wav + session.json (format du banc), hors versionnement.
  Aucun son n'est joué, aucune fenêtre ouverte.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-bench-tts.ps1
  sooavoice.exe bench --replay testdata\banc-tts
#>
param(
    [int]$Group = 3,
    [int]$PauseMs = 900,
    [switch]$SapiOnly
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'testdata\banc-tts'
New-Item -ItemType Directory -Force -Path $out | Out-Null
Get-ChildItem $out -Filter '*.wav' | Remove-Item -Force
$phrases = @(Get-Content -Encoding UTF8 (Join-Path $repo 'testdata\phrases.txt') |
    Where-Object { $_.Trim() -and -not $_.StartsWith('#') })
$groups = @()
for ($i = 0; $i -lt $phrases.Count; $i += $Group) {
    $groups += ,@($phrases[$i..([Math]::Min($i + $Group, $phrases.Count) - 1)])
}
$items = New-Object System.Collections.Generic.List[object]
$n = 0

# --- SAPI (System.Speech), 16 kHz mono ---
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$fr = $synth.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -eq 'fr-FR' -and $_.Enabled } | Select-Object -First 1
if (-not $fr) { throw 'Aucune voix SAPI fr-FR installée' }
$synth.SelectVoice($fr.VoiceInfo.Name)
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$culture = [System.Globalization.CultureInfo]::GetCultureInfo('fr-FR')
foreach ($g in $groups) {
    $n++
    $pb = New-Object System.Speech.Synthesis.PromptBuilder($culture)
    for ($k = 0; $k -lt $g.Count; $k++) {
        if ($k -gt 0) { $pb.AppendBreak([TimeSpan]::FromMilliseconds($PauseMs)) }
        $pb.AppendText($g[$k])
    }
    $name = ('{0:D3}.wav' -f $n)
    $synth.SetOutputToWaveFile((Join-Path $out $name), $fmt)
    $synth.Speak($pb)
    $synth.SetOutputToNull()
    $items.Add([ordered]@{ index = $n; reference = ($g -join ' '); wav = $name; voix = 'sapi-hortense' })
}
$synth.Dispose()

# --- OneCore (WinRT), SSML avec pauses ---
if (-not $SapiOnly) {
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
        $voices = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.Language -eq 'fr-FR' -and $_.DisplayName -notmatch 'Hortense' }
        foreach ($v in $voices) {
            $ws.Voice = $v
            $tag = 'onecore-' + ($v.DisplayName -replace '^Microsoft\s+', '' -replace '\s.*$', '').ToLower()
            foreach ($g in $groups) {
                $n++
                $body = ($g | ForEach-Object { [System.Security.SecurityElement]::Escape($_) }) -join "<break time=`"$($PauseMs)ms`"/>"
                $ssml = "<speak version=`"1.0`" xmlns=`"http://www.w3.org/2001/10/synthesis`" xml:lang=`"fr-FR`">$body</speak>"
                $stream = Await ($ws.SynthesizeSsmlToStreamAsync($ssml)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
                $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0))
                $size = [uint32]$stream.Size
                $null = Await ($reader.LoadAsync($size)) ([uint32])
                $bytes = New-Object byte[] $size
                $reader.ReadBytes($bytes)
                $name = ('{0:D3}.wav' -f $n)
                [IO.File]::WriteAllBytes((Join-Path $out $name), $bytes)
                $items.Add([ordered]@{ index = $n; reference = ($g -join ' '); wav = $name; voix = $tag })
                $reader.Dispose(); $stream.Dispose()
            }
        }
        $ws.Dispose()
    } catch {
        Write-Warning "Voix OneCore indisponibles : $($_.Exception.Message)"
    }
}

$session = [ordered]@{
    version = 1
    created = (Get-Date).ToString('o')
    source  = "synthèse vocale Windows, $Group phrases par fichier, pauses de $PauseMs ms (testdata\phrases.txt)"
    items   = $items
}
$json = $session | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $out 'session.json'), $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "$($items.Count) fichiers WAV et session.json dans $out"
