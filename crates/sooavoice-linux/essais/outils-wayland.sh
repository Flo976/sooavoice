#!/bin/bash
# Déplie dans DOSSIER ce que demandent les essais Wayland (wayland.sh, application-wayland.sh), sans rien
# installer et sans sudo : Mutter, KWin, Sway, Xwayland, foot, wl-clipboard et leurs dépendances absentes du
# système. À lancer hors du bac, avec le réseau :
#   crates/sooavoice-linux/essais/outils-wayland.sh DOSSIER [OUTILS]
#   BAC_OUTILS=DOSSIER scripts/linux/bac.sh crates/sooavoice-linux/essais/wayland.sh …
# OUTILS : les outils déjà dépliés du bac, repris dans DOSSIER (~/sooavoice-outils). Environ 500 Mo.
set -euo pipefail
[ $# -ge 1 ] || { sed -n '2,8p' "$0"; exit 2; }
outils=${2:-$HOME/sooavoice-outils}
[ ! -e "$1" ] || { echo "$1 existe déjà" >&2; exit 2; }
mkdir -p "$1/deb"; d=$(realpath "$1")
[ ! -d "$outils/racine" ] || cp -a "$outils/racine" "$d/"
mkdir -p "$d/racine"
# Seulement ce qui manque au système, aux versions de ses propres dépôts, dont apt contrôle les signatures.
apt-get install --print-uris -qq -y --no-install-recommends mutter kwin-wayland sway xwayland foot wl-clipboard wmctrl |
    awk '{split($2, a, "_"); gsub(/%3a/, ":", a[2]); print a[1] "=" a[2]}' >"$d/liste"
(cd "$d/deb" && xargs apt-get download -qq <"$d/liste")
for f in "$d"/deb/*.deb; do dpkg-deb -x "$f" "$d/racine"; done
# Schémas du système et des paquets dans un seul dossier, sinon Mutter s'arrête (« Settings schema … »).
s=$d/racine/usr/share/glib-2.0/schemas; mkdir -p "$s"
cp -n /usr/share/glib-2.0/schemas/*.xml /usr/share/glib-2.0/schemas/*.override "$s/" 2>/dev/null || true
glib-compile-schemas "$s"
rm -rf "$d/deb" "$d/liste"
du -sh "$d"
