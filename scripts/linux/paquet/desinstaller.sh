#!/bin/bash
# Retire Sooavoice installé par installer.sh. Réglages, historique, réunions et modèles restent.
set -euo pipefail
dossier=$HOME/.local/opt/sooavoice
donnees=${XDG_DATA_HOME:-$HOME/.local/share} reglages=${XDG_CONFIG_HOME:-$HOME/.config}
[ "$(id -u)" != 0 ] || { echo "À lancer sans sudo." >&2; exit 1; }
[ -d "$dossier" ] || { echo "Sooavoice n'est pas installé dans $dossier" >&2; exit 1; }

if "$dossier/sooavoice" quitter >/dev/null 2>&1; then
    echo "Arrêt de Sooavoice…"
    for _ in $(seq 40); do "$dossier/sooavoice" quitter >/dev/null 2>&1 || break; sleep 1; done
fi

# Seulement ce qui désigne cette installation : une autre (.deb) peut exister.
a_nous() { [ -f "$1" ] && grep -q '^Exec=.*/\.local/opt/sooavoice/sooavoice' "$1"; }
[ "$(readlink "$HOME/.local/bin/sooavoice" 2>/dev/null)" != "$dossier/sooavoice" ] || rm "$HOME/.local/bin/sooavoice"
for f in "$donnees/applications/sooavoice.desktop" "$reglages/autostart/sooavoice.desktop"; do
    if a_nous "$f"; then rm "$f"; fi
done
rm -f "$donnees"/icons/hicolor/*/apps/sooavoice.png
update-desktop-database "$donnees/applications" >/dev/null 2>&1 || true
rm -rf "$dossier"

echo "Sooavoice est retiré. Restent, à supprimer vous-même si vous n'en voulez plus :"
# Sans réglage du bureau, xdg-user-dir répond par le dossier personnel lui-même ; l'application prend alors ~/Documents.
documents=$(xdg-user-dir DOCUMENTS 2>/dev/null) || documents=
[ -n "$documents" ] && [ "${documents%/}" != "${HOME%/}" ] || documents=$HOME/Documents
for d in "$reglages/Sooavoice" "$donnees/Sooavoice" "$documents/Sooavoice"; do
    [ ! -d "$d" ] || echo "  $(du -sh "$d" 2>/dev/null | cut -f1)  $d"
done
