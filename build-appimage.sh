#!/usr/bin/env bash
# Construit RSE-FS-<arch>.AppImage à partir des sources.
# Prérequis : cargo, un compilateur C (gcc) et curl.
set -euo pipefail
cd "$(dirname "$0")"
ARCH="$(uname -m)"

echo "==> Compilation (mode release)"
cargo build --release

APPDIR="build/RSE-FS.AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" \
         "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
         "$APPDIR/usr/share/fonts"

install -m755 target/release/rse-fs          "$APPDIR/usr/bin/rse-fs"
install -m755 packaging/AppRun               "$APPDIR/AppRun"
install -m644 packaging/rse-fs.desktop       "$APPDIR/rse-fs.desktop"
install -m644 packaging/rse-fs.desktop       "$APPDIR/usr/share/applications/rse-fs.desktop"
install -m644 packaging/rse-fs.svg           "$APPDIR/rse-fs.svg"
install -m644 packaging/rse-fs.svg           "$APPDIR/usr/share/icons/hicolor/scalable/apps/rse-fs.svg"
mkdir -p "$APPDIR/usr/share/metainfo"
install -m644 packaging/rse-fs.metainfo.xml  "$APPDIR/usr/share/metainfo/rse-fs.appdata.xml"
for s in 16 32 48 64 128 256 512; do
    mkdir -p "$APPDIR/usr/share/icons/hicolor/${s}x${s}/apps"
    install -m644 "packaging/icons/rse-fs-$s.png" "$APPDIR/usr/share/icons/hicolor/${s}x${s}/apps/rse-fs.png"
done
install -m644 packaging/icons/rse-fs-256.png "$APPDIR/.DirIcon"

# Polices libres aux dimensions de Calibri, Cambria, Arial et Times :
# les aperçus Word et Excel gardent la même mise en page que sous Office.
echo "==> Ajout des polices de document disponibles"
for f in Carlito-Regular.ttf Carlito-Bold.ttf Caladea-Regular.ttf Caladea-Bold.ttf \
         LiberationSans-Regular.ttf LiberationSans-Bold.ttf \
         LiberationSerif-Regular.ttf LiberationSerif-Bold.ttf; do
    p="$(find /usr/share/fonts -name "$f" -print -quit 2>/dev/null || true)"
    if [ -n "$p" ]; then
        install -m644 "$p" "$APPDIR/usr/share/fonts/"
        echo "    $f"
    fi
done

TOOL="build/appimagetool-$ARCH.AppImage"
if [ ! -x "$TOOL" ]; then
    echo "==> Téléchargement d'appimagetool"
    curl -fL -o "$TOOL" \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
    chmod +x "$TOOL"
fi

echo "==> Création de l'AppImage"
# --appimage-extract-and-run : fonctionne aussi sans FUSE (conteneur distrobox)
# Écrite à côté puis renommée : on peut recompiler pendant que l'ancienne version
# tourne (sinon « Text file busy »). La fenêtre déjà ouverte garde l'ancienne
# version jusqu'à sa fermeture ; le prochain lancement prend la nouvelle.
OUT="RSE-FS-$ARCH.AppImage"
rm -f "$OUT.new"
ARCH="$ARCH" "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$OUT.new"
mv -f "$OUT.new" "$OUT"
if pgrep -f "$OUT" >/dev/null 2>&1; then
    echo "    Une ancienne version est encore ouverte : fermez-la pour utiliser la nouvelle."
fi

echo
echo "Terminé : $(pwd)/RSE-FS-$ARCH.AppImage"
