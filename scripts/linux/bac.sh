#!/bin/bash
# Bac à sable des essais Linux, surtout sous WSL : lance une commande sans qu'elle puisse atteindre
# l'écran, le son, les programmes Windows ni les données de l'utilisateur. Sans sudo.
#
#   scripts/linux/bac.sh [options] [--] commande [arguments]
#
#   --trousseau        vrai gnome-keyring, déverrouillé (sinon, aucun service de secrets)
#   --son              PulseAudio privé : sortie fictive « bac », son moniteur est l'entrée par défaut
#   --sans-outils      sans les outils dépliés de ~/sooavoice-outils : le système tel qu'installé
#   --lire CHEMIN      rend visible un chemin de plus, en lecture seule (aucun dossier caché du dossier
#                      personnel, sauf .cargo, .rustup et .cache)
#   --ecrire CHEMIN    rend visible un chemin de plus, en écriture (jamais sous /mnt)
#   --env NOM=VALEUR   variable de plus (l'environnement d'origine n'est pas transmis)
#
# Variables : BAC_MODELES (dossier des modèles, soumis aux mêmes refus), BAC_OUTILS (outils dépliés), BAC_ECRAN.
#
# Visibles : le système en lecture seule ; ce dépôt, en écriture s'il n'est pas sous /mnt ; cargo et
# rustup ; les modèles, en lecture seule, dans $XDG_DATA_HOME/Sooavoice/models. Le reste du dossier
# personnel, /mnt, /run et /tmp sont remplacés par des dossiers vides, perdus à la fin. Aucun réseau
# hors 127.0.0.1. Tout processus lancé dans le bac meurt avec lui.
# Code de sortie : celui de la commande, ou 125 si le bac lui-même a échoué.
set -euo pipefail

erreur() { echo "bac.sh : $*" >&2; exit 125; }

# Attend au plus dix secondes que la commande donnée réussisse.
attendre() {
    local i
    for i in $(seq 200); do "$@" >/dev/null 2>&1 && return 0; sleep 0.05; done
    return 1
}

# Prend une liste précédée de sa longueur dans les arguments : prendre_liste NOM "$@", puis
# shift de $pris arguments.
prendre_liste() {
    local -n liste=$1
    local n=$2
    shift 2
    liste=("${@:1:n}")
    pris=$((n + 1))
}

