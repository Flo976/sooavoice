#!/bin/bash
# Étapes de construire-paquets.sh, lancées par lui dans son conteneur Ubuntu 22.04.
#   preparer     paquets d'Ubuntu (administrateur du conteneur)
#   construire   outils à version fixée dans /cible/outils, programme, puis paquets dans /sortie
# Montés : /source (dépôt, lecture seule), /cache (archives contrôlées, lecture seule), /cible, /sortie.
set -euo pipefail
[ -d /source ] && [ -d /cible ] || { echo "à lancer par construire-paquets.sh" >&2; exit 2; }

preparer() {
    [ ! -e /opt/pret ] || return 0
    export DEBIAN_FRONTEND=noninteractive
    # Ni documentation ni traductions : autant de place gagnée.
    printf 'path-exclude=/usr/share/%s/*\n' doc man locale info >/etc/dpkg/dpkg.cfg.d/leger
    apt-get update -q
    apt-get install -qy --no-install-recommends build-essential cmake pkg-config ca-certificates python3 xz-utils \
        bzip2 file desktop-file-utils libclang1-14 libclang-common-14-dev libwebkit2gtk-4.1-dev libgtk-3-dev libasound2-dev \
        libvulkan-dev libssl3 libgomp1 >/tmp/apt.txt || { tail -30 /tmp/apt.txt; exit 1; }
    touch /opt/pret
}

outils() {
    [ ! -e /cible/outils/pret ] || return 0
    rm -rf /cible/outils; mkdir -p /cible/outils/depli
    # Ubuntu 22.04 n'a pas glslc, et ses en-têtes Vulkan sont trop anciens pour ggml : ceux de LunarG, à part.
    for f in /cache/shaderc_*.deb /cache/vulkan-headers_*.deb; do dpkg-deb -x "$f" /cible/outils/vulkan; done
    tar xJf /cache/rust-*.tar.xz -C /cible/outils/depli --strip-components 1
    /cible/outils/depli/install.sh --prefix=/cible/outils/rust --disable-ldconfig \
        --components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu >/dev/null
    rm -rf /cible/outils/depli
    touch /cible/outils/pret
}

construire() {
    export HOME=/cible/maison CARGO_HOME=/cible/cargo CARGO_TARGET_DIR=/cible/target
    mkdir -p "$HOME"
    outils
    export PATH=/cible/outils/rust/bin:/cible/outils/vulkan/usr/bin:$PATH
    export VULKAN_SDK=/cible/outils/vulkan/usr LIBCLANG_PATH=/usr/lib/llvm-14/lib
    export SHERPA_ONNX_ARCHIVE_DIR=/cache CARGO_INCREMENTAL=0
    # Pas d'instructions propres à ce processeur : AVX2, FMA et F16C seulement, comme sous Windows. Ne pas
    # définir SOURCE_DATE_EPOCH ici : ggml y répondrait en retirant aussi l'AVX2.
    export GGML_NATIVE=OFF
    unset SOURCE_DATE_EPOCH
    # Aucun chemin de cette machine dans le programme, ni par Rust ni par le C++ (messages d'erreur de ggml).
    export RUSTFLAGS="--remap-path-prefix=/cible/cargo/registry/src=crates --remap-path-prefix=/cible/target=cible --remap-path-prefix=/source=sooavoice"
    export CFLAGS="-ffile-prefix-map=/cible/cargo/registry/src=crates -ffile-prefix-map=/cible/target=cible"
    export CXXFLAGS=$CFLAGS
    cd /source
    glslc --version | head -1; rustc --version; cmake --version | head -1; gcc --version | head -1
    cargo build --release --locked --no-default-features --features vulkan --bin sooavoice -j "${TACHES:-4}"
    bash scripts/linux/paquets.sh /cible/target/release /cache /cible/paquets /sortie
}

"${1:-construire}"
