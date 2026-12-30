#!/bin/bash
# Assemble les paquets Linux à partir du programme compilé, puis les contrôle. Appelé par
# dans-le-conteneur.sh ; n'a besoin d'aucun droit d'administration.
#   scripts/linux/paquets.sh COMPILÉ CACHE TRAVAIL SORTIE
#     COMPILÉ   dossier qui contient sooavoice, libsherpa-onnx-c-api.so et libonnxruntime.so
#     CACHE     archives de telecharger.sh
#     TRAVAIL   dossier de travail, refait à chaque fois
#     SORTIE    reçoit Sooavoice-<version>-linux-x86_64.deb et .tar.gz (noms attendus par
#               src/maj/publication.rs) et leurs .sha256
set -euo pipefail
[ $# = 4 ] || { sed -n '2,10p' "$0"; exit 2; }
ici=$(dirname "$(realpath "$0")") depot=$(realpath "$(dirname "$0")/../..")
compile=$1 cache=$2 travail=$3 sortie=$4
version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$depot/Cargo.toml")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-z0-9.]+)?$ ]] || { echo "version illisible : $version" >&2; exit 1; }
nom=Sooavoice-$version-linux-x86_64
umask 022
rm -rf "$travail"; mkdir -p "$travail" "$sortie"

# --- Dossier du programme, le même dans les deux paquets -------------------------------------------
P=$travail/programme
mkdir -p "$P/licences"
install -m 755 "$compile/sooavoice" "$P/"
install -m 644 "$compile"/lib{sherpa-onnx-c-api,onnxruntime}.so "$P/"
bash "$ici/paquet-llama.sh" "$P" "$cache"

install -m 644 "$depot/LICENSE.md" "$P/"
install -m 644 "$depot/docs/LINUX.md" "$P/LISEZMOI.md"
install -m 644 "$depot/docs/WAYLAND.md" "$P/"
L=$P/licences
install -m 644 "$ici"/licences/*.txt "$depot/installer/LICENCES-TIERS.txt" "$L/"
install -m 644 "$cache"/onnxruntime-*-ThirdPartyNotices.txt "$L/onnxruntime-ThirdPartyNotices.txt"
install -m 644 "$depot/res/dictionnaire/LICENCE-MPL-2.0.txt" "$L/MPL-2.0.txt"
install -m 644 "$depot/res/dictionnaire/README_dict_fr.txt" "$L/dictionnaire-francais.txt"
install -m 644 "$depot/assets/fonts/LICENSE-Inter.txt" "$L/police-Inter.txt"
install -m 644 "$depot/assets/fonts/LICENSE-JetBrainsMono.txt" "$L/police-JetBrainsMono.txt"
python3 -I "$ici/licences-rust.py" "$depot" "$L/code-compile.txt"
install -m 644 "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$L/rust.html"

# --- Icônes et lanceur -----------------------------------------------------------------------------
python3 -I "$ici/icones.py" "$depot/res/sooavoice.ico" "$travail/icones"

# --- .tar.gz : installation dans le dossier personnel ----------------------------------------------
T=$travail/tar/$nom
mkdir -p "$T"
cp -al "$P" "$T/programme"
cp -r "$travail/icones" "$T/"
install -m 755 "$ici/paquet/installer.sh" "$ici/paquet/desinstaller.sh" "$T/"
install -m 644 "$ici/paquet/sooavoice.desktop" "$ici/paquet/LISEZMOI.txt" "$T/"
printf '%s\n' "$version" >"$T/programme/VERSION"
export SOURCE_DATE_EPOCH; SOURCE_DATE_EPOCH=$(stat -c %Y "$depot/Cargo.toml")
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" -C "$travail/tar" -c "$nom" |
    gzip -9n >"$sortie/$nom.tar.gz"

# --- .deb : /opt/sooavoice -------------------------------------------------------------------------
D=$travail/deb
mkdir -p "$D/DEBIAN" "$D/opt" "$D/usr/bin" "$D/usr/share/applications" "$D/usr/share/doc/sooavoice"
cp -al "$P" "$D/opt/sooavoice"
ln -s /opt/sooavoice/sooavoice "$D/usr/bin/sooavoice"
sed 's|@PROGRAMME@|/opt/sooavoice/sooavoice|' "$ici/paquet/sooavoice.desktop" >"$D/usr/share/applications/sooavoice.desktop"
for f in "$travail"/icones/*.png; do
    t=$(basename "$f" .png); install -Dm 644 "$f" "$D/usr/share/icons/hicolor/${t}x$t/apps/sooavoice.png"
done
{ cat "$depot/LICENSE.md"; printf '\n---\n\nLicences des composants livrés : /opt/sooavoice/licences\n'; } >"$D/usr/share/doc/sooavoice/copyright"
sed -e "s/@VERSION@/${version/-/\~}/" -e "s/@TAILLE@/$(du -sk --exclude=DEBIAN "$D" | cut -f1)/" "$ici/paquet/control" >"$D/DEBIAN/control"
install -m 755 "$ici/paquet/preinst" "$ici/paquet/prerm" "$D/DEBIAN/"
(cd "$D" && find opt usr -type f -print0 | sort -z | xargs -0 md5sum) >"$D/DEBIAN/md5sums"
chmod -R u=rwX,go=rX "$D"
dpkg-deb --root-owner-group -Zxz -b "$D" "$sortie/$nom.deb" >/dev/null

(cd "$sortie" && for f in "$nom".deb "$nom".tar.gz; do sha256sum "$f" >"$f.sha256"; done; ls -l "$nom"*; cat "$nom"*.sha256)
bash "$ici/verifier-paquets.sh" "$sortie/$nom.deb" "$sortie/$nom.tar.gz"
