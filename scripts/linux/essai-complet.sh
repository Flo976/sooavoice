#!/bin/bash
# Essai de bout en bout de l'application Linux sous X11 : installation, dictée, « Fafao », « Amboary »,
# réunion, plantage, arrêts, désinstallation. Tout se passe dans le bac, avec un micro fictif et des voix de
# synthèse. Compter dix minutes sans carte graphique.
#
#   scripts/linux/essai-complet.sh PROGRAMME CAPTURES [LLAMA]
#
#   PROGRAMME   paquet .tar.gz, installé dans le bac puis retiré à la fin ; ou sooavoice compilé, avec ses
#               bibliothèques à côté
#   CAPTURES    dossier à remplir (hors de /mnt) : images de chaque écran, journal de l'application
#   LLAMA       dossier qui contient cpu/llama-server (par défaut, « llama » à côté du programme ;
#               inutile avec un paquet, qui contient le sien)
#
# Voix, hors versionnement, fabriquées sous Windows : scripts\make-essai-linux.ps1 (VOIX, par défaut
# testdata/essai-linux) et scripts\make-reunion-tts.ps1 -Dialogue 2 (REUNION, dossier avec micro.wav et
# systeme.wav). ETAPES="dictee reunion arrets" n'en joue qu'une partie ;
# RESUME, attente du résumé en secondes (600), à allonger sur un PC chargé.
# Code de sortie : 0 si tout est réussi, 1 sinon.
set -u
ici=$(dirname "$(realpath "$0")")

if [ "${BAC:-}" != 1 ]; then
    [ $# -ge 2 ] || { sed -n '2,20p' "$0"; exit 2; }
    exe=$(realpath -e "$1") || exit 2
    mkdir -p "$2"; captures=$(realpath "$2")
    case $exe in
        *.tar.gz) llama=$(dirname "$exe") ;;
        *) llama=$(realpath -e "${3:-$(dirname "$exe")/llama}") || exit 2 ;;
    esac
    voix=$(realpath -e "${VOIX:-$ici/../../testdata/essai-linux}") || exit 2
    reunion=$(realpath -e "${REUNION:-$ici/../../testdata/reunion-out/2}") || exit 2
    BAC_ECRAN=1500x950x24 exec bash "$ici/bac.sh" --trousseau --son --lire "$(dirname "$exe")" --lire "$llama" \
        --lire "$voix" --lire "$reunion" --ecrire "$captures" --env VOIX="$voix" --env REUNION="$reunion" \
        --env ETAPES="${ETAPES:-dictee reunion arrets}" --env RESUME="${RESUME:-600}" -- bash "$ici/essai-complet.sh" "$exe" "$captures" "$llama"
fi

