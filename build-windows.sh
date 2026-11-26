#!/usr/bin/env bash
# Compile la version Windows de RSE-FS depuis Linux (Fedora, distrobox Bluefin).
# Résultat : dist/RSE-FS.exe, un seul fichier à copier sur le PC Windows.
#
# Utilise la cible x86_64-pc-windows-gnu (compilateur MinGW) : pas besoin de
# Windows ni de Visual Studio.
set -euo pipefail
cd "$(dirname "$0")"
TARGET=x86_64-pc-windows-gnu

# 1. Compilateur MinGW (une seule fois)
if ! command -v x86_64-w64-mingw32-gcc >/dev/null; then
    if command -v dnf >/dev/null; then
        echo "==> Installation du compilateur Windows (MinGW)"
        sudo dnf install -y mingw64-gcc mingw64-winpthreads-static
    else
        echo "Installez MinGW-w64 (paquet mingw64-gcc ou gcc-mingw-w64-x86-64), puis relancez." >&2
        exit 1
    fi
fi

# 2. Cible Rust pour Windows (une seule fois)
if ! rustup target list --installed | grep -qx "$TARGET"; then
    echo "==> Ajout de la cible Rust $TARGET"
    rustup target add "$TARGET"
fi

# 3. Compilation. crt-static : les bibliothèques C sont intégrées au .exe, aucune DLL
#    à joindre.
echo "==> Compilation pour Windows (quelques minutes la première fois)"
RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+crt-static" cargo build --release --target "$TARGET"

mkdir -p dist
cp "target/$TARGET/release/rse-fs.exe" dist/RSE-FS.exe
echo "==> Terminé : dist/RSE-FS.exe ($(du -h dist/RSE-FS.exe | cut -f1))"
echo "    Copiez ce fichier sur le PC Windows et lancez-le : rien à installer."
