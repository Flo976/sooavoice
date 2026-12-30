#!/bin/bash
# Contrôle les paquets Linux finis, sans rien installer : contenu, bibliothèques, version de GLIBC exigée,
# chemins de la machine de construction, licences.
#   scripts/linux/verifier-paquets.sh PAQUET.deb PAQUET.tar.gz
# À lancer sur la plus ancienne distribution servie (le conteneur de construction). Code 1 si un point échoue.
set -uo pipefail
[ $# = 2 ] || { sed -n '2,5p' "$0"; exit 2; }
deb=$(realpath -e "$1") tgz=$(realpath -e "$2") || exit 2
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
echecs=0
vide() { # vide NOM TEXTE : réussi si TEXTE est vide
    if [ -z "$2" ]; then echo "ok     $1"; else echecs=$((echecs + 1)); echo "ECHEC  $1"; sed 's/^/       | /' <<<"$2"; fi
}
egal() { if [ "$2" = "$3" ]; then echo "ok     $1"; else vide "$1" "voulu « $2 », obtenu « $3 »"; fi; }

mkdir "$tmp/deb" "$tmp/tar"
dpkg-deb -R "$deb" "$tmp/deb"; tar xzf "$tgz" -C "$tmp/tar"
D=$tmp/deb/opt/sooavoice T=$(echo "$tmp"/tar/*)/programme
version=$(dpkg-deb -f "$deb" Version)

egal "noms des deux paquets" "Sooavoice-$version-linux-x86_64.deb Sooavoice-$version-linux-x86_64.tar.gz" \
    "$(basename "$deb") $(basename "$tgz")"
egal "version du programme" "sooavoice $version" "$(env -i "$D/sooavoice" --version)"
vide "même programme dans les deux paquets" "$(diff -r "$D" "$T" | grep -v 'Only in .*: VERSION$')"

# Le .deb n'écrit que dans /opt/sooavoice et aux places prévues de /usr.
liste=$(dpkg-deb -c "$deb")
vide "fichiers du .deb aux seules places prévues" "$(cd "$tmp/deb" && find . -mindepth 1 -not -path './DEBIAN*' | while read -r f; do
    case $f in
        ./opt | ./opt/sooavoice | ./opt/sooavoice/* | ./usr | ./usr/bin | ./usr/bin/sooavoice | ./usr/share) ;;
        ./usr/share/applications | ./usr/share/applications/sooavoice.desktop) ;;
        ./usr/share/doc | ./usr/share/doc/sooavoice | ./usr/share/doc/sooavoice/copyright) ;;
        ./usr/share/icons | ./usr/share/icons/hicolor | ./usr/share/icons/hicolor/*x*) ;;
        *) echo "$f" ;;
    esac
done)"
egal "commande du .deb" /opt/sooavoice/sooavoice "$(readlink "$tmp/deb/usr/bin/sooavoice")"
vide "propriétaire root, sans droit spécial ni écriture pour tous" \
    "$(awk '$2 != "root/root" || ($1 !~ /^l/ && ($1 ~ /[sStT]/ || substr($1, 9, 1) == "w" || substr($1, 6, 1) == "w"))' <<<"$liste")"
vide "ni modèle ni fichier de travail" "$(find "$tmp" -name '*.gguf' -o -name '*.bin' -o -name '*.onnx' -o -name '*.log' -o -name '*.wav' -o -name '*.d')"
vide "lanceur valide" "$(sed 's|@PROGRAMME@|/opt/sooavoice/sooavoice|' "$(dirname "$T")/sooavoice.desktop" | cmp - "$tmp/deb/usr/share/applications/sooavoice.desktop" 2>&1
    ! command -v desktop-file-validate >/dev/null || desktop-file-validate "$tmp/deb/usr/share/applications/sooavoice.desktop" 2>&1)"
for f in LISEZMOI.md WAYLAND.md; do [ -s "$D/$f" ] || vide "mode d'emploi présent : $f" "absent"; done
printf 'flags : avx2 fma f16c\n' >"$tmp/recent"; printf 'flags : fma f16c avx\n' >"$tmp/ancien"
egal "processeur trop ancien refusé à l'installation" "0 1" \
    "$(for c in recent ancien; do CPUINFO=$tmp/$c sh "$tmp/deb/DEBIAN/preinst" install >/dev/null 2>&1; echo $?; done | xargs)"
for f in LICENSE.md licences/rust.html licences/{LICENCES-TIERS,llama.cpp,sherpa-onnx,onnxruntime-ThirdPartyNotices,code-compile,MPL-2.0,dictionnaire-francais,police-Inter,police-JetBrainsMono}.txt; do
    [ -s "$D/$f" ] || vide "licence présente : $f" "absente"
done

# Bibliothèques : sans variable d'aide, comme chez l'utilisateur.
binaires=$(find "$D" -type f \( -name '*.so*' -o -name sooavoice -o -name llama-server \) | sort)
echo "       $(wc -l <<<"$binaires") programmes et bibliothèques"
vide "aucune bibliothèque introuvable" "$(for f in $binaires; do env -i ldd "$f" 2>&1 | grep 'not found' | sed "s|^|${f#"$D/"} :|"; done)"
for n in libsherpa-onnx-c-api.so libonnxruntime.so; do
    egal "$n prise à côté du programme" "$D/$n" "$(env -i ldd "$D/sooavoice" | awk -v n=$n '$1 == n { print $3 }')"
done
egal "chemin de recherche du programme" '$ORIGIN' "$(readelf -d "$D/sooavoice" | sed -n 's/.*\(RPATH\|RUNPATH\).*\[\(.*\)\]/\2/p')"
plus_haute() { for f in $binaires; do objdump -T "$f"; done 2>/dev/null | grep -oE "$1_[0-9.]+" | sort -Vu | tail -1; }
for v in GLIBC_2.35 GLIBCXX_3.4.30; do
    exigee=$(plus_haute "${v%_*}")
    egal "$exigee exigée, $v permise" "$v" "$(printf '%s\n%s\n' "$exigee" "$v" | sort -V | tail -1)"
done

# Chemins de la machine de construction. Ceux de llama.cpp et de sherpa-onnx viennent de leurs auteurs.
vide "aucun chemin de construction dans le programme" \
    "$(strings -n 6 "$D/sooavoice" | grep -E '(^|[^A-Za-z0-9._-])/(cible|source|cache|sortie|home|root|mnt|build|tmp/[a-z]|opt/outils|Users)/' | sort -u | head -20)"
# Les crates aes et crc32fast regardent le processeur avant d'employer AVX-512 ; ggml, compilé, ne le fait pas.
egal "calcul avec AVX2, sans AVX-512 imposé" "oui " "$(objdump -d --no-show-raw-insn "$D/sooavoice" | awk '
    /^[0-9a-f]+ </ { f = $2 }  /%ymm/ && f ~ /ggml/ { y = "oui" }  /%zmm/ && f !~ /(3aes|9crc32fast)/ && !(f in z) { z[f]; r = r f }
    END { print y " " r }')"

# llama-server répond depuis sa place, sans carte ni affichage.
for v in cpu vulkan; do
    egal "llama/$v/llama-server répond" 0 "$(env -i "$D/llama/$v/llama-server" --version >"$tmp/s" 2>&1; echo $?)"
done
echo "       $(grep -m1 version "$tmp/s")"
echo "$echecs échec(s)"
[ $echecs = 0 ]