# --- Dans le bac -----------------------------------------------------------------------------------
X=$1 A=$2 L=$3
outils=$ici/../../crates/sooavoice-linux/essais
R=$XDG_RUNTIME_DIR T=$(mktemp -d)
D=$XDG_DATA_HOME/Sooavoice C=$XDG_CONFIG_HOME/Sooavoice/config.toml
# Modèles lus à travers Windows : les copier en mémoire évite des lectures une page à la fois.
export LLAMA_ARG_LOAD_MODE=none
CHARGE='mode CPU de secours'
echecs=0 p=
journal() { cat "$D"/logs/*.log* 2>/dev/null; }
compter() { journal | grep -c -- "$1"; }
photo() { sleep "${2:-0.5}"; import -window root "$A/$1.png"; }
note() { printf '%s %s\n' "$(date +%T)" "$*"; }
verifier() { # verifier NOM VOULU OBTENU
    if [ "$2" = "$3" ]; then note "RÉUSSI  $1"; else
        echecs=$((echecs + 1)); note "ÉCHOUÉ  $1"; printf '    voulu  : %s\n    obtenu : %s\n' "$2" "$3"; fi
}
attendre() { # attendre SECONDES commande : code de la commande
    local fin=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do [ $SECONDS -lt $fin ] || return 1; sleep 0.2; done
}
plus_que() { [ "$(compter "$1")" -gt "$2" ]; }
# journal_apres SECONDES MOTIF AVANT : une ligne de plus avec ce motif
journal_apres() { if attendre "$1" plus_que "$2" "$3"; then echo oui; else echo non; fi; }
existe() { compgen -G "$1"; }
fenetre() { wmctrl -l | awk -v t="$1" '{ $1=$2=$3=""; sub(/^ +/, ""); if ($0 == t) n++ } END { exit !n }'; }
fils() { pgrep -P "$p" -x sooavoice | head -1; }
# Tout ce que l'application a pu laisser : elle-même, ses pages, le serveur du correcteur.
restes() { local n; for n in sooavoice WebKit llama-server; do pgrep -a "$n"; done | grep -v essai-complet; }
aucun_reste() { [ -z "$(restes)" ]; }

lancer() { # lancer NOM : attend « prêt » et le modèle
    local n m; n=$(compter 'prêt (écoute') m=$(compter "$CHARGE")
    "$X" >"$A/sortie-$1.txt" 2>&1 &
    p=$!
    verifier "$1 : application prête" oui "$(journal_apres 60 'prêt (écoute' "$n")"
    verifier "$1 : modèle chargé" oui "$(journal_apres 90 "$CHARGE" "$m")"
}
finir() { # finir NOM : attend la sortie, sans processus restant
    local t=$SECONDS code
    attendre 40 eval '! kill -0 '"$p" || { verifier "$1 : l'application s'arrête" oui non; kill -KILL "$p"; }
    wait "$p"; code=$?
    note "$1 : sortie $code en $((SECONDS - t)) s"
    verifier "$1 : code de sortie" 0 $code
    attendre 5 aucun_reste; verifier "$1 : aucun processus restant" "" "$(restes)"
}
dire() { paplay -d fil "$VOIX/$1.wav"; }
zone() { # zone COMMANDE [ARGUMENT] : réponse de la fenêtre GTK
    python3 -c 'import json,sys; print(json.dumps(sys.argv[1:3]))' "$1" "${2:-}" >&"$vers_zone"
    local r=null; read -r -t 20 r <&"$de_zone"; python3 -c 'import json,sys; print(json.loads(sys.argv[1]))' "$r"
}
vider() { # comme un utilisateur : tout sélectionner, puis effacer
    xdotool key ctrl+a BackSpace; attendre 5 zone_est ""; sleep 0.3
}
zone_est() { [ "$(zone texte)" = "$1" ]; }
historique() { # dernier texte de l'historique
    python3 - "$D"/historique/*.jsonl <<'P'
import json, sys
print(json.loads(open(sys.argv[-1], encoding="utf-8").read().splitlines()[-1])["text"])
P
}
cliquer() { # cliquer TITRE X Y : dans la fenêtre, depuis la droite ou le bas si négatif
    local x y l h
    read -r x y l h <<<"$(xwininfo -id "$(wmctrl -l | awk -v t="$1" '{ i=$1; $1=$2=$3=""; sub(/^ +/, ""); if ($0 == t) { print i; exit } }')" |
        awk '/Absolute|Width|Height/ { printf "%s ", $NF }')"
    xdotool mousemove $((x + ($2 < 0 ? l : 0) + $2)) $((y + ($3 < 0 ? h : 0) + $3)) click 1
}

paquet=
if [[ $X == *.tar.gz ]]; then
    # Étape 1 : dans un dossier personnel vide. Le programme n'a ensuite ni LD_LIBRARY_PATH ni réglage de
    # llama-server : il doit tout trouver à côté de lui.
    note "== Installation"
    paquet=$X
    mkdir "$T/paquet"; tar xzf "$paquet" -C "$T/paquet"
    bash "$T"/paquet/*/installer.sh; verifier "installation : code" 0 $?
    rm -r "$T/paquet"
    X=$HOME/.local/opt/sooavoice/sooavoice L=
    verifier "installation : commande" "$X" "$(realpath "$HOME/.local/bin/sooavoice")"
    verifier "installation : lanceur" "Exec=\"$X\"" "$(grep ^Exec= "$XDG_DATA_HOME/applications/sooavoice.desktop")"
    verifier "installation : icônes" 8 "$(find "$XDG_DATA_HOME/icons" -name sooavoice.png | wc -l)"
    verifier "installation : le programme répond" 0 "$("$X" --version >&2; echo $?)"
    # Remise en place par-dessus, comme une mise à jour.
    mkdir "$T/paquet"; tar xzf "$paquet" -C "$T/paquet"; bash "$T"/paquet/*/installer.sh >/dev/null
    verifier "réinstallation par-dessus : code" 0 $?; rm -r "$T/paquet"
else
    export LD_LIBRARY_PATH; LD_LIBRARY_PATH=$(dirname "$X")
fi

openbox --sm-disable >"$R/openbox" 2>&1 &
attendre 10 eval 'xprop -root _NET_SUPPORTING_WM_CHECK | grep -q "#"'
xsetroot -solid '#7a8aa5'; setxkbmap fr
# Micro fictif : la sortie « fil », reprise par une vraie source (un moniteur est refusé comme micro).
pactl load-module module-null-sink sink_name=fil rate=48000 channels=2 >/dev/null
pactl load-module module-remap-source master=fil.monitor source_name=micro source_properties=device.description=Micro >/dev/null
pactl set-default-sink bac; pactl set-default-source micro
# Sans logind, l'application ne sait pas si la session est verrouillée et refuse d'écrire.
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$R/faux-systeme
dbus-daemon --session --nofork --nopidfile --address="$DBUS_SYSTEM_BUS_ADDRESS" >"$R/bus2" 2>&1 &
attendre 10 test -S "$R/faux-systeme"
coproc LOGIND { python3 "$outils/faux_logind.py" 2>"$R/logind"; }
read -r -t 10 _ <&"${LOGIND[0]}"
coproc ZONE { python3 "$outils/zone.py" Essai "Zone d'essai" 2>"$R/zone"; } 2>/dev/null
# Copies : les tubes d'un coprocessus sont fermés dans les sous-shells d'un « | ».
exec {de_zone}<&"${ZONE[0]}" {vers_zone}>&"${ZONE[1]}"
attendre 10 fenetre "Zone d'essai"

mkdir -p "$(dirname "$C")"
cat >"$C" <<T
[engine]
cpu_only = true
model_cpu = "ggml-small-q5_1.bin"
[correcteur]
dossier_llama = "$L"
T

note "== Lancement"
lancer depart
attendre 20 fenetre Sooavoice; photo 01-accueil 2
wmctrl -c Sooavoice; sleep 1
wmctrl -a "Zone d'essai"; zone focus texte >/dev/null; photo 02-bouton

activer() { # raccourci d'écoute, avec le clavier
    local n; n=$(compter 'écoute activée'); xdotool key ctrl+alt+space
    verifier "$1 : écoute activée par Ctrl+Alt+Espace" oui "$(journal_apres 10 'écoute activée' "$n")"; sleep 1.5
}

if [[ $ETAPES == *dictee* ]]; then
    note "== Dictée"
    B="Bonjour, je voudrais réserver une table pour ce soir."
    activer dictée; photo 03-ecoute
    t=$(date +%s%N); dire dictee; f=$(date +%s%N)
    attendre 25 zone_est "$B"; note "texte écrit $((($(date +%s%N) - f) / 1000000)) ms après la fin du son"
    verifier "dictée : texte exact dans la zone GTK" "$B" "$(zone texte)"
    attendre 5 eval '[ "$(historique)" = "$B" ]'
    verifier "dictée : même texte dans l'historique" "$B" "$(historique)"
    photo 04-dictee

    note "== Fafao"
    B2="$B Le rendez-vous est déplacé à jeudi prochain."
    dire efface; attendre 25 zone_est "$B2"
    verifier "Fafao : seconde phrase à la suite" "$B2" "$(zone texte)"
    dire fafao; attendre 25 zone_est "$B Le rendez-vous"
    verifier "Fafao : cinq derniers mots effacés" "$B Le rendez-vous" "$(zone texte)"
    photo 05-fafao

    note "== Amboary"
    vider
    F="Les factures que tu m'as envoyé hier sont arrivées ce matin."
    dire corrige; attendre 25 zone_est "$F"
    verifier "Amboary : phrase fautive écrite telle que dite" "$F" "$(zone texte)"
    n=$(compter '« Amboary » (corriger)'); f=$SECONDS; dire amboary
    verifier "Amboary : correction faite" oui "$(journal_apres 240 '« Amboary » (corriger)' "$n")"
    note "correction en $((SECONDS - f)) s, chargement du modèle compris"
    [ -z "$paquet" ] || verifier "Amboary : llama-server du paquet installé" "$(dirname "$X")/llama/cpu/llama-server" \
        "$(readlink "/proc/$(pgrep -x llama-server | head -1)/exe")"
    verifier "Amboary : phrase corrigée" "Les factures que tu m'as envoyées hier sont arrivées ce matin." "$(zone texte | tr '’' "'")"
    photo 06-amboary

    note "== Écran verrouillé"
    n=$(compter 'session verrouillée'); echo "verrou 1" >&"${LOGIND[1]}"
    verifier "verrou : écoute coupée" oui "$(journal_apres 10 'session verrouillée' "$n")"
    avant=$(zone texte); dire dictee; sleep 5
    verifier "verrou : rien d'écrit" "$avant" "$(zone texte)"
    echo "verrou 0" >&"${LOGIND[1]}"; sleep 1

    note "== Seconde ouverture"
    timeout 20 "$X" >"$A/sortie-seconde.txt" 2>&1; verifier "seconde ouverture : code" 0 $?
    attendre 10 fenetre Sooavoice; verifier "seconde ouverture : la fenêtre revient" 0 $?
    verifier "seconde ouverture : une seule application" 1 "$(pgrep -P "$p" -x sooavoice | wc -l)"
    photo 07-seconde 2
    i=8
    for page in Dictée:153 Réunions:191 Vocabulaire:229 Historique:267 Réglages:-86; do
        cliquer Sooavoice 100 "${page#*:}"; photo "$(printf %02d $i)-${page%:*}" 1; i=$((i + 1))
    done
    wmctrl -c Sooavoice; sleep 1
fi

# reunion_courte SECONDES : les deux pistes en même temps, micro et son de l'ordinateur
reunion_courte() {
    python3 - "$1" "$REUNION" "$T" <<'P'
import array, sys, wave
for n in ("micro", "systeme"):
    o = open(f"{sys.argv[2]}/{n}.wav", "rb").read()
    # Virgule flottante 32 bits mono, que le module wave de Python ne lit pas.
    f, d = o.index(b"fmt ") + 8, o.index(b"data") + 8
    hz = int.from_bytes(o[f + 4:f + 8], "little")
    assert (o[f + 2], o[f + 14]) == (1, 32), "piste inattendue"
    sons = array.array("f", o[d:d + 4 * hz * int(sys.argv[1])])
    with wave.open(f"{sys.argv[3]}/{n}.wav", "wb") as s:
        s.setnchannels(1); s.setsampwidth(2); s.setframerate(hz)
        s.writeframes(array.array("h", (int(max(-1, min(1, x)) * 32767) for x in sons)).tobytes())
P
    paplay -d fil "$T/micro.wav" & local a=$!
    paplay -d bac "$T/systeme.wav"; wait $a
}
commencer() {
    local n; n=$(compter 'réunion démarrée (micro'); xdotool key ctrl+alt+shift+r
    verifier "$1 : réunion démarrée" oui "$(journal_apres 20 'réunion démarrée (micro' "$n")"
    attendre 10 fenetre Réunion; sleep 2
}

if [[ $ETAPES == *reunion* ]]; then
    note "== Réunion"
    wmctrl -a "Zone d'essai"; commencer réunion
    verifier "réunion : le clavier reste à la zone" "Zone d'essai" "$(xdotool getactivewindow getwindowname)"
    reunion_courte 50; sleep 8; photo 20-reunion
    n=$(compter 'réunion arrêtée'); xdotool key ctrl+alt+shift+r
    verifier "réunion : arrêtée" oui "$(journal_apres 20 'réunion arrêtée' "$n")"; photo 21-preparation 1
    attendre 240 fenetre "Fin de réunion"; verifier "réunion : noms demandés" 0 $?
    photo 22-noms 3
    M=("$HOME"/Documents/Sooavoice/Réunions/*/transcription.md)
    verifier "réunion : compte rendu déjà enregistré" oui "$([ -s "${M[0]}" ] && echo oui)"
    cliquer "Fin de réunion" -90 -33; sleep 4; photo 23-mots
    M=("$HOME"/Documents/Sooavoice/Réunions/*/transcription.md)
    cp "${M[0]}" "$A/transcription.md"
    # Une phrase de chaque piste, et les personnes à distance distinguées.
    verifier "réunion : piste du micro" oui "$(grep -qi 'point hebdomadaire' "${M[0]}" && echo oui)"
    verifier "réunion : piste de l'ordinateur" oui "$(grep -qi 'formulaire de contact' "${M[0]}" && echo oui)"
    verifier "réunion : moi et plusieurs personnes" oui "$(grep -q 'Moi' "${M[0]}" && [ "$(grep -o 'Intervenant [0-9]*' "${M[0]}" | sort -u | wc -l)" -ge 2 ] && echo oui)"
    note "résumé : attente (le modèle travaille sur le processeur)"
    attendre "$RESUME" existe "$(dirname "${M[0]}")/resume.md"; verifier "réunion : résumé écrit" 0 $?
    verifier "réunion : le résumé a un contenu" oui "$(grep -q '^- ' "$(dirname "${M[0]}")/resume.md" && echo oui)"
    cp "$(dirname "${M[0]}")"/resume.* "$A/" 2>/dev/null; photo 24-fin 2
    for w in $(wmctrl -l | awk '/ (Fin de réunion|Réunion)$/{print $1}'); do wmctrl -i -c "$w"; done; sleep 2
fi

if [[ $ETAPES == *arrets* ]]; then
    note "== Plantage"
    v=$(fils); n=$(compter 'prêt (écoute'); m=$(compter "$CHARGE"); f=$SECONDS; kill -ABRT "$v"
    verifier "plantage : relancée toute seule" oui "$(journal_apres 60 'prêt (écoute' "$n")"; note "relancée en $((SECONDS - f)) s"
    verifier "plantage : nouveau processus" oui "$([ -n "$(fils)" ] && [ "$(fils)" != "$v" ] && echo oui)"
    photo 30-relancee 3
    attendre 60 plus_que "$CHARGE" "$m"
    B="Bonjour, je voudrais réserver une table pour ce soir."
    wmctrl -a "Zone d'essai"; zone focus texte >/dev/null; vider
    activer "après le plantage"; dire dictee; attendre 40 zone_est "$B"
    verifier "plantage : la dictée remarche" "$B" "$(zone texte)"

    note "== Quitter"
    "$X" quitter; verifier "quitter : commande" 0 $?; finir quitter

    note "== Signal d'arrêt pendant une réunion"
    lancer signal; wmctrl -c Sooavoice; sleep 1; commencer signal; reunion_courte 15
    kill -TERM "$p"; finir signal
    n=$(compter 'réunion interrompue : enregistrement gardé'); lancer reprise
    verifier "signal : réunion retrouvée au lancement" oui "$(journal_apres 5 'réunion interrompue : enregistrement gardé' "$n")"
    photo 31-reprise 3

    note "== Arrêt du poste pendant une réunion, question ouverte"
    wmctrl -c Sooavoice; sleep 1; commencer poste; dire dictee
    timeout 20 "$X" >/dev/null 2>&1; attendre 10 fenetre Sooavoice
    # « Quitter » du menu du bouton : question, qui occupe la boucle.
    read -r bx by <<<"$(for w in $(xdotool search --onlyvisible --name '^Sooavoice$'); do xwininfo -id "$w" | awk '/Absolute.*X/{x=$NF} /Absolute.*Y/{y=$NF} /Override/{if ($NF=="yes") print x, y}'; done | head -1)"
    xdotool mousemove $((bx + 20)) $((by + 20)) click 3; photo 32-menu 1
    xdotool key Up Return; photo 33-question 2
    echo arret >&"${LOGIND[1]}"; read -r -t 15 leve <&"${LOGIND[0]}"
    verifier "arrêt du poste : retenu jusqu'à l'enregistrement, puis libéré" levé "${leve:-}"
    finir "arrêt du poste"
else
    "$X" quitter; finir quitter
fi

journal >"$A/journal.txt"
if [ -n "$paquet" ]; then
    note "== Désinstallation"
    avant=$(find "$D" "$(dirname "$C")" "$HOME/Documents" -type f -not -path '*/models/*' | sort)
    # Démarrage avec la session : l'inscription de ce programme part avec lui, celle d'un autre reste.
    mkdir -p "$XDG_CONFIG_HOME/autostart"
    printf '[Desktop Entry]\nExec="%s" --autostart\n' "$X" >"$XDG_CONFIG_HOME/autostart/sooavoice.desktop"
    bash "$(dirname "$X")/desinstaller.sh"; verifier "désinstallation : code" 0 $?
    verifier "désinstallation : plus rien du programme" "" \
        "$(find "$HOME" -path "$D/models" -prune -o -iname '*sooavoice*' -print | grep -vE '^('"$D|$(dirname "$C")|$HOME/Documents/Sooavoice"')(/|$)')"
    verifier "désinstallation : réglages, historique et réunions gardés" "$avant" \
        "$(find "$D" "$(dirname "$C")" "$HOME/Documents" -type f -not -path '*/models/*' | sort)"
fi
verifier "journal : aucune panique" "" "$(journal | grep -i 'panic')"
note "$echecs échec(s)"
[ $echecs = 0 ]
