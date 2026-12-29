# Mesure des durées de pilote-souris (contrat docs/superpowers/specs/2026-12-21-pilote-souris-voix-design.md,
# « Rapidité » ; méthode dans docs/MESURES.md).
#
# Lance N fois la même commande pilote-souris, lit la dernière ligne de chaque sortie
# (« durées : lecture …, premier plan …, geste …, constat …, total … », en ms, jamais de nom) et le
# temps du processus entier, puis imprime la médiane et le 95e centile de chaque durée.
#
# Par défaut, essai à blanc : --sans-action est ajouté, rien n'est cliqué, rien n'est mis devant.
# -Reel fait de VRAIS gestes (premier plan, curseur déplacé) : seulement sur la page ou la fenêtre
# d'essai, l'utilisateur prévenu, jamais sur ses fenêtres.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\mesure-souris.ps1 -Exe target\release\sooavoice.exe clic active Retour
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\mesure-souris.ps1 -Exe target\release\sooavoice.exe -N 20 defiler active --crans 3
#
# Options du script, toujours AVANT le geste, écrites en entier : -Exe <chemin>, -N <nombre>,
# -Reel, -Montrer (imprime la commande qui serait lancée et s'arrête, sans rien lancer). Tout le
# reste est la commande pilote-souris, transmise telle quelle. Pas de bloc param : PowerShell
# lierait sinon un préfixe (« -R ») écrit dans la commande à -Reel et ferait de vrais gestes.
$Exe = $null; $N = 20; $Reel = $false; $Montrer = $false
$i = 0
while ($i -lt $args.Count) {
    $a = [string]$args[$i]
    if ($a -eq '-Exe') { if ($i + 1 -ge $args.Count) { throw '-Exe attend un chemin' }; $Exe = [string]$args[$i + 1]; $i += 2 }
    elseif ($a -eq '-N') { if ($i + 1 -ge $args.Count) { throw '-N attend un nombre' }; $N = [int]$args[$i + 1]; $i += 2 }
    elseif ($a -eq '-Reel') { $Reel = $true; $i += 1 }
    elseif ($a -eq '-Montrer') { $Montrer = $true; $i += 1 }
    elseif ($a -match '^-[^-\d]') { throw "option inconnue : $a (options du script : -Exe, -N, -Reel, -Montrer, ecrites en entier)" }
    else { break }
}
$Arguments = @($args | Select-Object -Skip $i | ForEach-Object { [string]$_ })
$ErrorActionPreference = 'Stop'
if (-not $Exe) { throw '-Exe <chemin de sooavoice.exe> attendu' }
if ($N -lt 1) { throw 'N doit valoir au moins 1' }
if ($Arguments.Count -eq 0) { throw 'geste, fenetre et cible attendus apres les options' }
# Une option du script écrite après le geste (« -Reel », « -R ») n'est jamais prise pour elle :
# elle est refusée ici plutôt que transmise (seuls « --option » et les nombres négatifs passent).
$etrangers = @($Arguments | Where-Object { $_ -match '^-[^-\d]' })
if ($etrangers.Count -gt 0) { throw "option du script apres le geste : $($etrangers -join ' ') ; mets -Exe, -N, -Reel avant le geste" }
$args_ = @('pilote-souris') + $Arguments
# --sans-action n'est ajouté que s'il manque (clap refuse un drapeau répété : code 2).
$aBlanc = $Arguments -contains '--sans-action'
if (-not $Reel) { if (-not $aBlanc) { $args_ += '--sans-action' } } elseif ($aBlanc) { throw '-Reel et --sans-action ensemble : choisis' } else { Write-Warning 'Vrais gestes de souris : la fenetre passe devant et le curseur bouge.' }

if ($Montrer) {
    "reel : $Reel"
    "n : $N"
    "commande : $($args_ -join ' | ')"
    exit 0
}

$lignes = @(); $murs = @(); $codes = @()
for ($i = 0; $i -lt $N; $i++) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    # L'exe est une application fenêtrée : sans tube, PowerShell n'attendrait pas sa fin.
    $sortie = & $Exe @args_ | Write-Output
    $t.Stop()
    $murs += $t.ElapsedMilliseconds
    $codes += $LASTEXITCODE
    # « durées » s'écrit en UTF-8 : le joker évite la lettre accentuée.
    $lignes += @($sortie | Where-Object { $_ -like 'dur*es : lecture *' })
}

function Resume($valeurs) {
    $s = @($valeurs | Sort-Object)
    $n = $s.Count
    if ($n -eq 0) { return 'aucune valeur' }
    $mediane = if ($n % 2) { $s[($n - 1) / 2] } else { ($s[$n / 2 - 1] + $s[$n / 2]) / 2 }
    $p95 = $s[[math]::Ceiling(0.95 * $n) - 1]
    "mediane $mediane ms, 95e centile $p95 ms, min $($s[0]) ms, max $($s[$n - 1]) ms (n = $n)"
}

"commande : $($args_ -join ' ')"
"codes de sortie : $(($codes | Group-Object | ForEach-Object { "$($_.Name) x $($_.Count)" }) -join ', ')"
foreach ($champ in 'lecture', 'premier plan', 'geste', 'constat', 'total') {
    $v = $lignes | ForEach-Object { if ($_ -match "$champ (\d+) ms") { [int]$matches[1] } }
    "$champ : $(Resume $v)"
}
"processus entier : $(Resume $murs)"
