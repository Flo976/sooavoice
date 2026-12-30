#!/bin/bash
# Prépare llama-server (llama.cpp b13559 officiel, Metal et processeur) pour le correcteur et les résumés :
# DESTINATION/llama-server et les bibliothèques qu'il charge. Pendant Mac de scripts/paquet-llama.ps1.
#   scripts/mac/paquet-llama.sh DESTINATION CACHE      (DESTINATION : dossier absent ou vide)
set -euo pipefail
[ $# = 2 ] || { sed -n '2,4p' "$0"; exit 2; }
ici=$(cd "$(dirname "$0")" && pwd)
dest=$1 cache=$2 archive=llama-b13559-bin-macos-arm64.tar.gz
bash "$ici/telecharger.sh" "$cache/$archive" 17874912 59fdff6b7407771bbeb3cfe7122fcb908193905ff8b2046467a87391c9f19d44 \
    "https://github.com/ggml-org/llama.cpp/releases/download/b13559/$archive"

tmp=$(mktemp -d); trap 'rm -rf "${tmp:?}"' EXIT
tar xzf "$cache/$archive" -C "$tmp" --strip-components 1
mkdir -p "$dest"
[ -z "$(ls -A "$dest")" ] || { echo "$dest n'est pas vide" >&2; exit 1; }
# De proche en proche : tout ce que demande llama-server, sous le nom demandé, sans lien symbolique.
reste=llama-server
while [ -n "$reste" ]; do
    suite=
    for n in $reste; do
        [ ! -f "$dest/$n" ] || continue
        [ -f "$tmp/$n" ] || { echo "fichier manquant dans $archive : $n" >&2; exit 1; }
        cp -L "$tmp/$n" "$dest/$n"; chmod 755 "$dest/$n"
        suite="$suite $(otool -L "$dest/$n" | sed -n 's/^[[:space:]]*@rpath\/\([^ ]*\) .*/\1/p')"
    done
    reste=$(echo $suite)
done
ls "$dest"/libggml-metal.*dylib >/dev/null || { echo "Metal absent de llama-server" >&2; exit 1; }
echo "llama : $(ls "$dest" | wc -l | tr -d ' ') fichiers, $(du -sm "$dest" | cut -f1) Mo"