# --- 2. Administrateur du seul bac : montages ------------------------------------------------------
montages() {
    set -E
    trap 'erreur "création du bac impossible (ligne $LINENO)"' ERR
    local lire ecrire pris
    prendre_liste lire "$@"; shift "$pris"
    prendre_liste ecrire "$@"; shift "$pris"

    # /run devient privé (docker, D-Bus du système, liaison avec Windows) et sert de réserve : ce qui
    # doit rester visible y est mis de côté avant que son emplacement ne soit masqué.
    mount -t tmpfs -o mode=755 bac /run
    mkdir /run/reserve
    local n=0 c cibles=()
    reserver() { # reserver ro|rw source cible
        local r=/run/reserve/$n
        if [ -d "$2" ]; then mkdir "$r"; else : >"$r"; fi
        mount --bind "$2" "$r"
        [ "$1" = rw ] || mount -o remount,bind,ro "$r"
        cibles+=("$3")
        n=$((n + 1))
    }
    for c in "${lire[@]}"; do reserver ro "$c" "$c"; done
    for c in "${ecrire[@]}"; do reserver rw "$c" "$c"; done
    [ -z "$BAC_MODELES" ] || reserver ro "$BAC_MODELES" "$XDG_DATA_HOME/Sooavoice/models"

    # Les outils se posent sur le système, comme s'ils étaient installés.
    if [ -n "$BAC_OUTILS" ]; then
        # Dossier par dossier : WSL monte des choses dans /usr/lib, ce qui interdit /usr d'un bloc.
        # llvm-18, absent du système, reste lu dans le dossier des outils.
        local o=$BAC_OUTILS/racine
        for c in "$o"/etc "$o"/usr/{bin,include,libexec,share,lib/*}; do
            [ -d "$c" ] && [ -d "${c#"$o"}" ] || continue
            mount -t overlay -o "lowerdir=$c:${c#"$o"}" bac "${c#"$o"}"
        done
    fi

    # Dossiers de Windows, où qu'ils soient montés.
    findmnt -rn -t 9p,drvfs,virtiofs -o TARGET | { grep -v '^/run/' || true; } | while read -r c; do
        mount -t tmpfs bac "$(printf '%b' "$c")"
    done
    # Le système passe en lecture seule, les endroits personnels sont vidés.
    mount -o remount,bind,ro /
    for c in "$BAC_PERSONNEL" /mnt /tmp /var/tmp /dev/shm; do mount -t tmpfs -o mode=1777 bac "$c"; done
    # /init lance les programmes Windows sous WSL.
    [ ! -e /init ] || mount --bind /dev/null /init

    for c in "${!cibles[@]}"; do
        mkdir -p "$(dirname "${cibles[c]}")"
        if [ -d "/run/reserve/$c" ]; then mkdir -p "${cibles[c]}"; else : >"${cibles[c]}"; fi
        mount --move "/run/reserve/$c" "${cibles[c]}"
    done
    rm -r --one-file-system /run/reserve

    mkdir -m 1777 /tmp/.X11-unix /tmp/.ICE-unix
    mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME"
    mkdir -m 700 "$XDG_RUNTIME_DIR"
    ip link set lo up

    cd "$BAC_DEPART" 2>/dev/null || cd "$HOME"
    # Retour à l'utilisateur ordinaire, sans droit sur les montages ci-dessus.
    exec unshare --user --map-user="$BAC_UID" --map-group="$BAC_GID" "$BASH" "$BAC_SCRIPT" __services "$@"
}

# --- 3. Utilisateur ordinaire : services, puis commande ---------------------------------------------
services() {
    set -E
    trap 'erreur "services du bac impossibles (ligne $LINENO)"' ERR
    local vars pris j=$XDG_RUNTIME_DIR/journaux code=0
    prendre_liste vars "$@"; shift "$pris"
    mkdir "$j"

    # Toujours :99, pour que :0, l'écran de l'utilisateur sous WSLg, ne désigne jamais rien ici.
    Xvfb :99 -displayfd 5 -screen 0 "$BAC_ECRAN" -nolisten tcp -noreset \
        5>"$j/affichage" >"$j/xvfb" 2>&1 </dev/null &
    attendre test -s "$j/affichage" || { cat "$j/xvfb" >&2; erreur "Xvfb n'a pas démarré"; }
    export DISPLAY=:99

    # Bus privé. Seul le service d'accessibilité y démarre à la demande : ni portail, ni trousseau.
    mkdir "$j/dbus"
    local s=/usr/share/dbus-1/services/org.a11y.Bus.service
    [ ! -e "$s" ] || ln -s "$s" "$j/dbus/"
    cat >"$j/bus.conf" <<X
<busconfig>
  <type>session</type>
  <listen>unix:path=$XDG_RUNTIME_DIR/bus</listen>
  <auth>EXTERNAL</auth>
  <servicedir>$j/dbus</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
X
    export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
    dbus-daemon --config-file="$j/bus.conf" --nofork --nopidfile >"$j/bus" 2>&1 </dev/null &
    attendre dbus-send --session --print-reply --dest=org.freedesktop.DBus / \
        org.freedesktop.DBus.GetId || { cat "$j/bus" >&2; erreur "D-Bus n'a pas démarré"; }

    if [ -n "$BAC_TROUSSEAU" ]; then
        gnome-keyring-daemon --foreground --unlock --components=secrets >"$j/trousseau" 2>&1 <<<"bac" &
        attendre dbus-send --session --print-reply --dest=org.freedesktop.secrets \
            /org/freedesktop/secrets/collection/login org.freedesktop.DBus.Properties.Get \
            string:org.freedesktop.Secret.Collection string:Locked ||
            { cat "$j/trousseau" >&2; erreur "gnome-keyring n'a pas démarré"; }
    fi

    # Sans --son, un client PulseAudio ne doit pas lancer de serveur de lui-même.
    echo "autospawn = no" >"$j/pulse.conf"
    export PULSE_CLIENTCONFIG=$j/pulse.conf
    if [ -n "$BAC_SON" ]; then
        # Les modules dépliés ne sont pas à leur place habituelle.
        local m modules=()
        for m in "$BAC_OUTILS"/racine/usr/lib/pulse-*/modules; do
            [ ! -d "$m" ] || modules=(LD_LIBRARY_PATH="$m")
        done
        env "${modules[@]}" pulseaudio -n --daemonize=no --exit-idle-time=-1 --use-pid-file=no \
            -L module-native-protocol-unix \
            -L "module-null-sink sink_name=bac rate=48000 channels=2" >"$j/son" 2>&1 </dev/null &
        attendre pactl set-default-source bac.monitor ||
            { cat "$j/son" >&2; erreur "PulseAudio n'a pas démarré"; }
    fi

    env -u BAC_TROUSSEAU -u BAC_SON -u BAC_MODELES -u BAC_OUTILS -u BAC_PERSONNEL -u BAC_DEPART \
        -u BAC_SCRIPT -u BAC_UID -u BAC_GID -u BAC_ECRAN BAC=1 "${vars[@]}" "$@" || code=$?
    exit "$code"
}

case ${1-} in
    __montages) shift; [ $$ = 1 ] || erreur "étape interne"; montages "$@" ;;
    __services) shift; [ $$ = 1 ] || erreur "étape interne"; services "$@"; exit ;;
