<#
.SYNOPSIS
  Essai de l'application en mode normal, dans la session de l'utilisateur : démarrage, quelques
  secondes au repos (écoute coupée) avec relevé CPU / mémoire / VRAM, puis arrêt PROPRE par
  « sooavoice.exe quitter » (message à la fenêtre de l'appli, pas de kill), et extrait du journal.

.DESCRIPTION
  L'icône de notification et le bouton flottant apparaissent pendant l'essai, puis disparaissent.
  Si une instance tourne déjà, l'essai s'arrête sans rien faire.

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\essai-appli.ps1 -Seconds 15
#>
param(
    [int]$Seconds = 15,
    # Essai du surveillant : l'appli simule un arrêt brutal pendant une inférence GPU après N s,
    # doit être relancée seule en CPU de secours, puis est arrêtée proprement.
    [int]$Plantage = 0
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$run = Join-Path $PSScriptRoot 'run-interactive.ps1'
if (Get-Process -Name sooavoice -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -ne 0 }) {
    Write-Host 'Une instance de Sooavoice tourne déjà dans la session : essai annulé.'
    exit 2
}
$start = Get-Date
$vramBefore = [int](& nvidia-smi.exe --query-gpu=memory.used --format=csv,noheader,nounits)
$runArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $run, '-Detach', '-TimeoutSec', ($Seconds + 120))
if ($Plantage -gt 0) { $runArgs += @('-Env', "SOOAVOICE_ESSAI_PLANTAGE_S=$Plantage") }
$info = & powershell.exe @runArgs
$id = ($info | Where-Object { $_ -like 'id=*' }) -replace '^id=', ''
$done = ($info | Where-Object { $_ -like 'done=*' }) -replace '^done=', ''
Write-Host "Application lancée (tâche $id)"
try {
    # Deux processus : le surveillant (léger) et l'application qu'il a lancée.
    $procs = @()
    for ($i = 0; $i -lt 50 -and $procs.Count -lt 2; $i++) {
        Start-Sleep -Milliseconds 200
        $procs = @(Get-Process -Name sooavoice -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -ne 0 })
    }
    if ($procs.Count -lt 1) { throw "le processus n'est pas apparu" }
    if ($Plantage -gt 0) {
        $first = $procs | Sort-Object StartTime | Select-Object -Last 1
        Write-Host "Attente de l'arrêt brutal simulé (processus $($first.Id)) puis de la relance…"
        $first.WaitForExit(($Plantage + 30) * 1000) | Out-Null
        Write-Host ("Processus {0} terminé, code 0x{1:X8}" -f $first.Id, $first.ExitCode)
        Start-Sleep -Seconds 4
        $procs = @(Get-Process -Name sooavoice -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -ne 0 })
        if ($procs.Count -lt 2) { throw "l'application n'a pas été relancée par le surveillant" }
    }
    Start-Sleep -Seconds 5   # chargement du modèle
    $procs = @(Get-Process -Name sooavoice -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -ne 0 })
    $p = $procs | Sort-Object WorkingSet64 | Select-Object -Last 1
    $sup = $procs | Where-Object { $_.Id -ne $p.Id } | Select-Object -First 1
    Write-Host "Application : processus $($p.Id), session $($p.SessionId)"
    if ($sup) { Write-Host ("Surveillant : processus {0}, mémoire {1:N1} Mo" -f $sup.Id, ($sup.WorkingSet64 / 1MB)) }
    $samples = @()
    $prevCpu = $p.TotalProcessorTime.TotalSeconds; $prevT = Get-Date
    for ($i = 0; $i -lt [Math]::Max($Seconds - 5, 3); $i++) {
        Start-Sleep -Seconds 1
        $p.Refresh()
        if ($p.HasExited) { throw "l'application s'est arrêtée seule (code $($p.ExitCode))" }
        $now = Get-Date; $cpu = $p.TotalProcessorTime.TotalSeconds
        $samples += 100 * ($cpu - $prevCpu) / ($now - $prevT).TotalSeconds
        $prevCpu = $cpu; $prevT = $now
    }
    $vram = [int](& nvidia-smi.exe --query-gpu=memory.used --format=csv,noheader,nounits)
    $avg = ($samples | Measure-Object -Average).Average
    $max = ($samples | Measure-Object -Maximum).Maximum
    Write-Host ('Au repos (écoute coupée) : CPU moyen {0:N2} % d''un cœur (max {1:N2} %), mémoire {2:N0} Mo (privée {3:N0} Mo), VRAM utilisée {4} Mo (avant lancement {5} Mo, Δ {6} Mo)' -f `
        $avg, $max, ($p.WorkingSet64 / 1MB), ($p.PrivateMemorySize64 / 1MB), $vram, $vramBefore, ($vram - $vramBefore))
    Write-Host 'Arrêt propre : sooavoice.exe quitter'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $run -Arguments 'quitter' -TimeoutSec 60
    $t = Get-Date
    while (-not (Test-Path $done) -and ((Get-Date) - $t).TotalSeconds -lt 30) { Start-Sleep -Milliseconds 200 }
    if (Test-Path $done) {
        Write-Host ("Application arrêtée en {0:N1} s, code de sortie {1}" -f ((Get-Date) - $t).TotalSeconds, (Get-Content $done).Trim())
    } else {
        Write-Host "L'application ne s'est pas arrêtée en 30 s"
    }
}
finally {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $run -Cleanup $id | Out-Null
}
$logDir = Join-Path $env:LOCALAPPDATA 'Sooavoice\logs'
$log = Get-ChildItem $logDir -Filter 'sooavoice*.log' | Sort-Object LastWriteTime | Select-Object -Last 1
if ($log) {
    Write-Host "--- Journal ($($log.FullName)), lignes de cet essai ---"
    Get-Content -Encoding UTF8 $log.FullName | Where-Object {
        $_ -match '^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)' -and ([datetime]$matches[1]) -ge $start.AddSeconds(-1)
    } | ForEach-Object { Write-Host $_ }
}
