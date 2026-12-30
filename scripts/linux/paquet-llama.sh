#!/bin/bash
# Prépare llama-server (llama.cpp b13559 officiel) pour le correcteur et les résumés : <STAGE>/llama/cpu et
# <STAGE>/llama/vulkan. Pendant Linux de scripts/paquet-llama.ps1, appelé par paquets.sh.
#   scripts/linux/paquet-llama.sh STAGE CACHE
#
# Les archives sont contrôlées (archives.txt), puis réduites à llama-server et aux bibliothèques qu'il
# charge, plus libggml-vulkan.so pour la carte. Toutes les variantes libggml-cpu-*.so sont gardées :
# llama.cpp choisit au lancement celle du processeur. Les fichiers identiques des deux dossiers sont liés
# en dur : ils ne comptent qu'une fois, dans les paquets comme sur le disque.
set -euo pipefail
[ $# = 2 ] || { sed -n '2,5p' "$0"; exit 2; }
ici=$(dirname "$(realpath "$0")")
dest=$1/llama cache=$2
declare -A archives=([cpu]=llama-b13559-bin-ubuntu-x64.tar.gz [vulkan]=llama-b13559-bin-ubuntu-vulkan-x64.tar.gz)
bash "$ici/telecharger.sh" "$cache" "${archives[@]}"

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
rm -rf "$dest"; mkdir -p "$dest"
for v in cpu vulkan; do
    mkdir "$tmp/$v" "$dest/$v"
    tar xzf "$cache/${archives[$v]}" -C "$tmp/$v" --strip-components 1
    # Chaque bibliothèque sous le nom que cherche le chargeur, sans lien symbolique.
    noms=(llama-server libllama-server-impl.so libllama-common.so.1 libllama.so.1 libmtmd.so.1 libggml.so.1 libggml-base.so.1)
    for f in "$tmp/$v"/libggml-cpu-*.so; do noms+=("$(basename "$f")"); done
    [ $v = cpu ] || noms+=(libggml-vulkan.so)
    [ -f "$tmp/$v/libggml-cpu-x64.so" ] || { echo "libggml-cpu-x64.so absent de ${archives[$v]}" >&2; exit 1; }
    for n in "${noms[@]}"; do
        if [ $v = vulkan ] && cmp -s "$tmp/$v/$n" "$dest/cpu/$n"; then
            ln "$dest/cpu/$n" "$dest/$v/$n"
        else
            install -m 755 "$(realpath -e "$tmp/$v/$n")" "$dest/$v/$n"
        fi
    done
    # Rien ne manque : tout ce que ces fichiers demandent est à côté d'eux ou vient du système.
    manque=$(cd "$dest/$v" && for n in "${noms[@]}"; do readelf -d "$n" | sed -n 's/.*NEEDED.*\[\(lib\(llama\|ggml\|mtmd\).*\)\]/\1/p'; done |
        sort -u | while read -r n; do [ -f "$n" ] || echo "$n"; done)
    [ -z "$manque" ] || { echo "llama/$v : il manque $manque" >&2; exit 1; }
    echo "llama/$v : ${#noms[@]} fichiers"
done
echo "llama : $(du -sm "$dest" | cut -f1) Mo"
