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
arretee() { # arretee NOM : attend la fin, sans reste. Sinon, garde l'état des fils et libère la suite de l'essai.
    local t=$SECONDS
    attendre 5 fini "$p" || sample "$p" 1 -file "$A/lente-$p.txt" >/dev/null 2>&1
    if attendre 40 fini "$p"; then verifier "$1 : l'application s'arrête" oui oui; note "$1 : arrêtée en $((SECONDS - t)) s"
    else
        verifier "$1 : l'application s'arrête" oui non; photo "bloquee-$p" 0; journal | tail -3
        sample "$p" 2 -file "$A/bloquee-$p.txt" >/dev/null 2>&1; kill -9 "$p"; sleep 1
    fi
    attendre 5 aucun_reste; verifier "$1 : aucun processus restant" "" "$(restes)"
}
lancer() { # lancer NOM : depuis ce terminal
    local n; n=$(compter 'prêt (écoute'); lances=$(compter "$PRET")
    "$X" >"$A/sortie-$1.txt" 2>&1 &
    prete "$1" "$n"
}
PRET='modèle chargé\|mode CPU de secours'
modele_pret() { verifier "$1 : modèle prêt" oui "$(oui attendre "$2" plus_que "$PRET" "$lances")"; }
un_message_de_plus() { [ "$("$O" messages | wc -l)" -gt "$1" ]; }
a_un_bouton() { [ -n "$(bouton)" ]; }
clic_droit() { local x y l h; read -r x y l h <<<"$(bouton)"; [ -n "${h:-}" ] && "$O" clic-droit $((x + l / 2)) $((y + h / 2)); }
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
[ ! -e "$APP" ] || { note "$APP existe déjà"; exit 1; }
ditto "$M/Sooavoice.app" "$APP"; verifier "copiée dans Applications" 0 $?
verifier "dmg : éjecté" oui "$(oui attendre 20 hdiutil detach -quiet "$M")"
X=$APP/Contents/MacOS/sooavoice
"$X" --version; "$X" micros | tee "$A/micros.txt"

# Lancée d'ici, l'application a les autorisations de ce terminal, et pas les siennes. Ces essais passent en
# premier : ensuite, la demande d'autorisation de macOS reste à l'écran, et personne n'y répond.
note "== Sans modèle"
lancer sans-modele
verifier "grande fenêtre affichée" oui "$(oui attendre 20 grande)"; photo 01-sans-modele 4
"$O" fenetres "$p" | tee "$A/fenetres-1.txt"
"$O" quitter "$p"; arretee "quitter (Dock)"

"$X" modeles --correcteur 2b >"$A/modeles.txt" 2>&1 </dev/null; verifier "modeles : téléchargés et vérifiés" 0 $?
tail -3 "$A/modeles.txt"
note "== Avec les modèles : carte graphique, puis processeur"
lancer metal; modele_pret metal 200; journal | grep -a 'modèle chargé\|mode CPU' | tail -1
photo 02-accueil 4
"$X" quitter; verifier "commande quitter" 0 $?; arretee "commande quitter"
# La carte virtuelle de GitHub met près d'une minute par phrase : la suite se fait au processeur.
sed -i '' 's/^prefer_gpu = true/prefer_gpu = false/' "$D/config.toml"