esac

# --- 1. Dehors : contrôle des options, puis création du bac ----------------------------------------
visible() { # refuse ce qui ouvrirait l'écran, le son, Windows ou des données personnelles
    local c base maison
    maison=$(realpath -- "$HOME")
    c=$(realpath -e -- "$1" 2>/dev/null) || erreur "chemin introuvable : $1"
    base=${c%/}
    case $maison/ in "$base"/*) erreur "refusé, contient le dossier personnel : $c" ;; esac
    case ${c,,}/ in
        /mnt/ | /mnt/?/ | /mnt/wsl/* | /mnt/wslg/* | /run/* | /proc/* | /tmp/ | /tmp/.x11-unix/* | /init/)
            erreur "refusé : $c" ;;
        /mnt/?/users/*/dev/?* | /mnt/?/users/*/appdata/local/temp/?*) ;;
        /mnt/?/users/*) erreur "refusé, données personnelles : $c" ;;
    esac
    # Dossiers cachés : clés, jetons et réglages. Seuls ceux de la compilation sont permis.
    case $c/ in
        "$maison"/.cargo/* | "$maison"/.rustup/* | "$maison"/.cache/*) ;;
        "$maison"/.*) erreur "refusé, dossier caché du dossier personnel : $c" ;;
    esac
    printf '%s\n' "$c"
}

dossier_modeles() { # le dossier de Sooavoice sous Windows, et lui seul, échappe à la règle ci-dessus
    local c
    c=$(realpath -e -- "$1" 2>/dev/null) || erreur "dossier des modèles introuvable : $1"
    [ -d "$c" ] || erreur "BAC_MODELES n'est pas un dossier : $c"
    case ${c,,} in
        /mnt/?/users/*/*/appdata/local/sooavoice/models) ;;
        /mnt/?/users/*/appdata/local/sooavoice/models) printf '%s\n' "$c"; return ;;
    esac
    visible "$c"
}

lire=() ecrire=() vars=() trousseau='' son='' outils=${BAC_OUTILS-$HOME/sooavoice-outils}
while [ $# -gt 0 ]; do
    case $1 in
        --trousseau) trousseau=1 ;;
        --son) son=1 ;;
        --sans-outils) outils='' ;;
        --lire | --ecrire)
            [ $# -ge 2 ] || erreur "$1 attend un chemin"
            c=$(visible "$2")
            if [ "$1" = --lire ]; then
                lire+=("$c")
            else
                case $c in /mnt/*) erreur "--ecrire est refusé sous /mnt : $c" ;; esac
                ecrire+=("$c")
            fi
            shift ;;
        --env)
            [ $# -ge 2 ] || erreur "--env attend NOM=VALEUR"
            case $2 in
                DISPLAY=* | WAYLAND_DISPLAY=* | PULSE_*=* | DBUS_*=* | XDG_*=* | HOME=* | WSL*=*)
                    erreur "--env ${2%%=*} est refusé : le bac fixe cette variable" ;;
                [A-Za-z_]*=*) vars+=("$2") ;;
                *) erreur "--env attend NOM=VALEUR" ;;
            esac
            shift ;;
        --) shift; break ;;
        -*) erreur "option inconnue : $1" ;;
        *) break ;;
    esac
    shift
done
[ $# -gt 0 ] || erreur "aucune commande (voir l'en-tête du script)"
[ "$(id -u)" != 0 ] || erreur "à lancer sans sudo"
[ -z "$outils" ] || [ -d "$outils/racine/usr" ] || erreur "outils absents : $outils (ou --sans-outils)"

script=$(realpath "$0")
depot=$(realpath "$(dirname "$script")/../..")
case $depot in /mnt/*) lire=("$depot" "${lire[@]}") ;; *) ecrire=("$depot" "${ecrire[@]}") ;; esac
for c in "$HOME"/.cargo/{bin,registry,git} "$HOME/.rustup" ${outils:+"$outils"}; do
    [ ! -d "$c" ] || lire+=("$(realpath "$c")")
done

modeles=${BAC_MODELES-}
if [ -z "$modeles" ]; then
    for c in /mnt/c/Users/*/AppData/Local/Sooavoice/models; do
        [ ! -d "$c" ] || { modeles=$c; break; }
    done
