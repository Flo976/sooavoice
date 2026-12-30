#!/bin/bash
# telecharger.sh FICHIER OCTETS SHA256 ADRESSE : prend le fichier s'il manque, et contrôle taille et empreinte.
# Un fichier refusé garde le nom .part : il ne sert jamais.
set -euo pipefail
bon() { [ -f "$1" ] && [ "$(stat -f %z "$1")" = "$2" ] && echo "$3  $1" | shasum -a 256 -c - >/dev/null 2>&1; }
if ! bon "$1" "$2" "$3"; then
    mkdir -p "$(dirname "$1")"
    curl -fsSL --retry 3 -o "$1.part" "$4"
    bon "$1.part" "$2" "$3" || { echo "taille ou SHA-256 incorrect : $(basename "$1")" >&2; exit 1; }
    mv -f "$1.part" "$1"
fi
echo "vérifié : $(basename "$1")"
