<#
.SYNOPSIS
  Fabrique des WAV français de test avec la synthèse vocale Windows.

.DESCRIPTION
  Pour chaque ligne de testdata\phrases.txt :
   - voix SAPI « Hortense » (System.Speech) en WAV 16 kHz mono 16 bits ;
   - voix OneCore (Paul, Julie) via WinRT si disponibles, en WAV natif 24 kHz
     (ce qui teste aussi le rééchantillonnage).
  Sortie : testdata\tts\<voix>_<nn>.wav + testdata\tts\refs.tsv (fichier <TAB> texte).
  Aucune fenêtre ni son n'est joué.
#>
param([switch]$SapiOnly)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo 'testdata\tts'
New-Item -ItemType Directory -Force -Path $out | Out-Null
$phrases = Get-Content -Encoding UTF8 (Join-Path $repo 'testdata\phrases.txt') |
    Where-Object { $_.Trim() -and -not $_.StartsWith('#') }
$refs = New-Object System.Collections.Generic.List[string]

# --- SAPI (System.Speech), 16 kHz mono ---
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$fr = $synth.GetInstalledVoices() | Where-Object { $_.VoiceInfo.Culture.Name -eq 'fr-FR' -and $_.Enabled } | Select-Object -First 1
if (-not $fr) { throw 'Aucune voix SAPI fr-FR installée' }
$synth.SelectVoice($fr.VoiceInfo.Name)
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$i = 0
foreach ($p in $phrases) {
    $i++
    $name = ('sapi-hortense_{0:D2}.wav' -f $i)
    $synth.SetOutputToWaveFile((Join-Path $out $name), $fmt)
    $synth.Speak($p)
    $synth.SetOutputToNull()
    $refs.Add("$name`t$p")
}
$synth.Dispose()

# --- OneCore (WinRT), 24 kHz natif ---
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
            $i = 0
            foreach ($p in $phrases) {
                $i++
                $stream = Await ($ws.SynthesizeTextToStreamAsync($p)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
                $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0))
                $size = [uint32]$stream.Size
                $null = Await ($reader.LoadAsync($size)) ([uint32])
                $bytes = New-Object byte[] $size
                $reader.ReadBytes($bytes)
                $name = ('{0}_{1:D2}.wav' -f $tag, $i)
                [IO.File]::WriteAllBytes((Join-Path $out $name), $bytes)
                $refs.Add("$name`t$p")
                $reader.Dispose(); $stream.Dispose()
            }
        }
        $ws.Dispose()
    } catch {
        Write-Warning "Voix OneCore indisponibles : $($_.Exception.Message)"
    }
}

[IO.File]::WriteAllLines((Join-Path $out 'refs.tsv'), $refs, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "$($refs.Count) fichiers WAV dans $out"
