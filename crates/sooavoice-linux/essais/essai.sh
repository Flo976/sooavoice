#!/bin/bash
# Essais X11 de sooavoice-linux sur de vraies fenêtres GTK. Seulement dans le bac :
#   cargo build -p sooavoice-linux --features application --example banc
#   scripts/linux/bac.sh crates/sooavoice-linux/essais/essai.sh CHEMIN/DE/banc [partie…]
set -eu
[ "${BAC:-}" = 1 ] || { echo "essai.sh : à lancer par scripts/linux/bac.sh" >&2; exit 2; }
ici=$(dirname "$(realpath "$0")")
banc=$(realpath "$1"); shift
export NO_AT_BRIDGE=0 GTK_THEME=Adwaita SOOAVOICE_ESSAIS=$ici
openbox >"$XDG_RUNTIME_DIR/openbox" 2>&1 &
for _ in $(seq 100); do xprop -root _NET_SUPPORTING_WM_CHECK | grep -q '#' && break; sleep 0.05; done
setxkbmap fr
exec "$banc" "$@"
