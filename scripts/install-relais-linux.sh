#!/usr/bin/env bash
# Installe le relais Sooavoice sur une machine Linux atteinte par Synergy (portable « ubuntu-2823a28e »).
#
#   bash scripts/install-relais-linux.sh [--binaire CHEMIN] [--pc-fixe IP] [--ufw] [--sans-apt]
#
#   --binaire CHEMIN  binaire déjà compilé (sinon : compilé ici avec cargo, depuis ce dépôt)
#   --pc-fixe IP      adresse du PC fixe Windows (défaut 192.168.3.180), pour la règle ufw
#   --ufw             ajoute la règle ufw si ufw est actif (sinon elle est seulement affichée)
#   --sans-apt        n'installe aucun paquet
#
# Fait : paquets nécessaires (X11 : xdotool, xclip ; Wayland : wl-clipboard, xdg-desktop-portal-gnome ;
# libnotify-bin),
# binaire dans ~/.local/bin, service systemd --user démarré avec la session graphique.
# Ne fait PAS l'appairage : « sooavoice-relais appairer <CODE> » ensuite (code affiché par le PC fixe).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
binaire=""
pc_fixe="192.168.3.180"
do_ufw=0
apt=1
while [ $# -gt 0 ]; do
    case "$1" in
        --binaire) binaire="$2"; shift 2 ;;
        --pc-fixe) pc_fixe="$2"; shift 2 ;;
        --ufw) do_ufw=1; shift ;;
        --sans-apt) apt=0; shift ;;
        -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
        *) echo "Option inconnue : $1" >&2; exit 2 ;;
    esac
done

session="${XDG_SESSION_TYPE:-inconnue}"
echo "== Session graphique : $session (DISPLAY=${DISPLAY:-absent})"

# 1. Paquets
need=()
command -v notify-send >/dev/null || need+=(libnotify-bin)
if [ "$session" = "wayland" ] || [ -n "${WAYLAND_DISPLAY:-}" ]; then
    command -v wl-copy >/dev/null || need+=(wl-clipboard)
    [ -e /usr/libexec/xdg-desktop-portal-gnome ] || dpkg -s xdg-desktop-portal-gnome >/dev/null 2>&1 || need+=(xdg-desktop-portal-gnome)
    echo "   Wayland : frappe par le portail RemoteDesktop de GNOME. Au démarrage du service, GNOME"
    echo "   demande « Autoriser le contrôle à distance ? » : accepter (une seule fois)."
else
    command -v xdotool >/dev/null || need+=(xdotool)
    command -v xclip >/dev/null || need+=(xclip)
fi
if [ ${#need[@]} -gt 0 ]; then
    if [ $apt -eq 1 ]; then
        echo "== Installation : ${need[*]}"
        sudo apt-get install -y "${need[@]}"
    else
        echo "!! Paquets manquants (non installés, --sans-apt) : ${need[*]}"
    fi
else
    echo "== Paquets : déjà présents"
fi

# 2. Binaire
if [ -z "$binaire" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
    command -v cargo >/dev/null || { echo "cargo introuvable : passer --binaire CHEMIN" >&2; exit 1; }
    echo "== Compilation (cargo build --release -p sooavoice-relais)"
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/sooavoice-relais-target}"
    (cd "$repo" && cargo build --release -p sooavoice-relais)
    binaire="$CARGO_TARGET_DIR/release/sooavoice-relais"
fi
mkdir -p "$HOME/.local/bin"
systemctl --user stop sooavoice-relais.service 2>/dev/null || true
install -m 0755 "$binaire" "$HOME/.local/bin/sooavoice-relais"
echo "== Installé : $HOME/.local/bin/sooavoice-relais ($("$HOME/.local/bin/sooavoice-relais" --version))"

# 3. Service systemd --user, lié à la session graphique
unit_dir="$HOME/.config/systemd/user"
mkdir -p "$unit_dir"
cat > "$unit_dir/sooavoice-relais.service" <<UNIT
[Unit]
Description=Relais Sooavoice (tape le texte dicté sur le PC fixe via Synergy)
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=%h/.local/bin/sooavoice-relais servir
Restart=on-failure
RestartSec=3

[Install]
WantedBy=graphical-session.target
UNIT
# Environnement de la session courante (DISPLAY=:1 sur le portable, jamais supposé) ; GNOME le
# refait à chaque ouverture de session.
systemctl --user import-environment DISPLAY XAUTHORITY XDG_SESSION_TYPE WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS 2>/dev/null || true
systemctl --user daemon-reload
systemctl --user enable sooavoice-relais.service
systemctl --user restart sooavoice-relais.service
sleep 1
systemctl --user --no-pager --lines=8 status sooavoice-relais.service || true

# 4. Pare-feu
if command -v ufw >/dev/null && sudo -n true 2>/dev/null && sudo env LC_ALL=C ufw status 2>/dev/null | grep -q "Status: active"; then
    if [ $do_ufw -eq 1 ]; then
        sudo ufw allow from "$pc_fixe" to any port 47310 proto tcp
        sudo ufw allow from "$pc_fixe" to any port 47310 proto udp
    else
        echo "!! ufw est actif : autoriser le PC fixe (ou relancer avec --ufw) :"
        echo "   sudo ufw allow from $pc_fixe to any port 47310 proto tcp"
        echo "   sudo ufw allow from $pc_fixe to any port 47310 proto udp"
    fi
else
    echo "== Pare-feu : ufw inactif ou non vérifiable sans mot de passe. S'il est actif :"
    echo "   sudo ufw allow from $pc_fixe to any port 47310 proto tcp"
    echo "   sudo ufw allow from $pc_fixe to any port 47310 proto udp"
fi

cat <<FIN

== Étape suivante : appairage
   Sur le PC fixe : fenêtre de Sooavoice > Réglages > Réglages rares > « Associer… » > Copier.
   Ici, dans un terminal :  sooavoice-relais appairer XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX --ecran ubuntu-2823a28e
   Le PC fixe trouve le relais tout seul (bulle « Appairé : écran ubuntu-2823a28e … »).
   Vérifier : sooavoice-relais etat ; journal : journalctl --user -u sooavoice-relais -f
FIN
