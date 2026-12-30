#!/bin/bash
# Installe vraiment le paquet .deb, avec ses dépendances, dans un conteneur jetable, puis lance le programme
# comme un utilisateur ordinaire : bibliothèques, llama-server, démarrage sur un écran virtuel, arrêt,
# suppression pendant qu'il tourne. Puis, si le .tar.gz est à côté : refus sans rien écrire quand des
# bibliothèques manquent, installation après la commande que le script conseille, désinstallation.
# Le conteneur n'a ni carte graphique, ni pilote Vulkan, ni son.
#   scripts/linux/essai-installation.sh PAQUET.deb IMAGE       IMAGE : ubuntu:22.04, ubuntu:24.04, debian:12
# Variables : MODELES (dossier des modèles, monté en lecture seule) et VOIX (un .wav) ajoutent une vraie
# transcription. DISQUE : place libre à laisser, en Mo (par défaut 12288).
# Demande Docker ; le conteneur est supprimé à la fin, l'image reste.
set -uo pipefail

if [ "${1-}" != __dedans ]; then
    [ $# = 2 ] || { sed -n '2,12p' "$0"; exit 2; }
    deb=$(realpath -e "$1") || exit 2
    DISQUE=${DISQUE:-12288}
    libre() { df --output=avail -BM / | tail -1 | tr -dc 0-9; }
    [ "$(libre)" -ge $((DISQUE + 1500)) ] || { echo "disque : $(libre) Mo libres, il en faut $((DISQUE + 1500))" >&2; exit 75; }
    options=(--mount "type=bind,src=$(dirname "$deb"),dst=/paquet,readonly" --mount "type=bind,src=$(realpath "$0"),dst=/essai.sh,readonly")
    [ -z "${MODELES-}" ] || options+=(--mount "type=bind,src=$(realpath -e "$MODELES"),dst=/modeles,readonly")
    [ -z "${VOIX-}" ] || options+=(--mount "type=bind,src=$(realpath -e "$VOIX"),dst=/voix.wav,readonly")
    nom=sooavoice-essai-$$
    (while sleep 3; do [ "$(libre)" -ge "$DISQUE" ] || { echo "ARRÊT : moins de $DISQUE Mo libres" >&2; docker kill "$nom"; exit; }; done) &
    garde=$!
    trap 'kill $garde 2>/dev/null; docker rm -f "$nom" >/dev/null 2>&1' EXIT
    # SYS_PTRACE : comme sur un vrai système, où l'administrateur voit quel programme est lancé par les autres
    # comptes ; le script de suppression du paquet s'en sert.
    docker run --init --name "$nom" --cap-add SYS_PTRACE --cpus 8 "${options[@]}" "$2" bash /essai.sh __dedans "/paquet/$(basename "$deb")"
    code=$?
    echo "Place prise par l'essai : $(docker ps -as --filter "name=^$nom\$" --format '{{.Size}}')"
    exit $code
fi

# --- Dans le conteneur, administrateur -------------------------------------------------------------
deb=$2 echecs=0
export DEBIAN_FRONTEND=noninteractive
verifier() { # verifier NOM VOULU OBTENU
    if [ "$2" = "$3" ]; then echo "RÉUSSI  $1"; else
        echecs=$((echecs + 1)); echo "ÉCHOUÉ  $1"; printf '    voulu  : %s\n    obtenu : %s\n' "$2" "$3"; fi
}
attendre() { # attendre SECONDES commande
    local fin=$((SECONDS + $1)); shift
    until "$@" >/dev/null 2>&1; do [ $SECONDS -lt $fin ] || return 1; sleep 0.3; done
}
# Comme l'utilisateur « essai », sans rien de l'environnement de l'administrateur.
lui() { runuser -u essai -- env -i HOME=/home/essai USER=essai PATH=/usr/bin:/bin LANG=C.UTF-8 XDG_RUNTIME_DIR=/run/essai \
    DISPLAY=:99 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/essai/bus XDG_SESSION_TYPE=x11 "$@"; }
. /etc/os-release; echo "== $PRETTY_NAME"

apt-get update -q >/tmp/apt.txt 2>&1 || { cat /tmp/apt.txt; exit 1; }
apt-get install -y --no-install-recommends "$deb" >/tmp/apt.txt 2>&1; verifier "apt install : code" 0 $?
grep -E '^E:|dépend|unmet' /tmp/apt.txt
verifier "paquet configuré" "install ok installed" "$(dpkg-query -W -f '${Status}' sooavoice)"
verifier "dépendances satisfaites" "" "$(apt-get check 2>&1 | grep '^E:')"
useradd -m essai; install -d -o essai -g essai -m 700 /run/essai

verifier "commande dans le PATH" "sooavoice $(dpkg-query -W -f '${Version}' sooavoice)" "$(lui sooavoice --version 2>&1)"
verifier "bibliothèques trouvées" "" "$(find /opt/sooavoice -type f \( -name '*.so*' -o -name sooavoice -o -name llama-server \) -exec ldd {} \; 2>&1 | grep 'not found')"
for v in cpu vulkan; do
    lui /opt/sooavoice/llama/$v/llama-server --version >/tmp/llama 2>&1; verifier "llama/$v : llama-server répond" 0 $?
done
lui sooavoice devices >/tmp/cartes 2>&1; verifier "sans carte Vulkan : « devices » répond" 0 $?; sed 's/^/    /' /tmp/cartes
if [ -d /modeles ]; then
    lui mkdir -p /home/essai/.local/share/Sooavoice; ln -s /modeles /home/essai/.local/share/Sooavoice/models
fi
if [ -d /modeles ] && [ -f /voix.wav ]; then
    lui sooavoice transcribe /voix.wav --model /modeles/ggml-small-q5_1.bin --cpu >/tmp/texte 2>&1
    verifier "transcription réelle" "oui" "$(grep -q 'réserver une table pour ce soir' /tmp/texte && echo oui || tail -5 /tmp/texte)"
fi

# Écran virtuel et outils de l'essai, installés après : ils ne cachent donc aucune dépendance oubliée.
apt-get install -y --no-install-recommends xvfb xdotool x11-utils dbus procps desktop-file-utils >/tmp/apt.txt 2>&1 || { tail /tmp/apt.txt; exit 1; }
verifier "lanceur valide" "" "$(desktop-file-validate /usr/share/applications/sooavoice.desktop 2>&1)"
Xvfb :99 -screen 0 1400x900x24 >/tmp/xvfb 2>&1 &
lui dbus-daemon --session --nofork --nopidfile --address=unix:path=/run/essai/bus >/tmp/bus 2>&1 &
attendre 10 test -S /run/essai/bus; attendre 10 lui xdotool getdisplaygeometry
journal() { cat /home/essai/.local/share/Sooavoice/logs/*.log* 2>/dev/null; }
prets() { journal | grep -c 'prêt (écoute'; }
pret() { [ "$(prets)" -gt "$1" ]; }
# Un nom à la fois : le pgrep de Debian 12 ne trouve rien avec un motif de plus de 15 caractères.
ouverts() { local n; for n in sooavoice WebKit llama-server; do pgrep -u essai -a "$n"; done; }
ferme() { [ -z "$(ouverts)" ]; }

lui sooavoice >/tmp/appli 2>&1 & p=$!
attendre 90 pret 0; verifier "application prête" 0 $?
attendre 30 lui xdotool search --onlyvisible --name '^Sooavoice$'; verifier "grande fenêtre ouverte" 0 $?
attendre 20 pgrep -u essai WebKitWebProces; verifier "page affichée par WebKitGTK" 0 $?
sleep 3; verifier "toujours ouverte" oui "$(kill -0 $p && echo oui)"
verifier "classe de la fenêtre annoncée par le lanceur" "$(sed -n 's/^StartupWMClass=//p' /usr/share/applications/sooavoice.desktop)" \
    "$(lui xprop -id "$(lui xdotool search --onlyvisible --name '^Sooavoice$' | head -1)" WM_CLASS | sed 's/.*, "\(.*\)"$/\1/')"
lui sooavoice quitter >/dev/null; verifier "quitter : code" 0 $?
wait $p; verifier "quitter : code de l'application" 0 $?
attendre 10 ferme; verifier "quitter : aucun processus restant" "" "$(ouverts)"

n=$(prets); lui sooavoice >>/tmp/appli 2>&1 & p=$!
attendre 90 pret "$n"; verifier "seconde ouverture" 0 $?
verifier "témoin : l'application ouverte est bien vue" oui "$([ "$(ouverts | wc -l)" -ge 3 ] && echo oui)"
apt-get install -y --reinstall "$deb" >/tmp/apt.txt 2>&1; verifier "réinstallation pendant qu'elle tourne : code" 0 $?
verifier "réinstallation : l'application n'est pas arrêtée" oui "$(kill -0 $p && [ -n "$(ouverts)" ] && echo oui)"
avant=$(cd /home/essai && find .config .local -type f | sort)
verifier "des données à garder" oui "$([ -n "$avant" ] && echo oui)"
apt-get purge -y sooavoice >/tmp/apt.txt 2>&1; verifier "suppression pendant qu'elle tourne : code" 0 $?
attendre 5 ferme; verifier "suppression : application arrêtée" "" "$(ouverts)"
verifier "suppression : plus rien du paquet" "" "$(ls -d /opt/sooavoice /usr/bin/sooavoice /usr/share/applications/sooavoice.desktop /usr/share/doc/sooavoice 2>/dev/null; find /usr/share/icons -name 'sooavoice*')"
verifier "suppression : données de l'utilisateur gardées" "$avant" "$(cd /home/essai && find .config .local -type f | sort)"
archive=${deb%.deb}.tar.gz
if [ -f "$archive" ]; then
    apt-get autoremove -y --purge >/tmp/apt.txt 2>&1
    lui mkdir /home/essai/archive; lui tar xzf "$archive" -C /home/essai/archive
    installer=$(echo /home/essai/archive/*/installer.sh)
    avant=$(cd /home/essai && find . -not -path './archive*' | sort)
    lui bash "$installer" >/tmp/refus 2>&1; verifier "archive, bibliothèques absentes : refus" 1 $?
    verifier "archive, bibliothèques absentes : rien d'écrit" "$avant" "$(cd /home/essai && find . -not -path './archive*' | sort)"
    case $VERSION_ID in 22.04 | 12) ligne=2 ;; *) ligne=1 ;; esac
    conseil=$(sed -n 's/^  sudo apt install //p' /tmp/refus | sed -n "${ligne}p"); echo "    conseil : apt install $conseil"
    # shellcheck disable=SC2086
    apt-get install -y --no-install-recommends $conseil >/tmp/apt.txt 2>&1; verifier "archive : bibliothèques conseillées installées" 0 $?
    lui bash "$installer" >/tmp/pose 2>&1; verifier "archive : installation" 0 $?; sed 's/^/    /' /tmp/pose
    n=$(prets); lui /home/essai/.local/bin/sooavoice >>/tmp/appli 2>&1 & p=$!
    attendre 90 pret "$n"; verifier "archive : application prête" 0 $?
    lui bash /home/essai/.local/opt/sooavoice/desinstaller.sh >/tmp/retrait 2>&1; verifier "archive : désinstallation pendant qu'elle tourne" 0 $?
    sed 's/^/    /' /tmp/retrait
    attendre 5 ferme; verifier "archive : application arrêtée" "" "$(ouverts)"
    verifier "archive : fichiers comme avant l'installation" "$(grep -E '\.(toml|jsonl|txt)$' <<<"$avant")" \
        "$(cd /home/essai && find . -not -path './archive*' | sort | grep -E '\.(toml|jsonl|txt)$')"
    verifier "archive : plus rien du programme" "" "$(cd /home/essai && find . -name 'sooavoice*' -not -path './archive*' -not -path '*/logs/*')"
fi
verifier "journal sans panique" "" "$(journal | grep -i panic)"
[ $echecs = 0 ] || { echo "--- journal"; journal | tail -40; tail -20 /tmp/appli; }
echo "$echecs échec(s) sur $PRETTY_NAME"
[ $echecs = 0 ]
