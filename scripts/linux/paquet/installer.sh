#!/bin/bash
# Installe Sooavoice pour l'utilisateur en cours, sans droits d'administration :
#   programme   ~/.local/opt/sooavoice
#   commande    ~/.local/bin/sooavoice
#   menu        lanceur et icônes dans ~/.local/share (ou $XDG_DATA_HOME)
# Relancer ce script avec une version plus récente la met à jour. Réglages, historique, réunions et modèles
# ne sont pas touchés. Pour retirer Sooavoice : ~/.local/opt/sooavoice/desinstaller.sh
set -euo pipefail
ici=$(dirname "$(realpath "$0")")
dossier=$HOME/.local/opt/sooavoice
donnees=${XDG_DATA_HOME:-$HOME/.local/share}
arreter() { printf '%s\n' "$@" >&2; exit 1; }

[ "$(id -u)" != 0 ] || arreter "À lancer sans sudo : Sooavoice s'installe dans votre dossier personnel." \
    "Pour tous les comptes du PC, prenez le paquet .deb."
[ "$(uname -m)" = x86_64 ] || arreter "Ce paquet est fait pour les processeurs x86_64."
for i in avx2 fma f16c; do
    grep -qw "$i" /proc/cpuinfo || arreter "Ce processeur est trop ancien : il lui manque $i (présent depuis 2014 environ)."
done

# Bibliothèques du système : dites avant de rien changer.
manque=$(for f in "$ici"/programme/sooavoice "$ici"/programme/llama/*/llama-server "$ici"/programme/llama/vulkan/libggml-vulkan.so \
    "$ici"/programme/llama/cpu/libggml-cpu-x64.so; do ldd "$f" 2>&1 || true; done |
    grep -E 'not found' | sed 's/^[[:space:]]*//' | sort -u || true)
if [ -n "$manque" ]; then
    arreter "Il manque des bibliothèques à ce système :" "$manque" "" \
        "Ubuntu 24.04 et plus récents :" \
        "  sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0t64 libayatana-appindicator3-1 libvulkan1 libasound2t64 libgomp1 libssl3t64" \
        "Ubuntu 22.04, Debian 12 :" \
        "  sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 libvulkan1 libasound2 libgomp1 libssl3" \
        "« GLIBC » ou « GLIBCXX » dans la liste : ce Linux est plus ancien qu'Ubuntu 22.04, non pris en charge."
fi
PATH=$PATH:/usr/sbin:/sbin ldconfig -p 2>/dev/null | grep -q 'appindicator3\.so\.1' ||
    echo "Remarque : sans libayatana-appindicator3-1, Sooavoice n'a pas d'icône près de l'horloge."

if [ -x "$dossier/sooavoice" ]; then
    # « quitter » rend 0 si une application était ouverte ; elle enregistre d'abord une réunion en cours.
    if "$dossier/sooavoice" quitter >/dev/null 2>&1; then
        echo "Arrêt de la version en cours…"
        for _ in $(seq 40); do "$dossier/sooavoice" quitter >/dev/null 2>&1 || break; sleep 1; done
    fi
fi

# Copie à côté, puis échange : une installation coupée ne laisse pas un programme à moitié copié.
mkdir -p "$(dirname "$dossier")" "$HOME/.local/bin" "$donnees/applications"
rm -rf "$dossier.nouveau"
cp -a "$ici/programme" "$dossier.nouveau"
cp "$ici/desinstaller.sh" "$dossier.nouveau/"
rm -rf "$dossier.ancien"
[ ! -e "$dossier" ] || mv "$dossier" "$dossier.ancien"
mv "$dossier.nouveau" "$dossier"
rm -rf "$dossier.ancien"

# Remplacé : un lien cassé, ou le nôtre. Un lien vers un autre programme reste.
lien=$HOME/.local/bin/sooavoice
if [ -e "$lien" ] && [ "$(readlink "$lien" || true)" != "$dossier/sooavoice" ]; then
    echo "Remarque : ~/.local/bin/sooavoice existe déjà et n'est pas de Sooavoice ; il est laissé tel quel."
else
    ln -sfn "$dossier/sooavoice" "$lien"
fi

# Exec d'un lanceur : guillemets, avec les protections de la norme (comme src/win/linux/autostart.rs).
exec=$dossier/sooavoice
exec=${exec//\\/\\\\\\\\}; exec=${exec//\"/\\\\\"}; exec=${exec//\`/\\\\\`}; exec=${exec//\$/\\\\\$}; exec=${exec//%/%%}
while IFS= read -r l; do
    [ "$l" != "Exec=@PROGRAMME@" ] || l="Exec=\"$exec\""
    printf '%s\n' "$l"
done <"$ici/sooavoice.desktop" >"$donnees/applications/sooavoice.desktop"
for f in "$ici"/icones/*.png; do
    t=$(basename "$f" .png)
    install -Dm 644 "$f" "$donnees/icons/hicolor/${t}x$t/apps/sooavoice.png"
done
update-desktop-database "$donnees/applications" >/dev/null 2>&1 || true

echo "Sooavoice $(cat "$dossier/VERSION") est installé dans $dossier"
commande=sooavoice
case :$PATH: in *":$HOME/.local/bin:"*) ;; *) commande=$HOME/.local/bin/sooavoice ;; esac
echo "Télécharger les modèles : $commande modeles"
echo "Lancer : par le menu des applications, ou $commande"
