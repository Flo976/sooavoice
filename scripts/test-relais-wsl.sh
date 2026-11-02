#!/usr/bin/env bash
# Test d'intégration : le VRAI relais Linux (compilé ici, sous WSL) en mode essai (--dry-run : il
# journalise au lieu de taper ou d'effacer), et l'émetteur Windows (sooavoice, test ignoré
# relay::tests::integration_relais_linux_wsl) qui s'y connecte par 127.0.0.1 (WSL en réseau
# « mirrored »). Rien n'est tapé dans aucune fenêtre ; la configuration du relais est dans un
# dossier temporaire (pas celle de l'utilisateur).
#
#   bash scripts/test-relais-wsl.sh
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/sooavoice-target-linux}"
port="${PORT:-47399}"

cd "$repo"
cargo build --release -p sooavoice-relais
bin="$CARGO_TARGET_DIR/release/sooavoice-relais"

tmp="$(mktemp -d)"
export SOOAVOICE_RELAIS_DIR="$tmp"
code="$("$bin" code-essai)"
"$bin" appairer "$code" --ecran ubuntu-2823a28e
log="$tmp/relais.log"
"$bin" servir --dry-run --log-texte --bind 127.0.0.1 --port "$port" 2>"$log" &
pid=$!
trap 'kill $pid 2>/dev/null || true; rm -rf "$tmp"' EXIT
sleep 0.5

winrepo="$(wslpath -w "$repo")"
# (« -- » ne passe pas par build.ps1, et WSLENV n'atteint pas toujours Windows : cargo appelé
# directement après env.ps1, variables posées dans la commande PowerShell.)
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command \
    "& { \$env:SOOAVOICE_TEST_RELAIS='127.0.0.1:$port'; \$env:SOOAVOICE_TEST_CODE='$code'; . '$winrepo\\scripts\\env.ps1'; Set-Location '$winrepo'; & \"\$cargoBin\\cargo.exe\" test --release relay::tests::integration_relais_linux_wsl -- --ignored --nocapture; exit \$LASTEXITCODE }"

echo "----- journal du relais (WSL) -----"
cat "$log"
grep -q 'aurait tapé : "Bonjour depuis Windows."' "$log"
grep -q 'aurait tapé : " Sooatek à Nosy Be"' "$log"
grep -q "coller : simulé" "$log"
# « Sooaclean » : tampon tenu par le relais, effacement calculé côté Linux.
grep -q 'aurait effacé 10 caractères : " deux mots"' "$log"
grep -q 'aurait effacé 38 caractères : "Une phrase à effacer en partie. Encore"' "$log"
grep -q "tout effacer : refusé — rien à effacer" "$log"
# « Sooa valide » : Entrée simulée, autre touche refusée.
grep -q "touche Return : simulé (essai) — Entrée" "$log"
grep -q "touche Delete : refusé — touche non autorisée : Delete" "$log"
echo "OK : phrases, commandes « Sooaclean » et « Sooa valide » reçues, authentifiées, déchiffrées et journalisées par le relais Linux."
