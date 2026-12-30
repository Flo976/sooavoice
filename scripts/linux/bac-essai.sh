#!/bin/bash
# Essai de bac.sh : scripts/linux/bac-essai.sh. Chaque interdiction a son témoin : la même action
# réussit hors du bac (sous WSL), sinon l'essai ne prouverait rien. Les témoins ne font que lire.
set -uo pipefail
ici=$(dirname "$(realpath "$0")")
bac() { "$ici/bac.sh" "$@"; }
echecs=0
note() { # note code texte
    if [ "$1" = 0 ]; then echo "ok     $2"; else echo "ECHEC  $2"; echecs=$((echecs + 1)); fi
}
oui() { local t=$1; shift; "$@" >"$tmp/sortie" 2>&1; local c=$?; note $c "$t"; [ $c = 0 ] || sed 's/^/       | /' "$tmp/sortie"; }
non() { local t=$1; shift; if "$@" >"$tmp/sortie" 2>&1; then note 1 "$t"; else note 0 "$t"; fi; }
# Un refus du bac (125) ou une commande absente (126, 127) n'est pas l'échec attendu de la commande.
echoue_dedans() { # texte, options et commande
    local t=$1 c=0; shift
    bac "$@" >"$tmp/sortie" 2>&1 || c=$?
    case $c in 0 | 125 | 127) note 1 "$t (code $c)"; sed 's/^/       | /' "$tmp/sortie" ;; *) note 0 "$t" ;; esac
}
refuse() { local t=$1 c=0; shift; bac "$@" >"$tmp/sortie" 2>&1 || c=$?; [ $c = 125 ]; note $? "$t"; }

mkdir -p "$HOME/.cache"
tmp=$(mktemp -d "$HOME/.cache/bac-essai.XXXXXX")
cache=$(mktemp -d "$HOME/.bac-essai.XXXXXX")
trap 'rm -rf "$tmp" "$cache"' EXIT
outils=${BAC_OUTILS-$HOME/sooavoice-outils}
wsl=''; [ ! -d /mnt/wslg ] || wsl=1

