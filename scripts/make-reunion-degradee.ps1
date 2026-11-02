<#
.SYNOPSIS
  Fabrique une réunion synthétique « réaliste » pour calibrer la diarisation : voix de synthèse
  dont le débit, la hauteur et le volume varient d'un tour à l'autre, piste système passée par
  un codec de visio (Opus 16-24 kbit/s, comme Meet / Teams), avec un léger bruit de fond.

.DESCRIPTION
  Pourquoi : la première vraie réunion (02/11/2026, une seule personne au bout du fil) a donné
  50 intervenants, alors que les voix de synthèse propres en donnaient 3/3 : une vraie voix
  compressée varie beaucoup plus. Ce script dégrade donc la synthèse :
  - chaque tour : débit 0,85-1,2, hauteur −12 % à +12 % (SSML prosody), volume −10 à +3 dB ;
  - chaque tour distant (sauf -Douce) : « coloration » comme une vraie voix qui change de micro,
    de distance, de pièce : formants décalés de ±6 % (asetrate + atempo), passe-haut 80-300 Hz,
    passe-bas 3,4-7,5 kHz (bascule bande étroite / large), égaliseur ±8 dB sur une bande de
    300 Hz à 3 kHz, écho de pièce une fois sur trois. Sans cela, la synthèse reste si stable que
    sherpa ne l'émiette qu'au seuil 0,3 (contre 50 groupes au seuil 0,6 sur la vraie réunion) ;
  - piste système : bruit rose léger, passe-haut 120 Hz / passe-bas 7 kHz (micro de portable),
    puis codage Opus en voip à -Debit kbit/s et décodage (ffmpeg), comme une visio ;
  - « Moi » (piste micro) : Paul plus grave, non diarisé (sa voix importe peu).
  Interlocuteurs distants : Julie, Paul, Hortense (dans l'ordre de -Voix), 1 à 3.
  Le texte vient de testdata\phrases.txt, assets\banc\textes.txt et testdata\reunion\*.txt.
  Sortie : testdata\reunion-out\<Nom>\ micro.wav, systeme.wav (dégradé), systeme-propre.wav,
  reference.json, plan.json (non versionnés). Aucun son n'est joué.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-reunion-degradee.ps1 -Nom d1-julie -Voix Julie -Minutes 20 -Debit 16
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-reunion-degradee.ps1 -Nom d3 -Voix 'Julie,Paul,Hortense' -Minutes 30 -Debit 24
#>
param(
    [Parameter(Mandatory = $true)][string]$Nom,
    [string]$Voix = 'Julie',      # « Julie,Paul,Hortense »
    [double]$Minutes = 20,
    [int]$Debit = 16,            # kbit/s du codec Opus
    [double]$PartMoi = 0.35,     # part des tours au micro
    [double]$Bruit = 0.004,      # amplitude du bruit rose (≈ −48 dBFS)
    [int]$Seed = 11,
    [switch]$Douce,              # pas de coloration par tour
    [double]$Coloration = 1.0,   # ampleur de la coloration (1 = ±6 % de formants, ±8 dB ; 1,7 = forte)
    [switch]$Reprendre,          # réutilise plan.json et les clips déjà synthétisés
    [string]$Exe = '',
    [string]$Ffmpeg = ''
)
$ErrorActionPreference = 'Stop'
$Liste = @($Voix.Split(',') | ForEach-Object { $_.Trim() } | Where-Object { $_ })
$repo = Split-Path -Parent $PSScriptRoot
$out = Join-Path $repo "testdata\reunion-out\$Nom"
$clips = Join-Path $out 'clips'
New-Item -ItemType Directory -Force -Path $clips | Out-Null
if (-not $Exe) { $Exe = Join-Path $repo 'target\release\sooavoice.exe' }
if (-not $Ffmpeg) { $Ffmpeg = Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links\ffmpeg.exe' }
if (-not (Test-Path $Ffmpeg)) { throw "ffmpeg introuvable : $Ffmpeg" }
if (-not (Test-Path $Exe)) { throw "sooavoice.exe introuvable : $Exe (scripts\build.ps1)" }

# --- textes
$texts = New-Object System.Collections.Generic.List[string]
foreach ($f in @('testdata\phrases.txt', 'assets\banc\textes.txt')) {
    $p = Join-Path $repo $f
    if (Test-Path $p) {
        Get-Content -Encoding UTF8 $p | Where-Object { $_.Trim() -and -not $_.StartsWith('#') } | ForEach-Object { $texts.Add($_.Trim()) }
    }
}
Get-ChildItem (Join-Path $repo 'testdata\reunion') -Filter '*.txt' | ForEach-Object {
    Get-Content -Encoding UTF8 $_.FullName | Where-Object { $_.Trim() -and -not $_.StartsWith('#') -and $_.Contains('|') } |
        ForEach-Object { $texts.Add($_.Split('|', 2)[1].Trim()) }
}
Write-Host "$($texts.Count) phrases disponibles"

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
function Say($voice, $text, $prosody, $path) {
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
    # durée (WAV PCM 16 bits mono) : octets de données / (2 × fréquence)
    $rate = [BitConverter]::ToInt32($bytes, 24)
    ($size - 44) / (2.0 * $rate)
}

$rng = New-Object System.Random($Seed)
function Rnd([double]$a, [double]$b) { $a + ($b - $a) * $rng.NextDouble() }
$voices = @{}
foreach ($v in $Liste) { $voices[$v] = VoiceOf $v }
$moi = VoiceOf 'Paul'

if ($Reprendre -and (Test-Path (Join-Path $out 'plan.json'))) {
    $old = Get-Content -Raw -Encoding UTF8 (Join-Path $out 'plan.json') | ConvertFrom-Json
    $plan = New-Object System.Collections.Generic.List[object]
    foreach ($t in $old.turns) {
        $plan.Add([ordered]@{ wav = ($t.wav -replace '-v\.wav$', '.wav'); speaker = $t.speaker; track = $t.track; text = $t.text; gap_ms = $t.gap_ms; gain_db = $t.gain_db })
    }
    Write-Host "Plan repris : $($plan.Count) tours"
} else {
$target = $Minutes * 60.0
$total = 1.5
$plan = New-Object System.Collections.Generic.List[object]
$k = 0
$prev = ''
while ($total -lt $target) {
    $k++
    $isMoi = ($prev -ne 'Moi') -and ($rng.NextDouble() -lt $PartMoi * 1.6)
    if ($isMoi) { $who = 'Moi' } else {
        # Interlocuteur distant : au hasard, en évitant de reprendre le même juste après un autre distant.
        $cands = @($Liste | Where-Object { $Liste.Count -eq 1 -or $_ -ne $prev })
        $who = $cands[$rng.Next(0, $cands.Count)]
    }
    $n = $rng.Next(1, 4)   # 1 à 3 phrases par tour
    $text = (1..$n | ForEach-Object { $texts[$rng.Next(0, $texts.Count)] }) -join ' '
    $wav = ('{0:D4}.wav' -f $k)
    $path = Join-Path $clips $wav
    if ($who -eq 'Moi') {
        $sec = Say $moi $text 'pitch="-25%" rate="0.95"' $path
        $track = 'micro'; $gain = 0.0
    } else {
        $rate = '{0:0.00}' -f (Rnd 0.85 1.2)
        $pitch = [int](Rnd -12 12)
        $prosody = ('rate="{0}" pitch="{1}{2}%"' -f $rate, $(if ($pitch -ge 0) { '+' } else { '' }), $pitch).Replace(',', '.')
        $sec = Say $voices[$who] $text $prosody $path
        $track = 'systeme'; $gain = [math]::Round((Rnd -10 3), 1)
    }
    $gap = if ($rng.NextDouble() -lt 0.08) { -400 } else { $rng.Next(250, 1200) }
    $plan.Add([ordered]@{ wav = "clips/$wav"; speaker = $who; track = $track; text = $text; gap_ms = $gap; gain_db = $gain })
    $total += $sec + $gap / 1000.0
    $prev = $who
}
$ws.Dispose()
}

# --- coloration par tour (piste système)
if (-not $Douce) {
    $inv = [Globalization.CultureInfo]::InvariantCulture
    foreach ($t in $plan) {
        if ($t.track -ne 'systeme') { continue }
        $src = Join-Path $out $t.wav
        $dstRel = $t.wav -replace '\.wav$', '-v.wav'
        $c = $Coloration
        $f = Rnd (1 - 0.06 * $c) (1 + 0.06 * $c)
        $hp = [int](Rnd 80 (80 + 220 * $c)); $lp = [int](Rnd ([math]::Max(2800, 7500 - 4100 * $c)) 7500)
        $eqf = [int](Rnd 300 3000); $eqg = Rnd (-8 * $c) (8 * $c)
        $chain = 'asetrate={0},aresample=16000,atempo={1},highpass=f={2},lowpass=f={3},equalizer=f={4}:t=q:w=1:g={5}' -f `
            (16000 * $f).ToString('0', $inv), (1 / $f).ToString('0.0000', $inv), $hp, $lp, $eqf, $eqg.ToString('0.0', $inv)
        if ($rng.NextDouble() -lt 0.33) { $chain += ',aecho=0.8:0.6:{0}:0.3' -f [int](Rnd 15 60) }
        & $Ffmpeg -hide_banner -loglevel error -y -i $src -af $chain -ar 16000 -ac 1 -c:a pcm_s16le (Join-Path $out $dstRel)
        if ($LASTEXITCODE -ne 0) { throw "coloration en échec : $src" }
        $t.wav = $dstRel
    }
    Write-Host 'Tours distants colorés (formants, bande passante, égaliseur, écho)'
}
$json = [ordered]@{ lead_ms = 1500; turns = $plan } | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $out 'plan.json'), $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "$($plan.Count) tours → $out"
Remove-Item -ErrorAction SilentlyContinue (Join-Path $out 'reference.json')
# Exe à sous-système fenêtré : le tube force PowerShell à attendre sa fin.
& $Exe reunion-montage (Join-Path $out 'plan.json') $out | Out-Host
if (-not (Test-Path (Join-Path $out 'reference.json'))) { throw 'montage en échec' }

# --- dégradation de la piste système : bruit, bande passante, codec Opus aller-retour
$clean = Join-Path $out 'systeme-propre.wav'
Move-Item -Force (Join-Path $out 'systeme.wav') $clean
$opus = Join-Path $out 'systeme.opus'
$filter = "anoisesrc=color=pink:amplitude=$($Bruit.ToString([Globalization.CultureInfo]::InvariantCulture)):sample_rate=16000:seed=$Seed[n];[0:a][n]amix=inputs=2:duration=first:normalize=0,highpass=f=120,lowpass=f=7000"
& $Ffmpeg -hide_banner -loglevel error -y -i $clean -filter_complex $filter -c:a libopus -b:a "$($Debit)k" -application voip -frame_duration 20 -ar 16000 -ac 1 $opus
if ($LASTEXITCODE -ne 0) { throw 'codage Opus en échec' }
& $Ffmpeg -hide_banner -loglevel error -y -i $opus -ar 16000 -ac 1 -c:a pcm_s16le (Join-Path $out 'systeme.wav')
if ($LASTEXITCODE -ne 0) { throw 'décodage Opus en échec' }
Remove-Item $opus
Write-Host "Piste système dégradée (Opus $Debit kbit/s, bruit $Bruit) : $(Join-Path $out 'systeme.wav')"
