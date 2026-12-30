#!/bin/bash
# Essai du .dmg sur un Mac : ouverture, fenêtre, bouton flottant, menu, raccourci, arrêts. Fait pour la machine
# jetable de GitHub : il écrit dans /Applications et dans les données de Sooavoice de ce compte, clique et tape.
# Refusé ailleurs, sauf avec ESSAI_ICI=oui.
#   scripts/mac/essai-complet.sh PAQUET.dmg OUTIL CAPTURES
#     OUTIL     target/release/examples/outil (cargo build --release -p sooavoice-mac --example outil)
#     CAPTURES  reçoit les images de l'écran, les journaux et le résultat
# Résultats : RÉUSSI, ÉCHOUÉ, ou NON VÉRIFIÉ quand macOS n'a pas donné l'autorisation nécessaire. Rien n'est fait
# pour l'obtenir. Code de sortie : 1 s'il y a un échec.
set -u
[ $# = 3 ] || { sed -n '2,10p' "$0"; exit 2; }
[ "${GITHUB_ACTIONS:-}" = true ] || [ "${ESSAI_ICI:-}" = oui ] || { echo "essai réservé à la machine de GitHub (ESSAI_ICI=oui pour passer outre)" >&2; exit 2; }
dmg=$1 O=$2; mkdir -p "$3"; A=$(cd "$3" && pwd)
D="$HOME/Library/Application Support/Sooavoice" APP=/Applications/Sooavoice.app
PLANTAGES="$HOME/Library/Logs/DiagnosticReports"
echecs=0 non_verifies=0 p=
debut=$(mktemp)
note() { printf '%s %s\n' "$(date +%T)" "$*" | tee -a "$A/resultat.txt"; }
verifier() { # verifier NOM VOULU OBTENU
    if [ "$2" = "$3" ]; then note "RÉUSSI  $1"; else
        echecs=$((echecs + 1)); note "ÉCHOUÉ  $1 (voulu : $2 ; obtenu : $3)"; fi
}
non_verifie() { non_verifies=$((non_verifies + 1)); note "NON VÉRIFIÉ  $1"; }
attendre() { # attendre SECONDES commande
    local fin=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do [ $SECONDS -lt $fin ] || return 1; sleep 0.3; done
}
oui() { if "$@" >/dev/null 2>&1; then echo oui; else echo non; fi; }
journal() { cat "$D"/logs/*.log* 2>/dev/null; }
compter() { journal | grep -c -- "$1"; }
plus_que() { [ "$(compter "$1")" -gt "$2" ]; }
photo() { sleep "${2:-1}"; screencapture -x "$A/$1.png" 2>>"$A/screencapture.txt" || note "capture refusée : $1"; }
# L'application, sans son gardien (« sooavoice gardien », voir src/sys/unix.rs).
applications() { local q; for q in $(pgrep -x sooavoice); do ps -o command= -p "$q" | grep -q gardien || echo "$q"; done; }
processus() { applications | head -1; }
restes() { pgrep -fl 'Sooavoice.app|llama-server' | grep -v -e essai-complet -e hdiutil; }
aucun_reste() { [ -z "$(restes)" ]; }
fini() { ! kill -0 "$1" 2>/dev/null; }
# fenetre NIVEAU LARGEUR_MIN LARGEUR_MAX : « x y l h » de la première fenêtre qui convient
fenetre() { "$O" fenetres "$p" | awk -v n="$1" -v a="$2" -v b="$3" '$2 == n && $5 >= a && $5 <= b { print $3, $4, $5, $6; exit }'; }
grande() { [ -n "$(fenetre 0 600 9999)" ]; }
# Le bouton flottant : même niveau que l'icône de la barre des menus et les bulles, mais carré.
bouton() { "$O" fenetres "$p" | awk '$2 == 25 && $5 >= 40 && $5 == $6 { print $3, $4, $5, $6; exit }'; }
menu_ouvert() { [ -n "$(fenetre 101 100 900)" ]; }
sans_menu() { ! menu_ouvert; }

prete() { # prete NOM AVANT : attend la ligne « prêt » et relève le processus
    if attendre 60 plus_que 'prêt (écoute' "$2"; then p=$(processus); verifier "$1 : application prête" oui oui
    else p=$(processus); verifier "$1 : application prête" oui non; fi
}
ouvrir() { # ouvrir NOM APPLICATION : comme le Finder
    local n; n=$(compter 'prêt (écoute')
    open "$2" || note "open : code $?"
    prete "$1" "$n"
}
arretee() { # arretee NOM : attend la fin, sans reste
    local t=$SECONDS
    verifier "$1 : l'application s'arrête" oui "$(oui attendre 40 fini "$p")"; note "$1 : arrêtée en $((SECONDS - t)) s"
    attendre 5 aucun_reste; verifier "$1 : aucun processus restant" "" "$(restes)"
}
autorise() { [[ $("$O" etat) == *"$1 oui"* ]]; }
devant() { [[ $("$O" devant) == *"$1"* ]] && echo oui || echo non; }

note "== Machine : macOS $(sw_vers -productVersion), $(uname -m)"
"$O" etat | tee "$A/etat-outil.txt"
system_profiler SPAudioDataType >"$A/son.txt" 2>&1
photo 00-bureau 0

note "== Paquet"
M=$(mktemp -d)
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$M" "$dmg"; verifier "dmg : ouvert" 0 $?
verifier "dmg : raccourci vers Applications" /Applications "$(readlink "$M/Applications")"
codesign --verify --deep --strict "$M/Sooavoice.app"; verifier "signature locale entière" 0 $?
codesign -dv "$M/Sooavoice.app" 2>"$A/signature.txt"
spctl -a -vv "$M/Sooavoice.app" >"$A/gatekeeper.txt" 2>&1; note "Gatekeeper (refus attendu, application non notariée) : $(head -1 "$A/gatekeeper.txt" | sed 's/.*: //')"

note "== Ouverture depuis le .dmg, sans modèle"
ouvrir "depuis le dmg" "$M/Sooavoice.app"
verifier "grande fenêtre affichée" oui "$(oui attendre 20 grande)"
photo 01-depuis-le-dmg 4
"$O" fenetres "$p" | tee "$A/fenetres-1.txt"
"$O" quitter "$p"; arretee "quitter (Dock)"
attendre 20 hdiutil detach -quiet "$M" || { lsof +f -- "$M" | tee "$A/dmg-occupe.txt"; false; }; verifier "dmg : éjecté" 0 $?

note "== Installée dans Applications"
[ ! -e "$APP" ] || { note "$APP existe déjà"; exit 1; }
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$M" "$dmg"; ditto "$M/Sooavoice.app" "$APP"; hdiutil detach -quiet "$M"
X=$APP/Contents/MacOS/sooavoice
"$X" --version; "$X" micros | tee "$A/micros.txt"
"$X" modeles --correcteur 2b >"$A/modeles.txt" 2>&1 </dev/null; verifier "modeles : téléchargés et vérifiés" 0 $?
tail -3 "$A/modeles.txt"

note "== Ouverte par le Finder"
ouvrir finder "$APP"
verifier "finder : grande fenêtre" oui "$(oui attendre 20 grande)"
attendre 120 plus_que 'modèle chargé\|moteur prêt\|mode CPU de secours' 0
photo 02-accueil 4
B=$(bouton); verifier "finder : bouton flottant" oui "$([ -n "$B" ] && echo oui || echo non)"
note "une seconde ouverture ramène la fenêtre"
open "$APP"; sleep 2; verifier "seconde ouverture : une seule application" 1 "$(applications | wc -l | tr -d ' ')"
"$X" quitter; verifier "commande quitter" 0 $?; arretee "commande quitter"

note "== Clavier et souris (autorisations du terminal)"
# Lancée d'ici, l'application a les autorisations de ce terminal, et pas les siennes.
n=$(compter 'prêt (écoute'); "$X" >"$A/sortie.txt" 2>&1 & prete terminal "$n"
attendre 20 grande; attendre 10 eval '[ -n "$(bouton)" ]'
if autorise accessibilite; then
    printf 'Texte de depart ' >"$A/zone.txt"; open -a TextEdit "$A/zone.txt"; sleep 5
    "$O" touche cmd+bas; "$O" devant | tee "$A/devant.txt"
    verifier "AX : application devant" oui "$(oui grep -q 'paquet com.apple.TextEdit' "$A/devant.txt")"
    verifier "AX : texte avant le curseur" oui "$(oui grep -q 'Texte de depart' "$A/devant.txt")"
    "$O" taper "Déjà l'été : ça coûte 3 €, « œuf » ✓ 👍"; sleep 1; "$O" devant | tee -a "$A/devant.txt"
    verifier "frappe : accents, symboles, émoji" oui "$(devant "Texte de depart Déjà l'été : ça coûte 3 €, « œuf » ✓ 👍")"
    "$O" effacer 3; sleep 1
    verifier "effacement : trois caractères" oui "$(devant '« œuf » "')"
    "$O" coller " collé"; verifier "collage par Cmd+V" oui "$(devant 'œuf »  collé"')"
    photo 10-textedit

    n=$(compter 'écoute activée'); "$O" touche ctrl+alt+espace; sleep 3
    if plus_que 'écoute activée' "$n"; then verifier "raccourci Ctrl+Option+Espace" oui oui; photo 11-ecoute; "$O" touche ctrl+alt+espace
    else verifier "raccourci Ctrl+Option+Espace" oui non; photo 11-raccourci; fi
    sleep 1
    read -r bx by bl bh <<<"$(bouton)"; note "bouton : $bx $by $bl $bh"
    if [ -n "${bh:-}" ]; then
        n=$(journal | wc -l); "$O" clic $((bx + bl / 2)) $((by + bh / 2)); sleep 3
        verifier "bouton : le clic arrive" oui "$([ "$(journal | wc -l)" -gt "$n" ] && echo oui || echo non)"
        verifier "bouton : TextEdit garde le clavier" oui "$(devant 'paquet com.apple.TextEdit')"
        photo 12-clic 0
        "$O" clic-droit $((bx + bl / 2)) $((by + bh / 2))
        verifier "bouton : menu du clic droit" oui "$(oui attendre 5 menu_ouvert)"; photo 13-menu
        "$O" touche echap; verifier "bouton : menu refermé par Échap" oui "$(oui attendre 5 sans_menu)"
        "$O" glisser $((bx + bl / 2)) $((by + bh / 2)) $((bx - 200)) $((by - 100)); sleep 1
        verifier "bouton : déplacé à la souris" oui "$([ "$(bouton)" != "$bx $by $bl $bh" ] && echo oui || echo non)"; note "bouton : $(bouton)"
        photo 14-deplace 0
    else verifier "bouton : trouvé" oui non; fi
else
    non_verifie "frappe, raccourci, bouton, AX : l'accessibilité n'est pas accordée à ce terminal"
fi
"$O" presse-papiers; verifier "presse-papiers : aller-retour" 0 $?

note "== Fin de session, menu ouvert"
if autorise accessibilite && read -r bx by bl bh <<<"$(bouton)" && [ -n "${bh:-}" ]; then
    "$O" clic-droit $((bx + bl / 2)) $((by + bh / 2)); attendre 5 menu_ouvert
    "$O" quitter "$p"; arretee "quitter, menu ouvert"
else "$O" quitter "$p"; arretee "quitter"; fi
if autorise accessibilite; then
    n=$(compter 'prêt (écoute'); "$X" >"$A/sortie-3.txt" 2>&1 & prete "seconde fois" "$n"
    attendre 10 eval '[ -n "$(bouton)" ]'; read -r bx by bl bh <<<"$(bouton)"
    "$O" clic-droit $((bx + bl / 2)) $((by + bh / 2)); verifier "menu ouvert de nouveau" oui "$(oui attendre 5 menu_ouvert)"
    kill -TERM "$p"; arretee "signal d'arrêt, menu ouvert"
fi

note "== Réunion, puis fin de session avec une question ouverte"
n=$(compter 'prêt (écoute'); "$X" >"$A/sortie-2.txt" 2>&1 & prete réunion "$n"
attendre 20 grande
if autorise accessibilite; then
    n=$(compter 'réunion démarrée (micro'); "$O" touche ctrl+alt+maj+r; attendre 15 plus_que 'réunion démarrée (micro' "$n"
    if plus_que 'réunion démarrée (micro' "$n"; then
        verifier "réunion : démarrée" oui oui; photo 20-reunion 3
        "$O" touche echap; read -r bx by bl bh <<<"$(bouton)"
        "$O" clic-droit $((bx + bl / 2)) $((by + bh / 2)); attendre 5 menu_ouvert; "$O" touche haut; "$O" touche retour; photo 21-question 3
        verifier "question : l'application attend la réponse" non "$(oui fini "$p")"
        "$O" quitter "$p"; arretee "fin de session, question ouverte"
        verifier "réunion : enregistrement gardé" oui "$(oui plus_que 'audio gardé' 0)"
    else
        photo 20-refusee; non_verifie "réunion et question ouverte : la réunion ne démarre pas sur cette machine"; journal | tail -5
        "$O" quitter "$p"; arretee "quitter, sans réunion"
    fi
else
    non_verifie "réunion et question ouverte : l'accessibilité n'est pas accordée à ce terminal"
    kill -TERM "$p"; arretee "signal d'arrêt"
fi

note "== llama-server du paquet"
"$APP/Contents/MacOS/llama/llama-server" --list-devices 2>&1 | tee "$A/llama.txt"
verifier "llama-server : voit Metal" oui "$(oui grep -qi 'MTL\|Metal' "$A/llama.txt")"

note "== Application téléchargée (marque de quarantaine), par la voie normale"
xattr -w com.apple.quarantine "0181;$(printf %x "$(date +%s)");Safari;" "$APP"
open "$APP" 2>&1 | tail -2 & sleep 8; photo 30-quarantaine 0
note "quarantaine : application $([ -n "$(processus)" ] && echo "lancée" || echo "retenue par macOS") ; code qtn : $(xattr -p com.apple.quarantine "$APP") ; $(spctl --status 2>&1)"

journal >"$A/journal.txt"; cp "$D/config.toml" "$A/" 2>/dev/null
verifier "journal : aucune panique" "" "$(journal | grep -i panic)"
find "$PLANTAGES" -newer "$debut" \( -iname '*sooavoice*' -o -iname '*llama*' \) -exec cp {} "$A/" \; 2>/dev/null
verifier "aucun rapport de plantage" "" "$(find "$PLANTAGES" -newer "$debut" \( -iname '*sooavoice*' -o -iname '*llama*' \) 2>/dev/null)"
note "$echecs échec(s), $non_verifies partie(s) non vérifiée(s)"
[ $echecs = 0 ]
