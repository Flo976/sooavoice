#!/bin/bash
# Fabrique Sooavoice.app et son .dmg à partir du programme compilé, sur un Mac. Ni compte Apple ni droit
# d'administration : la signature est locale (« ad hoc »), l'application n'est donc pas notariée.
#   cargo build --release --locked --no-default-features --features metal
#   scripts/mac/paquet.sh target/release SORTIE
# SORTIE reçoit Sooavoice-<version>-macos-arm64.dmg (nom attendu par src/maj/publication.rs) et son .sha256.
set -euo pipefail
[ $# = 2 ] || { sed -n '2,6p' "$0"; exit 2; }
ici=$(cd "$(dirname "$0")" && pwd) depot=$(cd "$(dirname "$0")/../.." && pwd)
compile=$1; mkdir -p "$2"; sortie=$(cd "$2" && pwd)
cache=$depot/target/archives-mac
version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$depot/Cargo.toml")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "version illisible : $version" >&2; exit 1; }
nom=Sooavoice-$version-macos-arm64
travail=$(mktemp -d); trap 'rm -rf "${travail:?}"' EXIT
umask 022

A=$travail/dmg/Sooavoice.app C=$travail/dmg/Sooavoice.app/Contents
mkdir -p "$C/MacOS" "$C/Frameworks" "$C/Resources/licences"
install -m 755 "$compile/sooavoice" "$C/MacOS/"
for f in libsherpa-onnx-c-api.dylib libonnxruntime.dylib; do cp -L "$compile/$f" "$C/Frameworks/"; chmod 755 "$C/Frameworks/$f"; done
bash "$ici/paquet-llama.sh" "$C/MacOS/llama" "$cache"
sed "s/@VERSION@/$version/" "$ici/Info.plist" >"$C/Info.plist"; plutil -lint "$C/Info.plist" >/dev/null
printf 'APPL????' >"$C/PkgInfo"
install -m 644 "$depot/res/sooavoice.icns" "$C/Resources/"

# Licences : hors de Contents/MacOS, où codesign n'admet que des programmes.
L=$C/Resources/licences
bash "$ici/telecharger.sh" "$cache/onnxruntime-1.28.2-ThirdPartyNotices.txt" 325054 0e07b95f3a8d6230037707c5c4a2b554d12c4cb67369669ac255635528ffcee2 \
    https://raw.githubusercontent.com/microsoft/onnxruntime/v1.28.2/ThirdPartyNotices.txt
install -m 644 "$ici"/licences/*.txt "$L/"
install -m 644 "$cache/onnxruntime-1.28.2-ThirdPartyNotices.txt" "$L/onnxruntime-ThirdPartyNotices.txt"
install -m 644 "$depot/res/dictionnaire/LICENCE-MPL-2.0.txt" "$L/MPL-2.0.txt"
install -m 644 "$depot/res/dictionnaire/README_dict_fr.txt" "$L/dictionnaire-francais.txt"
install -m 644 "$depot/assets/fonts/LICENSE-Inter.txt" "$L/police-Inter.txt"
install -m 644 "$depot/assets/fonts/LICENSE-JetBrainsMono.txt" "$L/police-JetBrainsMono.txt"
install -m 644 "$depot/LICENSE.md" "$L/Sooavoice.md"
install -m 644 "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$L/rust.html"
python3 -I "$ici/licences-rust.py" "$depot" "$L/code-compile.txt"

# Tout ce qui se charge est dans le paquet ou dans macOS, et vise arm64 et une version admise.
manque=0
while IFS= read -r f; do
    [ "$(lipo -archs "$f")" = arm64 ] || { echo "$f : $(lipo -archs "$f")" >&2; manque=1; }
    for d in $(otool -L "$f" | sed -n 's/^[[:space:]]*\([^ ]*\) (.*/\1/p'); do
        case $d in
            /System/Library/* | /usr/lib/*) ;;
            @rpath/*) [ -f "$(dirname "$f")/${d#@rpath/}" ] || [ -f "$C/Frameworks/${d#@rpath/}" ] || { echo "$f : $d manque" >&2; manque=1; } ;;
            *) echo "$f : dépendance inattendue $d" >&2; manque=1 ;;
        esac
    done
    if otool -l "$f" | grep -A2 LC_RPATH | grep -E 'path /(Users|opt|private)' >&2; then echo "$f : chemin de la machine de construction" >&2; manque=1; fi
    min=$(otool -l "$f" | awk '/minos/ { print $2; exit }')
    [ "$(printf '%s\n14.6\n' "$min" | sort -V | tail -1)" = 14.6 ] || { echo "$f : demande macOS $min" >&2; manque=1; }
done < <(find "$C/MacOS" "$C/Frameworks" -type f)
[ $manque = 0 ] || exit 1

# Du plus profond au paquet entier. Sans « hardened runtime » : il refuserait des bibliothèques sans équipe Apple.
xattr -cr "$A"
find "$C/MacOS/llama" "$C/Frameworks" -type f -print0 | xargs -0 codesign --force --sign - --timestamp=none
codesign --force --sign - --timestamp=none "$A"
codesign --verify --deep --strict --verbose=2 "$A"

ln -s /Applications "$travail/dmg/Applications"
install -m 644 "$depot/docs/MAC.md" "$travail/dmg/Lisez-moi.md"
for essai in 1 2 3; do # hdiutil échoue parfois (« Resource busy ») sur les machines de GitHub
    hdiutil create -quiet -ov -volname Sooavoice -srcfolder "$travail/dmg" -fs HFS+ -format UDZO "$sortie/$nom.dmg" && break
    [ $essai -lt 3 ] || exit 1
    sleep 5
done
hdiutil verify -quiet "$sortie/$nom.dmg"
(cd "$sortie" && shasum -a 256 "$nom.dmg" >"$nom.dmg.sha256" && cat "$nom.dmg.sha256" && ls -l "$nom.dmg")