note "== Clavier et souris (autorisations du terminal)"
lancer terminal; attendre 20 grande; attendre 10 a_un_bouton; modele_pret processeur 60
if autorise accessibilite; then
    printf 'Texte de depart ' >"$A/zone.txt"; open -a TextEdit "$A/zone.txt"; sleep 5
    "$O" touche cmd+bas; "$O" devant | tee "$A/devant.txt"
    verifier "AX : application devant" oui "$(oui grep -q 'paquet com.apple.TextEdit' "$A/devant.txt")"
    verifier "AX : texte avant le curseur" oui "$(oui grep -q 'Texte de depart' "$A/devant.txt")"
    "$O" taper "Déjà l'été : ça coûte 3 €, « œuf » ✓ 👍"; sleep 1; "$O" devant | tee -a "$A/devant.txt"
    verifier "frappe : accents, symboles, émoji" oui "$(devant "Texte de depart Déjà l'été : ça coûte 3 €, « œuf » ✓ 👍")"
    "$O" effacer 3; sleep 1; "$O" devant | grep avant_curseur
    verifier "effacement : trois caractères" oui "$(devant '« œuf » "')"
    "$O" coller "collé"; "$O" devant | grep avant_curseur; verifier "collage par Cmd+V" oui "$(devant 'œuf » collé"')"
    photo 10-textedit

    n=$(compter 'écoute activée'); "$O" touche ctrl+alt+espace; attendre 5 plus_que 'écoute activée' "$n"
    verifier "raccourci Ctrl+Option+Espace" oui "$(oui plus_que 'écoute activée' "$n")"; photo 11-ecoute 2
    # Le son du haut-parleur virtuel revient-il par le micro virtuel ?
    n=$(journal | wc -l); say -v Thomas "Bonjour, la réunion de demain matin commence à neuf heures."
    if attendre 25 eval '[ "$(devant "demain matin")" = oui ]'; then verifier "dictée entière : la phrase est tapée dans TextEdit" oui oui
    else non_verifie "dictée entière : rien d'écrit, $(system_profiler SPAudioDataType | grep -c 'Default Input') micro par défaut"; journal | tail -n +$((n + 1)); fi
    "$O" devant | tee "$A/dictee.txt"; photo 15-dictee 0
    "$O" touche ctrl+alt+espace; sleep 1
    read -r bx by bl bh <<<"$(bouton)"; note "bouton : $bx $by $bl $bh"
    if [ -n "${bh:-}" ]; then
        n=$(compter "état d'écoute"); "$O" clic $((bx + bl / 2)) $((by + bh / 2))
        verifier "bouton : un clic change l'écoute" oui "$(oui attendre 8 plus_que "état d'écoute" "$n")"
        verifier "bouton : TextEdit garde le clavier" oui "$(devant 'paquet com.apple.TextEdit')"
        photo 12-clic 0
        clic_droit; verifier "bouton : menu du clic droit" oui "$(oui attendre 5 menu_ouvert)"; photo 13-menu
        "$O" touche echap; verifier "bouton : menu refermé par Échap" oui "$(oui attendre 5 sans_menu)"
        "$O" glisser $((bx + bl / 2)) $((by + bh / 2)) $((bx - 200)) $((by - 100)); sleep 1
        verifier "bouton : déplacé à la souris" oui "$([ "$(bouton)" != "$bx $by $bl $bh" ] && echo oui || echo non)"; note "bouton : $(bouton)"
        photo 14-deplace 0
    else verifier "bouton : trouvé" oui non; fi
    "$O" presse-papiers; verifier "presse-papiers : aller-retour" 0 $?

    note "== Fin de session, menu ouvert"
    clic_droit; verifier "menu ouvert" oui "$(oui attendre 5 menu_ouvert)"
    "$O" quitter "$p"; arretee "demande de quitter, menu ouvert"
    lancer seconde; attendre 10 a_un_bouton; modele_pret seconde 60
    clic_droit; verifier "menu ouvert de nouveau" oui "$(oui attendre 5 menu_ouvert)"
    kill -TERM "$p"; arretee "signal d'arrêt, menu ouvert"

    note "== Réunion, puis fin de session avec une question ouverte"
    lancer reunion; attendre 10 a_un_bouton; modele_pret réunion 60
    n=$(compter 'réunion démarrée (micro'); "$O" touche ctrl+alt+maj+r
    if attendre 15 plus_que 'réunion démarrée (micro' "$n"; then
        verifier "réunion : démarrée" oui oui; photo 20-reunion 5
        clic_droit; verifier "réunion : menu ouvert" oui "$(oui attendre 5 menu_ouvert)"; photo 21-menu
        # « q » choisit Quitter dans le menu. Entrée seulement si le menu est là : sinon elle répondrait à macOS.
        m=$("$O" messages | wc -l); n=$(compter 'arrêt demandé'); "$O" touche q; photo 22-menu 0
        ! menu_ouvert || "$O" touche retour
        verifier "question : affichée" oui "$(oui attendre 8 un_message_de_plus "$m")"; photo 23-question 0; "$O" messages
        sleep 3; verifier "question : pas d'arrêt sans réponse" non "$(oui plus_que 'arrêt demandé' "$n")"
        "$O" quitter "$p"; arretee "fin de session, question ouverte"
        verifier "question : retirée de l'écran" "$m" "$("$O" messages | wc -l)"
        verifier "réunion : enregistrement gardé" oui "$(oui plus_que 'audio gardé' 0)"
    else
        photo 20-refusee; non_verifie "réunion et question ouverte : la réunion ne démarre pas sur cette machine"; journal | tail -5
        "$O" quitter "$p"; arretee "quitter, sans réunion"
    fi

    note "== Réunion menée jusqu'au compte rendu"
    lancer compte-rendu; attendre 10 a_un_bouton; modele_pret "compte rendu" 60
    n=$(compter 'réunion démarrée (micro'); f=$(compter 'transcription finale de la réunion prête'); "$O" touche ctrl+alt+maj+r
    if attendre 15 plus_que 'réunion démarrée (micro' "$n"; then
        say -v Thomas "Bonjour, la réunion de demain matin commence à neuf heures."; sleep 6; photo 24-reunion-en-cours 0
        verifier "réunion : son de l'ordinateur ouvert, ou bulle qui dit qu'il manque" oui \
            "$(journal | tail -40 | grep -q "capture ouverte piste=\"son\|son de l'ordinateur : pas encore enregistré\|son de l'ordinateur : capture impossible" && echo oui || echo non)"
        "$O" touche ctrl+alt+maj+r
        verifier "réunion : transcription finale" oui "$(oui attendre 240 plus_que 'transcription finale de la réunion prête' "$f")"; photo 25-noms 4
        find "$HOME/Sooavoice" -type f | tee "$A/compte-rendu.txt"
        verifier "réunion : compte rendu écrit dans ~/Sooavoice" oui "$(oui grep -q '/Sooavoice/R.*\.md$' "$A/compte-rendu.txt")"
        verifier "réunion : rien dans Documents" non "$(oui test -e "$HOME/Documents/Sooavoice")"
    else non_verifie "compte rendu : la réunion ne démarre pas sur cette machine"; fi
    kill -TERM "$p"; arretee "signal d'arrêt, noms à donner"

    note "== Signal d'arrêt avec une question ouverte"
    lancer signal; attendre 10 a_un_bouton; modele_pret signal 60
    n=$(compter 'réunion démarrée (micro'); "$O" touche ctrl+alt+maj+r
    if attendre 15 plus_que 'réunion démarrée (micro' "$n"; then
        sleep 5; clic_droit; attendre 5 menu_ouvert
        m=$("$O" messages | wc -l); "$O" touche q; ! menu_ouvert || "$O" touche retour
        verifier "signal : question affichée" oui "$(oui attendre 8 un_message_de_plus "$m")"
        kill -TERM "$p"; arretee "signal d'arrêt, question ouverte"
        verifier "signal : question retirée de l'écran" "$m" "$("$O" messages | wc -l)"
    else
        non_verifie "signal d'arrêt, question ouverte : la réunion ne démarre pas sur cette machine"
        kill -TERM "$p"; arretee "signal d'arrêt, sans réunion"
    fi
