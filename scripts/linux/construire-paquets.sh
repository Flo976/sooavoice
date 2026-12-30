#!/bin/bash
# Fabrique les paquets Linux dans un conteneur Ubuntu 22.04 figé par son empreinte : c'est ce qui fixe la
# plus ancienne version de Linux servie (GLIBC 2.35 : Ubuntu 22.04, Debian 12 et plus récents).
#
#   scripts/linux/construire-paquets.sh SORTIE     prépare le conteneur si besoin, compile, fait les paquets
#   scripts/linux/construire-paquets.sh nettoyer   supprime le conteneur, puis l'image et les fichiers compilés
#
# Demande Docker, sans sudo, et 1,5 Go sur son disque. Variables :
#   CACHE    archives téléchargées (par défaut ~/.cache/sooavoice-construction)
#   CIBLE    outils et fichiers compilés, 4 Go (par défaut /dev/shm/sooavoice-construction, en mémoire)
#   TACHES   compilations en même temps (par défaut la moitié des processeurs)
#   DISQUE   place libre à laisser, en Mo (par défaut 12288) : refus au départ, arrêt en route
# Le conteneur est gardé entre deux constructions, pour ne pas réinstaller les outils.
set -euo pipefail
image=ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
nom=sooavoice-construction
ici=$(dirname "$(realpath "$0")")
depot=$(realpath "$ici/../..")
CACHE=${CACHE:-$HOME/.cache/sooavoice-construction} CIBLE=${CIBLE:-/dev/shm/sooavoice-construction}
TACHES=${TACHES:-$((($(nproc) + 1) / 2))} DISQUE=${DISQUE:-12288}

[ $# = 1 ] || { sed -n '2,15p' "$0"; exit 2; }
if [ "$1" = nettoyer ]; then
    docker rm -f "$nom" >/dev/null 2>&1 || true
    # Refusé par Docker si un autre conteneur s'en sert.
    docker rmi "$image" || true
    rm -rf "$CIBLE"
    exit
fi
mkdir -p "$1" "$CACHE" "$CIBLE"
sortie=$(realpath "$1") CACHE=$(realpath "$CACHE") CIBLE=$(realpath "$CIBLE")

racine=$(docker info --format '{{.DockerRootDir}}')
[ -d "$racine" ] || racine=/
libre() { df --output=avail -BM "$racine" | tail -1 | tr -dc 0-9; }
besoin=0
docker container inspect "$nom" >/dev/null 2>&1 || besoin=1500
[ "$(libre)" -ge $((DISQUE + besoin)) ] || { echo "disque : $(libre) Mo libres, il en faut $((DISQUE + besoin))" >&2; exit 75; }
echo "Disque : $(libre) Mo libres"

bash "$ici/telecharger.sh" "$CACHE"

# Le conteneur sert à une seule copie du dépôt, montée en lecture seule.
if [ "$(docker container inspect "$nom" --format '{{range .Mounts}}{{.Source}}|{{end}}' 2>/dev/null | tr '|' '\n' | sort)" != "$(printf '\n%s\n%s\n%s\n%s' "$depot" "$CACHE" "$CIBLE" "$sortie" | sort)" ]; then
    docker rm -f "$nom" >/dev/null 2>&1 || true
    docker run -d --name "$nom" --label sooavoice=construction --cpus "$TACHES" \
        --mount "type=bind,src=$depot,dst=/source,readonly" --mount "type=bind,src=$CACHE,dst=/cache,readonly" \
        --mount "type=bind,src=$CIBLE,dst=/cible" --mount "type=bind,src=$sortie,dst=/sortie" \
        --tmpfs /var/cache/apt --tmpfs /var/lib/apt/lists --tmpfs /tmp:exec \
        "$image" sleep infinity >/dev/null
fi
docker start "$nom" >/dev/null

# Surveille le disque, partagé avec d'autres projets : le conteneur s'arrête avant de le remplir.
(while sleep 3; do [ "$(libre)" -ge "$DISQUE" ] || { echo "ARRÊT : moins de $DISQUE Mo libres" >&2; docker kill "$nom" >/dev/null; exit; }; done) &
garde=$!
trap 'kill $garde 2>/dev/null; docker stop -t 1 "$nom" >/dev/null 2>&1 || true' EXIT

docker exec "$nom" bash /source/scripts/linux/dans-le-conteneur.sh preparer
docker exec -u "$(id -u):$(id -g)" -e TACHES="$TACHES" "$nom" bash /source/scripts/linux/dans-le-conteneur.sh construire
echo "Conteneur : $(docker ps -as --filter "name=^$nom\$" --format '{{.Size}}') ; compilation : $(du -sm "$CIBLE" | cut -f1) Mo ; disque : $(libre) Mo libres"
