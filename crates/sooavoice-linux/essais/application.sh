#!/bin/bash
# Essais de saisie de l'application sur de vraies fenêtres GTK (src/win/linux/essais.rs), et ses refus sans X11
# ou sans logind. Seulement dans le bac :
#   scripts/linux/bac.sh --lire DOSSIER/target --env LD_LIBRARY_PATH=… -- \
#       crates/sooavoice-linux/essais/application.sh CHEMIN/DU/PROGRAMME/D/ESSAI [filtre]
set -eu
[ "${BAC:-}" = 1 ] || { echo "application.sh : à lancer par scripts/linux/bac.sh" >&2; exit 2; }
ici=$(dirname "$(realpath "$0")")
essai=$(realpath "$1")
export NO_AT_BRIDGE=0 GTK_THEME=Adwaita SOOAVOICE_ESSAIS=$ici
openbox >"$XDG_RUNTIME_DIR/openbox" 2>&1 &
for _ in $(seq 100); do xprop -root _NET_SUPPORTING_WM_CHECK | grep -q '#' && break; sleep 0.05; done
setxkbmap fr
r=0
un() { "$essai" --include-ignored --test-threads=1 --nocapture "$@" || r=1; }
M=win::inject::essais
if [ $# -lt 2 ]; then
    echo "== Wayland"; WAYLAND_DISPLAY=wayland-0 RAISON="session Wayland" un --exact $M::sans_x11
    echo "== sans écran"; DISPLAY='' RAISON="DISPLAY absent" un --exact $M::sans_x11
    echo "== sans logind"; un --exact $M::sans_logind
fi
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/faux-systeme
dbus-daemon --session --nofork --nopidfile --address="$DBUS_SYSTEM_BUS_ADDRESS" &
for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/faux-systeme" ] && break; sleep 0.05; done
echo "== bureau X11"; un "${2:-$M}" --skip sans_x11 --skip sans_logind
exit $r