else
    non_verifie "frappe, raccourcis, bouton, AX, réunion : l'accessibilité n'est pas accordée à ce terminal"
    kill -TERM "$p"; arretee "signal d'arrêt"
fi

note "== llama-server du paquet"
"$APP/Contents/MacOS/llama/llama-server" --list-devices 2>&1 | tee "$A/llama.txt"
verifier "llama-server : voit Metal" oui "$(oui grep -qi 'MTL\|Metal' "$A/llama.txt")"

note "== Ouverte par le Finder, avec ses propres autorisations"
ouvrir finder "$APP"
verifier "finder : grande fenêtre" oui "$(oui attendre 20 grande)"
verifier "finder : bouton flottant" oui "$(oui attendre 10 a_un_bouton)"; photo 30-finder 4
note "une seconde ouverture ramène la fenêtre"
open "$APP"; sleep 2; verifier "seconde ouverture : une seule application" 1 "$(applications | wc -l | tr -d ' ')"
"$O" quitter "$p"; arretee "finder : quitter"

note "== Ouverte depuis le .dmg"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$M" "$dmg"
ouvrir "depuis le dmg" "$M/Sooavoice.app"
verifier "depuis le dmg : grande fenêtre" oui "$(oui attendre 20 grande)"; photo 31-depuis-le-dmg 4
"$O" quitter "$p"; arretee "depuis le dmg : quitter"
if ! attendre 10 hdiutil detach -quiet "$M"; then
    lsof +f -- "$M" | tee "$A/dmg-occupe.txt"; note "dmg retenu par $(awk 'NR > 1 { print $1 }' "$A/dmg-occupe.txt" | sort -u | xargs) (tccd : la demande de micro attend une réponse)"
fi

note "== Application téléchargée (marque de quarantaine), par la voie normale"
xattr -w com.apple.quarantine "0181;$(printf %x "$(date +%s)");Safari;" "$APP"
n=$(compter 'prêt (écoute'); r=$("$O" refus | wc -l); open "$APP" >/dev/null 2>&1 & o=$!
refus_affiche() { [ "$("$O" refus | wc -l)" -gt "$r" ]; }
attendre 20 refus_affiche; photo 40-quarantaine 2; "$O" refus
# macOS crée le processus, puis le retient tant que son message (« non ouverte ») est à l'écran.
if plus_que 'prêt (écoute' "$n"; then note "quarantaine : macOS a laissé démarrer l'application (déjà ouverte sur cette machine)"
elif refus_affiche; then verifier "quarantaine : macOS affiche son message et n'ouvre pas, comme le dit docs/MAC.md" oui oui
else non_verifie "quarantaine : l'application n'a pas démarré, mais aucun message de macOS n'a été vu"; fi
kill "$o" 2>/dev/null; p=$(processus); [ -z "$p" ] || kill -9 "$p"

journal >"$A/journal.txt"; cp "$D/config.toml" "$A/" 2>/dev/null
verifier "journal : aucune panique" "" "$(journal | grep -i panic)"
find "$PLANTAGES" -newer "$debut" \( -iname '*sooavoice*' -o -iname '*llama*' \) -exec cp {} "$A/" \; 2>/dev/null
verifier "aucun rapport de plantage" "" "$(find "$PLANTAGES" -newer "$debut" \( -iname '*sooavoice*' -o -iname '*llama*' \) 2>/dev/null)"
note "$echecs échec(s), $non_verifies partie(s) non vérifiée(s)"
[ $echecs = 0 ]
