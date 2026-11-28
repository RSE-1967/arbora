#!/usr/bin/env bash
# Construction de l'AppImage sur Bluefin (système immuable).
# La compilation se fait dans un conteneur distrobox Fedora de la même version
# que le système : rien n'est installé sur le système de base.
set -euo pipefail
cd "$(dirname "$0")"
SRC="$(pwd)"
# Nom gardé de l'ancienne version : le conteneur déjà créé reste utilisable
# Nom du conteneur : BOX=tauri ./bluefin-build.sh pour en utiliser un autre
BOX="${BOX:-fichiers-build}"
FEDORA="$(rpm -E %fedora 2>/dev/null || echo 42)"

if ! podman container exists "$BOX" 2>/dev/null; then
    echo "==> Création du conteneur $BOX (Fedora $FEDORA)"
    distrobox create --yes --name "$BOX" --image "registry.fedoraproject.org/fedora-toolbox:$FEDORA"
fi

echo "==> Compilation dans le conteneur"
distrobox enter "$BOX" -- bash -lc "
    set -e
    sudo dnf install -y gcc curl findutils >/dev/null
    sudo dnf install -y --skip-unavailable google-carlito-fonts google-crosextra-caladea-fonts \
        liberation-sans-fonts liberation-serif-fonts >/dev/null || true
    if ! command -v cargo >/dev/null; then
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    fi
    source \"\$HOME/.cargo/env\" 2>/dev/null || true
    cd '$SRC'
    ./build-appimage.sh
"
