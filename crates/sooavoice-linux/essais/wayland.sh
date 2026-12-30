#!/bin/bash
# Essais Wayland de sooavoice-linux : un vrai bureau sans écran, de vraies fenêtres GTK et un faux portail.
# Seulement dans le bac :
#   cargo build -p sooavoice-linux --features application --example banc_wayland
#   scripts/linux/bac.sh crates/sooavoice-linux/essais/wayland.sh mutter|kwin|sway COMMANDE [arguments…]
# Avec le programme d'essai de l'application (application.sh), un essai par lancement :
#   … wayland.sh mutter PROGRAMME --include-ignored --nocapture --exact win::inject::essais::wayland::dictee_sous_wayland
#   … wayland.sh kwin   PROGRAMME --include-ignored --nocapture --exact win::inject::essais::wayland::sans_portail
# mutter, kwin_wayland, sway et Xwayland viennent de BAC_OUTILS : outils-wayland.sh prépare ce dossier.
set -eu
[ "${BAC:-}" = 1 ] || { echo "wayland.sh : à lancer par scripts/linux/bac.sh" >&2; exit 2; }
SOOAVOICE_ESSAIS=$(dirname "$(realpath "$0")")
bureau=$1; shift
export BUREAU=$bureau SOOAVOICE_ESSAIS GSETTINGS_BACKEND=memory GTK_THEME=Adwaita NO_AT_BRIDGE=1 XDG_SESSION_TYPE=wayland
d=$XDG_RUNTIME_DIR; j=$d/bureau
unset DISPLAY
# Le Xwayland sans carte graphique s'arrête avec son accélération.
mkdir "$d/bin"; printf '#!/bin/sh\nexec /usr/bin/Xwayland -shm "$@"\n' >"$d/bin/Xwayland"; chmod +x "$d/bin/Xwayland"
export XKB_DEFAULT_LAYOUT=fr
case $bureau in
mutter)
    # Sans GNOME Shell, Mutter prend toujours « us » : ce nom désigne ici le clavier français.
    mkdir -p "$XDG_CONFIG_HOME/xkb/symbols"
    printf 'default xkb_symbols "basic" { include "fr(basic)" };\n' >"$XDG_CONFIG_HOME/xkb/symbols/us"
    DISPLAY=:99 mutter --headless --wayland --virtual-monitor 1280x800 --wayland-display wayland-e >"$j" 2>&1 & ;;
kwin)
    mkdir -p "$XDG_CONFIG_HOME"; printf '[Layout]\nLayoutList=fr\nUse=true\n' >"$XDG_CONFIG_HOME/kxkbrc"
    PATH=$d/bin:$PATH kwin_wayland --virtual --width 1280 --height 800 --xwayland --socket wayland-e \
        --no-lockscreen --no-global-shortcuts >"$j" 2>&1 & ;;
sway)
    printf 'xwayland force\ninput * xkb_layout fr\n' >"$d/sway"
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman sway -c "$d/sway" >"$j" 2>&1 & ;;
*) echo "bureau inconnu : $bureau" >&2; exit 2 ;;
esac
for _ in $(seq 200); do
    w=$(cd "$d"; ls -d wayland-? 2>/dev/null | head -1); x=$(cd /tmp/.X11-unix; ls | grep -v '^X99$' | head -1 || true)
    [ -n "$w" ] && [ -n "$x" ] && break; sleep 0.05
done
[ -n "$w" ] && [ -n "$x" ] || { cat "$j" >&2; echo "$bureau n'a pas démarré" >&2; exit 1; }
sleep 1
export WAYLAND_DISPLAY=$w DISPLAY=:${x#X}
a=$(ls -d "$d"/.mutter-Xwaylandauth.* 2>/dev/null | head -1 || true); [ -z "$a" ] || export XAUTHORITY=$a
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$d/faux-systeme
dbus-daemon --session --nofork --nopidfile --address="$DBUS_SYSTEM_BUS_ADDRESS" &
for _ in $(seq 100); do [ -S "$d/faux-systeme" ] && break; sleep 0.05; done
echo "$bureau : $WAYLAND_DISPLAY, $DISPLAY"
r=0; "$@" || r=$?
[ $r = 0 ] || { echo "== journal de $bureau"; tail -20 "$j"; }
exit $r