fi
[ -z "$modeles" ] || modeles=$(dossier_modeles "$modeles")
[ -n "$modeles" ] || echo "bac.sh : aucun modèle trouvé, BAC_MODELES peut en donner le dossier" >&2

case $HOME in /home/*) personnel=/home ;; *) personnel=$HOME ;; esac
maison=$personnel/bac

env -i --default-signal=INT,QUIT \
    PATH="$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
    LANG=C.UTF-8 TERM="${TERM:-dumb}" USER="$(id -un)" LOGNAME="$(id -un)" SHELL=/bin/bash \
    HOME="$maison" XDG_CONFIG_HOME="$maison/.config" XDG_DATA_HOME="$maison/.local/share" \
    XDG_STATE_HOME="$maison/.local/state" XDG_CACHE_HOME="$maison/.cache" XDG_RUNTIME_DIR=/run/bac \
    XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1 \
    CARGO_HOME="$HOME/.cargo" RUSTUP_HOME="$HOME/.rustup" CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0 \
    ${outils:+LIBCLANG_PATH="$outils/racine/usr/lib/llvm-18/lib"} \
    BAC_MODELES="$modeles" BAC_OUTILS="$outils" BAC_ECRAN="${BAC_ECRAN:-1280x800x24}" \
    BAC_TROUSSEAU="$trousseau" BAC_SON="$son" BAC_PERSONNEL="$personnel" BAC_DEPART="$PWD" \
    BAC_SCRIPT="$script" BAC_UID="$(id -u)" BAC_GID="$(id -g)" \
    setpriv --pdeathsig KILL unshare --map-root-user --mount --net --ipc --pid --fork --kill-child --mount-proc \
    "$BASH" "$script" __montages "${#lire[@]}" "${lire[@]}" "${#ecrire[@]}" "${ecrire[@]}" \
    "${#vars[@]}" "${vars[@]}" "$@" <&0 &
bac=$!
# unshare ignore SIGTERM : l'arrêter de force emporte tout le bac. De même si ce script est tué.
trap 'kill -KILL $bac 2>/dev/null; exit 143' TERM HUP
trap 'kill -KILL $bac 2>/dev/null; exit 130' INT
code=0
wait "$bac" || code=$?
exit "$code"
