#!/usr/bin/env bash
# Prépare la soumission d'Arbora à Flathub (après ./publier-github.sh).
#
#   ./preparer-flathub.sh          prépare la dernière version publiée (étiquette vX.Y.Z)
#   ./preparer-flathub.sh test     prépare, puis construit et installe le Flatpak en local
#
# Résultat dans flathub/ : le manifeste io.github.<nom>.Arbora.yml et cargo-sources.json
# (liste des bibliothèques Rust, car Flathub compile sans accès à Internet). Ce sont les
# deux fichiers à proposer à Flathub (voir docs/GUIDE.md, section « Publier »).
set -euo pipefail
cd "$(dirname "$0")"

command -v gh >/dev/null || { echo "GitHub CLI (gh) manque : voir publier-github.sh" >&2; exit 1; }
OWNER="$(gh api user -q .login)"
# Règle de Flathub : partie « domaine » en minuscules, « - » remplacé par « _ »
APPID="io.github.$(printf '%s' "$OWNER" | tr 'A-Z-' 'a-z_').Arbora"
TAG="$(git describe --tags --abbrev=0)"
COMMIT="$(git rev-list -n1 "$TAG")"
echo "==> $APPID, version $TAG ($COMMIT)"

mkdir -p flathub
sed -e "s|@APPID@|$APPID|g" -e "s|@OWNER@|$OWNER|g" -e "s|@TAG@|$TAG|g" -e "s|@COMMIT@|$COMMIT|g" \
    packaging/flatpak/arbora.yml.in > "flathub/$APPID.yml"

# Liste des bibliothèques Rust, tirée de Cargo.lock
GEN=build/flatpak-cargo-generator.py
mkdir -p build
if [ ! -f "$GEN" ]; then
    curl -fsSL -o "$GEN" \
        https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
fi
python3 -c "import aiohttp, tomlkit" 2>/dev/null || python3 -m pip install --user --quiet aiohttp tomlkit
python3 "$GEN" Cargo.lock -o flathub/cargo-sources.json
echo "==> Fichiers prêts dans flathub/"

if [ "${1:-}" = "test" ]; then
    echo "==> Construction locale du Flatpak (premier passage : long)"
    flatpak install -y --user flathub org.flatpak.Builder org.freedesktop.Sdk//24.08 \
        org.freedesktop.Platform//24.08 org.freedesktop.Sdk.Extension.rust-stable//24.08
    (cd flathub && flatpak run org.flatpak.Builder --user --install --force-clean \
        ../build/flatpak "$APPID.yml")
    echo "==> Installé : flatpak run $APPID"
    echo "==> Contrôle Flathub :"
    flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest "flathub/$APPID.yml" || true
fi
