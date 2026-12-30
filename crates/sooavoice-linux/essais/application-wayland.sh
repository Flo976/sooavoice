#!/bin/bash
# L'application entière sous un vrai bureau Wayland sans écran (Mutter), avec un faux portail qui tape pour de
# vrai : dictée par « sooavoice basculer », « Fafao » refusé, bouton et bulles par XWayland. Dans le bac :
#   scripts/linux/bac.sh --son --lire DOSSIER_DU_PROGRAMME --lire VOIX --ecrire CAPTURES -- \
#       crates/sooavoice-linux/essais/wayland.sh mutter \
#       crates/sooavoice-linux/essais/application-wayland.sh PROGRAMME VOIX CAPTURES
# Demande la commande « basculer » (main.rs et app.rs). Avec kwin ou sway à la place de mutter : lancement, bouton, bulles et arrêt seulement, le faux portail ne
# sachant pas y taper.
# VOIX : voir scripts/linux/essai-complet.sh. Code de sortie : 0 si tout est réussi, 1 sinon.
set -u
X=$(realpath "$1") VOIX=$2 A=$3
D=$XDG_DATA_HOME/Sooavoice C=$XDG_CONFIG_HOME/Sooavoice
export LD_LIBRARY_PATH; LD_LIBRARY_PATH=$(dirname "$X")
echecs=0 p=
journal() { cat "$D"/logs/*.log* 2>/dev/null; }
compter() { journal | grep -c -- "$1"; }
verifier() { # verifier NOM VOULU OBTENU
    if [ "$2" = "$3" ]; then echo "RÉUSSI  $1"; else
        echecs=$((echecs + 1)); printf 'ÉCHOUÉ  %s\n    voulu  : %s\n    obtenu : %s\n' "$1" "$2" "$3"; fi
}
attendre() { # attendre SECONDES commande
    local fin=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do [ $SECONDS -lt $fin ] || return 1; sleep 0.2; done
}
plus_que() { [ "$(compter "$1")" -gt "$2" ]; }
journal_apres() { if attendre "$1" plus_que "$2" "$3"; then echo oui; else echo non; fi; }
dire() { paplay -d fil "$VOIX/$1.wav"; }
zone() {
    python3 -c 'import json,sys; print(json.dumps(sys.argv[1:3]))' "$1" "${2:-}" >&"$vers_zone"
    local r=null; read -r -t 20 r <&"$de_zone"; python3 -c 'import json,sys; print(json.loads(sys.argv[1]))' "$r"
}
zone_est() { [ "$(zone texte)" = "$1" ]; }
portail() { echo "$*" >&"$vers_portail"; local r; read -r -t 10 r <&"$de_portail"; echo "$r"; }
# Fenêtres X visibles de l'application : numéro, place, « yes » si elle est hors du bureau (bouton, bulle).
fenetres() {
    local w
    for w in $(xwininfo -root -tree | awk '/^ +0x/{print $1}'); do
        xwininfo -id "$w" 2>/dev/null | awk -v w="$w" '/Width/{l=$2} /Height/{h=$2} /Map State/{m=$3} /Override/{o=$NF} END{if (m=="IsViewable" && l>20) print w, l, h, o}'
    done | sort -u
}
hors_bureau() { fenetres | awk '$4 == "yes"'; }
photo() { local i=0 w; for w in $(fenetres | awk '{print $1}'); do import -window "$w" "$A/$1-$i.png" 2>/dev/null; i=$((i + 1)); done; }

pactl load-module module-null-sink sink_name=fil rate=48000 channels=2 >/dev/null
pactl load-module module-remap-source master=fil.monitor source_name=micro source_properties=device.description=Micro >/dev/null
pactl set-default-sink bac; pactl set-default-source micro
coproc LOGIND { python3 "$SOOAVOICE_ESSAIS/faux_logind.py"; }; read -r -t 10 _ <&"${LOGIND[0]}"
coproc PORTAIL { python3 "$SOOAVOICE_ESSAIS/faux_portail.py"; } 2>/dev/null
exec {de_portail}<&"${PORTAIL[0]}" {vers_portail}>&"${PORTAIL[1]}"; read -r -t 10 _ <&"$de_portail"
[ "$BUREAU" != mutter ] || portail utilisateur 65507 >/dev/null # le bureau a dès lors un clavier
mkdir -p "$C"; printf '[engine]\ncpu_only = true\nmodel_cpu = "ggml-small-q5_1.bin"\n' >"$C/config.toml"

"$X" basculer 2>"$A/sans-instance.txt"; verifier "basculer sans application : code" 1 $?
lancer() {
    local n m; n=$(compter 'prêt (écoute') m=$(compter 'mode CPU de secours')
    "$X" "$@" >"$A/sortie.txt" 2>&1 & p=$!
    verifier "application prête" oui "$(journal_apres 60 'prêt (écoute' "$n")"
    verifier "modèle chargé" oui "$(journal_apres 90 'mode CPU de secours' "$m")"
}
lancer
attendre 10 test -s "$C/portail.token"; verifier "autorisation demandée une fois et gardée" oui "$(portail etat | grep -q '"questions": 1' && [ -s "$C/portail.token" ] && echo oui)"
sleep 1; photo 01-lancement; fenetres
v=$(pgrep -P "$p" -x sooavoice | head -1)
verifier "fenêtres X11 (XWayland)" oui "$([ -n "$(fenetres)" ] && echo oui)"
verifier "GDK_BACKEND n'est pas imposé aux programmes lancés" "" "$(tr '\0' '\n' <"/proc/$v/environ" | grep GDK_BACKEND)"
verifier "bouton visible, hors du bureau" oui "$(hors_bureau | awk '$2 == $3 && $2 < 100 {print "oui"}')"
verifier "bulle visible, hors du bureau" oui "$([ -n "$(attendre 10 eval 'hors_bureau | grep -q " 378 "'; hors_bureau | awk '$2 == 378')" ] && echo oui)"

# Pages dont le texte change sous Wayland, par de vrais clics dans XWayland.
w=$(fenetres | awk '$4 == "no" && $2 > 900 {print $1}' | tail -1)
for page in Dictée:153 Réglages:674; do
    xdotool mousemove --window "$w" 100 "${page#*:}" click 1; sleep 1
    [ "${page%:*}" = Dictée ] || { xdotool mousemove --window "$w" 600 600 click --repeat 15 5; sleep 1; }
    import -window "$w" "$A/page-${page%:*}.png"
done
if [ "$BUREAU" != mutter ]; then
    n=$(compter 'écoute activée'); "$X" basculer
    verifier "basculer : écoute activée" oui "$(journal_apres 10 'écoute activée' "$n")"
    "$X" quitter; wait "$p"; verifier "quitter : code" 0 $?
    echo "$echecs échec(s)"; [ $echecs = 0 ]; exit
fi

coproc ZONE { GDK_BACKEND=wayland python3 "$SOOAVOICE_ESSAIS/zone.py" Essai "Zone d'essai"; } 2>/dev/null
exec {de_zone}<&"${ZONE[0]}" {vers_zone}>&"${ZONE[1]}"
zone texte >/dev/null; sleep 2; zone focus texte >/dev/null
portail utilisateur 120 >/dev/null; attendre 5 zone_est x; verifier "la zone Wayland a le clavier" x "$(zone texte)"; zone mettre "" >/dev/null

B="Bonjour, je voudrais réserver une table pour ce soir."
n=$(compter 'écoute activée'); "$X" basculer; verifier "basculer : code" 0 $?
verifier "basculer : écoute activée" oui "$(journal_apres 10 'écoute activée' "$n")"; sleep 1.5
dire dictee; attendre 25 zone_est "$B"; verifier "dictée dans une fenêtre Wayland" "$B" "$(zone texte)"; photo 02-dictee
B2="$B Le rendez-vous est déplacé à jeudi prochain."
dire efface; attendre 25 zone_est "$B2"; verifier "seconde phrase, jointe" "$B2" "$(zone texte)"
n=$(compter 'suivi de vos frappes indisponible'); dire fafao
verifier "Fafao : refusé" oui "$(journal_apres 25 'suivi de vos frappes indisponible' "$n")"; photo 03-fafao
sleep 1; verifier "Fafao : rien d'effacé" "$B2" "$(zone texte)"
n=$(compter 'Amboary'); dire amboary; verifier "Amboary : entendu" oui "$(journal_apres 25 'Amboary' "$n")"; photo 04-amboary
journal | grep Amboary | tail -2
verifier "Amboary : rien de réécrit" "$B2" "$(zone texte)"

# Un vrai terminal Wayland : la phrase y arrive, sans fin de ligne.
if command -v foot >/dev/null; then
    foot python3 -c 'import os, sys, tty; tty.setraw(0); f = open(sys.argv[1], "wb", 0)
while True: f.write(os.read(0, 4096))' "$A/terminal.txt" 2>"$A/foot.txt" & foot=$!
    attendre 10 test -e "$A/terminal.txt"; sleep 1; dire dictee
    attendre 25 grep -q "soir." "$A/terminal.txt"; sleep 1
    # Une espace devant : la phrase se joint à la précédente, la fenêtre étant inconnue.
    verifier "terminal : phrase seule, pas validée" "$B|" "$(sed 's/^ //' "$A/terminal.txt"; echo '|')"
    kill $foot; sleep 1
else echo "NON VÉRIFIÉ  terminal : foot absent"; fi

# Une fenêtre de Sooavoice devant : reconnue, rien n'y est tapé hors d'un champ de sa page.
"$X"; sleep 2; wmctrl -a Sooavoice; sleep 1
if xprop -root _NET_ACTIVE_WINDOW | grep -qv 0x0; then
    n=$(compter 'la fenêtre active est celle de Sooavoice'); dire dictee
    verifier "fenêtre de Sooavoice reconnue" oui "$(journal_apres 25 'la fenêtre active est celle de Sooavoice' "$n")"
else echo "NON VÉRIFIÉ  fenêtre de Sooavoice devant : Mutter ne l'a pas activée"; fi
n=$(compter 'écoute coupée'); "$X" basculer; verifier "basculer : écoute coupée" oui "$(journal_apres 10 'écoute coupée' "$n")"
"$X" quitter; wait "$p"; verifier "quitter : code" 0 $?
portail etat >/dev/null; lancer --autostart; sleep 2
verifier "second lancement : aucune question" oui "$(portail etat | grep -q '"questions": 1,' && echo oui)"
"$X" quitter; wait "$p"; verifier "quitter : code" 0 $?
journal >"$A/journal.txt"; verifier "aucune panique" "" "$(journal | grep -i panic)"
echo "$echecs échec(s)"; [ $echecs = 0 ]
