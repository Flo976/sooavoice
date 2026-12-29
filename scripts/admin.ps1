<#
.SYNOPSIS
  Lance Sooavoice en administrateur (dictée dans les fenêtres administrateur), ou y renonce.
.DESCRIPTION
  À lancer dans un PowerShell administrateur. Crée la tâche planifiée « Sooavoice (administrateur) » ;
  l'application installée lui passe la main à chaque lancement, sans invite.
  ATTENTION : tout ce que Sooavoice lance (Claude du mode pilote, applications) est alors
  administrateur, et un programme qui remplacerait sooavoice.exe le deviendrait aussi.
  -Retirer : supprime la tâche ; Sooavoice redevient un programme normal au prochain lancement.
#>
param([switch]$Retirer)
$ErrorActionPreference = 'Stop'
$nom = 'Sooavoice (administrateur)'
if ($Retirer) { Unregister-ScheduledTask -TaskName $nom -Confirm:$false; "tache supprimee"; exit 0 }
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Sooavoice'
$a = New-ScheduledTaskAction -Execute (Join-Path $dir 'sooavoice.exe') -Argument 'run' -WorkingDirectory $dir
$p = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Highest
$r = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -Priority 4 -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName $nom -Action $a -Principal $p -Settings $r -Force | Out-Null
"tache creee : $nom"