echo "# Commande"
[ "$(bac printf '%s|' 'a b' '' "c'd")" = "a b||c'd|" ]; note $? "arguments transmis tels quels"
[ "$(echo entrée | bac cat)" = entrée ]; note $? "entrée standard transmise"
bac bash -c 'exit 7'; [ $? = 7 ]; note $? "code de sortie transmis"
[ "$(bac id -u)" = "$(id -u)" ]; note $? "utilisateur ordinaire, pas administrateur"
echoue_dedans "aucun démontage possible" umount /mnt
[ "$(bac --env ESSAI=oui printenv ESSAI)" = oui ]; note $? "--env"
[ "$(SECRET=x bac bash -c 'echo ${SECRET-absent}')" = absent ]; note $? "environnement d'origine non transmis"

echo "# Écran"
[ -z "$wsl" ] || oui "témoin : l'écran de WSLg répond dehors" env DISPLAY=:0 xdpyinfo
oui "écran privé" bac bash -c '[ "$DISPLAY" = :99 ] && xdpyinfo | grep -q "dimensions: *1280x800"'
echoue_dedans "DISPLAY=:0 ne mène nulle part" env DISPLAY=:0 xdpyinfo
echoue_dedans "ni par TCP" env DISPLAY=127.0.0.1:0 xdpyinfo
oui "aucune trace de Wayland" bac bash -c '[ -z "${WAYLAND_DISPLAY-}" ] && [ ! -e /mnt/wslg ] && ! find /run /tmp /mnt -name "wayland-*" | grep .'
refuse "--env DISPLAY=:0 refusé" --env DISPLAY=:0 true
refuse "--env WAYLAND_DISPLAY refusé" --env WAYLAND_DISPLAY=wayland-0 true
refuse "--env PULSE_SERVER refusé" --env PULSE_SERVER=unix:/mnt/wslg/PulseServer true

echo "# Son"
if [ -n "$wsl" ]; then
    lib=$outils/racine/usr/lib/x86_64-linux-gnu
    oui "témoin : le son de WSLg répond dehors" env LD_LIBRARY_PATH="$lib:$lib/pulseaudio" \
        PULSE_SERVER=unix:/mnt/wslg/PulseServer "$outils/racine/usr/bin/pactl" info
fi
echoue_dedans "aucun serveur de son par défaut" pactl info
echoue_dedans "celui de WSLg est hors d'atteinte" env PULSE_SERVER=unix:/mnt/wslg/PulseServer pactl info
oui "--son : sortie fictive seule" bac --son bash -c '
    pactl info | grep -q "Default Source: bac.monitor" && [ "$(pactl list short sinks | wc -l)" = 1 ]'

echo "# Windows"
if [ -n "$wsl" ]; then
    cp /mnt/c/Windows/System32/whoami.exe "$tmp/"
    oui "témoin : un programme Windows se lance dehors" "$tmp/whoami.exe"
    echoue_dedans "aucun programme Windows ne se lance" --lire "$tmp" "$tmp/whoami.exe"
    echoue_dedans "même avec la liaison de WSL" --lire "$tmp" env WSL_INTEROP="${WSL_INTEROP-/run/WSL/1_interop}" "$tmp/whoami.exe"
fi
oui "/mnt est vide" bac bash -c '! find /mnt -type f | grep .'
oui "ni docker, ni bus du système" bac bash -c '[ ! -e /run/docker.sock ] && [ ! -e /run/dbus ]'

echo "# Réseau"
oui "interface locale active" bac python3 -c '
import socket
s = socket.create_server(("127.0.0.1", 0)); c = socket.create_connection(s.getsockname(), 2); s.accept()'
non "réseau extérieur coupé" bac python3 -c 'import socket; socket.create_connection(("1.1.1.1", 443), 3)'

echo "# Dossiers"
oui "HOME et XDG_* temporaires" bac bash -c '
    for d in "$HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_RUNTIME_DIR" /tmp; do
        echo "$d" && [ "$(stat -f -c %T "$d")" = tmpfs ] && touch "$d/essai" || exit 1
    done
    [ "$HOME" != "'"$HOME"'" ] && [ -z "$(ls -A "$XDG_CONFIG_HOME" | grep -v essai)" ]'
oui "rien n'en reste" bac bash -c '[ ! -e "$HOME/essai" ] && [ ! -e /tmp/essai ]'
touch "$tmp/fichier"
oui "dossier personnel masqué" bac test ! -e "$tmp/fichier"
oui "--lire le montre" bac --lire "$tmp" test -e "$tmp/fichier"
echoue_dedans "--lire n'autorise pas l'écriture" --lire "$tmp" touch "$tmp/fichier"
oui "--ecrire l'autorise" bac --ecrire "$tmp" touch "$tmp/nouveau"
[ -e "$tmp/nouveau" ]; note $? "et l'écriture est bien arrivée dehors"
echoue_dedans "système en lecture seule" touch /usr/essai-bac
refuse "--lire du dossier personnel refusé" --lire "$HOME" true
refuse "--lire de / refusé" --lire / true
touch "$cache/jeton"
refuse "dossier caché refusé" --lire "$cache" true
refuse "un fichier dedans aussi" --lire "$cache/jeton" true
refuse "même par un lien" --lire "$(ln -s "$cache" "$tmp/lien-cache" && echo "$tmp/lien-cache")" true
refuse "--ecrire aussi" --ecrire "$cache" true
for d in .cargo .rustup; do [ ! -d "$HOME/$d" ] || oui "$d permis" bac --lire "$HOME/$d" true; done
refuse "--ecrire sous /mnt refusé" --ecrire /mnt/c/ProgramData true
m=${BAC_MODELES-}
[ -n "$m" ] || for m in /mnt/c/Users/*/AppData/Local/Sooavoice/models; do break; done
if [ -d "$m" ]; then
    refuse "--lire du dossier de Sooavoice refusé" --lire "$(dirname "$m")" true
    refuse "même par un lien" --lire "$(ln -s "$(dirname "$m")" "$tmp/lien" && echo "$tmp/lien")" true
fi

echo "# Modèles"
oui "modèles lisibles" bac bash -c 'cd "$XDG_DATA_HOME/Sooavoice/models" && set -- ggml-*.bin && head -c 4 "$1" | grep -q lmgg'
echoue_dedans "écriture refusée" bash -c 'touch "$XDG_DATA_HOME/Sooavoice/models/essai-bac"'
[ -d "$m" ] && [ ! -e "$m/essai-bac" ]; note $? "et rien n'est arrivé dans le vrai dossier"
oui "rien d'autre de Sooavoice" bac bash -c '[ "$(ls -A "$XDG_DATA_HOME/Sooavoice")" = models ]'

mkdir "$tmp/modeles"; touch "$tmp/modeles/marque"
BAC_MODELES=$tmp/modeles oui "BAC_MODELES : autre dossier" bac bash -c 'test -e "$XDG_DATA_HOME/Sooavoice/models/marque"'
BAC_MODELES=$cache refuse "BAC_MODELES : dossier caché refusé" true
BAC_MODELES=$HOME refuse "BAC_MODELES : dossier personnel refusé" true
BAC_MODELES=$tmp/lien-cache refuse "BAC_MODELES : même par un lien" true
BAC_MODELES=$tmp/modeles/marque refuse "BAC_MODELES : fichier refusé" true
BAC_MODELES=$tmp/absent refuse "BAC_MODELES : dossier absent refusé" true
[ ! -d "$m" ] || BAC_MODELES=$(dirname "$m") refuse "BAC_MODELES : dossier de Sooavoice refusé" true

echo "# D-Bus et trousseau"
oui "bus de session privé" bac bash -c 'dbus-send --session --print-reply --dest=org.freedesktop.DBus / org.freedesktop.DBus.ListNames && [ ! -e /run/user ]'
echoue_dedans "sans --trousseau, aucun service de secrets" bash -c 'echo clair | secret-tool store --label=essai cle essai'
oui "--trousseau : aller-retour" bac --trousseau bash -c '
    echo -n clair | secret-tool store --label=essai cle essai && [ "$(secret-tool lookup cle essai)" = clair ]'
non "le secret n'a pas survécu" bac --trousseau bash -c 'secret-tool lookup cle essai | grep .'

echo "# Processus"
marque=$((RANDOM + 100000))
trap 'rm -rf "$tmp" "$cache"; pkill -f "^sleep $marque"' EXIT
bac bash -c "setsid sleep $marque & disown; sleep 0.2" >/dev/null 2>&1
non "un processus détaché meurt avec le bac" pgrep -f "^sleep $marque"
"$ici/bac.sh" sleep $marque >/dev/null 2>&1 & p=$!
for _ in $(seq 100); do pgrep -f "^sleep $marque" >/dev/null && break; sleep 0.1; done
oui "témoin : la commande longue tourne" pgrep -f "^sleep $marque"
kill -TERM $p; wait $p; sleep 0.3
non "SIGTERM au bac arrête tout" pgrep -f "^sleep $marque"
"$ici/bac.sh" sleep $marque >/dev/null 2>&1 & p=$!
for _ in $(seq 100); do pgrep -f "^sleep $marque" >/dev/null && break; sleep 0.1; done
oui "un processus du dehors est invisible" bac bash -c "! pgrep -f '^sleep $marque'"
kill -KILL $p; wait $p 2>/dev/null; sleep 0.3
non "SIGKILL aussi" pgrep -f "^sleep $marque"
bac bash -c 'kill -INT $$; sleep 1'; [ $? = 130 ]; note $? "SIGINT n'est pas ignoré par la commande"

echo
[ $echecs = 0 ] && echo "bac : tout est bon" || { echo "bac : $echecs échec(s)"; exit 1; }
