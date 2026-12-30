#!/bin/bash
# Prend des archives de la liste archives.txt, contrôlées par leur taille et leur SHA-256.
#   scripts/linux/telecharger.sh CACHE [NOM...]      sans nom : toutes
# Une archive déjà dans CACHE est contrôlée, pas reprise.
set -euo pipefail
[ $# -ge 1 ] || { sed -n '2,4p' "$0"; exit 2; }
liste=$(dirname "$(realpath "$0")")/archives.txt
cache=$1; shift
mkdir -p "$cache"
[ $# -gt 0 ] || mapfile -t noms < <(awk '!/^#/ && NF { print $1 }' "$liste")
[ $# -eq 0 ] || noms=("$@")
bonne() { [ -f "$1" ] && [ "$(stat -c %s "$1")" = "$2" ] && echo "$3  $1" | sha256sum --check --status; }
for nom in "${noms[@]}"; do
    read -r _ taille sha adresse < <(grep -F -- "$nom " "$liste") || { echo "inconnu : $nom" >&2; exit 1; }
    f=$cache/$nom
    if ! bonne "$f" "$taille" "$sha"; then
        echo "Téléchargement : $nom ($((taille / 1000000)) Mo)"
        curl -fL --silent --show-error --retry 3 -o "$f.part" "$adresse"
        bonne "$f.part" "$taille" "$sha" || { rm -f "$f.part"; echo "taille ou SHA-256 incorrect : $nom" >&2; exit 1; }
        mv "$f.part" "$f"
    fi
    echo "OK (vérifié) $nom"
done
