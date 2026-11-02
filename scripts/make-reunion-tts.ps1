<#
.SYNOPSIS
  Fabrique une réunion synthétique (voix de synthèse Windows) pour tester le mode réunion sans
  vraie visio : piste micro (« Moi ») + piste système (plusieurs interlocuteurs), et la
  référence (qui parle quand, texte exact).

.DESCRIPTION
  Lit testdata\reunion\dialogue-N.txt (« voix|texte », « + » = chevauchement), synthétise chaque
  tour avec une voix fr-FR OneCore (Hortense, Julie, Paul), « Moi » = Paul plus grave (SSML
  prosody : il n'y a que trois voix françaises sur ce PC ; la piste micro n'est pas diarisée,
  sa voix importe peu), « Zira » = voix anglaise SAPI qui lit le texte français (voix inconnue).
  Puis appelle `sooavoice.exe reunion-montage` : testdata\reunion-out\N\micro.wav, systeme.wav,
  reference.json (non versionnés). Aucun son n'est joué.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-reunion-tts.ps1 -Dialogue 1
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-reunion-tts.ps1 -Dialogue 1 -Repeat 8   # ~1 h (mesure de durée)
#>
param(
    [int]$Dialogue = 1,
    [int]$Repeat = 1,      # répète le dialogue (mesure de la durée de la passe finale sur ~1 h)
    [int]$Seed = 7,
    [string]$Exe = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$src = Join-Path $repo "testdata\reunion\dialogue-$Dialogue.txt"
$name = if ($Repeat -gt 1) { "$Dialogue-x$Repeat" } else { "$Dialogue" }
$out = Join-Path $repo "testdata\reunion-out\$name"
$clips = Join-Path $out 'clips'
New-Item -ItemType Directory -Force -Path $clips | Out-Null
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\sooavoice.exe' }

$lines = @(Get-Content -Encoding UTF8 $src | Where-Object { $_.Trim() -and -not $_.StartsWith('#') })

# --- OneCore (WinRT)
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.SpeechSynthesis.SpeechSynthesizer, Windows.Media.SpeechSynthesis, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.DataReader, Windows.Storage.Streams, ContentType = WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
    $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } | Select-Object -First 1
function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(); $task.Result }
$ws = New-Object Windows.Media.SpeechSynthesis.SpeechSynthesizer
$all = [Windows.Media.SpeechSynthesis.SpeechSynthesizer]::AllVoices | Where-Object { $_.Language -eq 'fr-FR' }
function VoiceOf($n) {
    $v = $all | Where-Object { $_.DisplayName -match $n } | Select-Object -First 1
    if (-not $v) { throw "Voix OneCore fr-FR introuvable : $n" }
    $v
}
function SayOneCore($voice, $text, $prosody, $path) {
    $ws.Voice = $voice
    $body = [System.Security.SecurityElement]::Escape($text)
    if ($prosody) { $body = "<prosody $prosody>$body</prosody>" }
    $ssml = "<speak version=`"1.0`" xmlns=`"http://www.w3.org/2001/10/synthesis`" xml:lang=`"fr-FR`">$body</speak>"
    $stream = Await ($ws.SynthesizeSsmlToStreamAsync($ssml)) ([Windows.Media.SpeechSynthesis.SpeechSynthesisStream])
    $reader = New-Object Windows.Storage.Streams.DataReader($stream.GetInputStreamAt(0))
    $size = [uint32]$stream.Size
    $null = Await ($reader.LoadAsync($size)) ([uint32])
    $bytes = New-Object byte[] $size
    $reader.ReadBytes($bytes)
    [IO.File]::WriteAllBytes($path, $bytes)
    $reader.Dispose(); $stream.Dispose()
}
# --- SAPI (voix anglaise, « inconnue »)
Add-Type -AssemblyName System.Speech
$sapi = New-Object System.Speech.Synthesis.SpeechSynthesizer
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
function SaySapi($voiceName, $text, $path) {
    $sapi.SelectVoice($voiceName)
    $sapi.SetOutputToWaveFile($path, $fmt)
    $sapi.Speak($text)
    $sapi.SetOutputToNull()
}

$rng = New-Object System.Random($Seed)
$turns = New-Object System.Collections.Generic.List[object]
$k = 0
foreach ($line in $lines) {
    $overlap = $line.StartsWith('+')
    $l = $line.TrimStart('+')
    $who, $text = $l.Split('|', 2)
    $k++
    $wav = ('{0:D3}.wav' -f $k)
    $path = Join-Path $clips $wav
    switch ($who) {
        'Moi'      { SayOneCore (VoiceOf 'Paul') $text 'pitch="-25%" rate="0.95"' $path; $track = 'micro' }
        'Zira'     { SaySapi 'Microsoft Zira Desktop' $text $path; $track = 'systeme' }
        default    { SayOneCore (VoiceOf $who) $text $null $path; $track = 'systeme' }
    }
    $turns.Add([ordered]@{ wav = "clips/$wav"; speaker = $who; track = $track; text = $text; gap_ms = 0 })
}
$sapi.Dispose(); $ws.Dispose()

# Plan : le dialogue répété $Repeat fois, pauses de 250 à 900 ms entre les tours.
$plan = New-Object System.Collections.Generic.List[object]
for ($r = 0; $r -lt $Repeat; $r++) {
    $i = 0
    foreach ($line in $lines) {
        $t = $turns[$i]
        $gap = if ($line.StartsWith('+')) { -400 } else { $rng.Next(250, 900) }
        $plan.Add([ordered]@{ wav = $t.wav; speaker = $t.speaker; track = $t.track; text = $t.text; gap_ms = $gap })
        $i++
    }
}
$json = [ordered]@{ lead_ms = 1500; turns = $plan } | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $out 'plan.json'), $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "$($turns.Count) tours synthétisés ($($plan.Count) dans le plan) → $out"
if (Test-Path $Exe) {
    & $Exe reunion-montage (Join-Path $out 'plan.json') $out
} else {
    Write-Warning "sooavoice.exe introuvable ($Exe) : lancer « sooavoice.exe reunion-montage plan.json dossier »"
}
