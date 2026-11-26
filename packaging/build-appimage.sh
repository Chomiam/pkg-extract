#!/usr/bin/env bash
# Construit dist/PKG_Extract-<version>-x86_64.AppImage (+ .zsync pour AppImageUpdate).
#
# Variables :
#   PKGX_REPO      owner/repo GitHub (vérification de MAJ + infos de mise à jour embarquées)
#   APPIMAGETOOL   chemin d'appimagetool (téléchargé dans target/ sinon)
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH=x86_64
APPDIR=target/appimage/AppDir
OUT="dist/PKG_Extract-${VERSION}-${ARCH}.AppImage"

cargo build --release --bin pkg-extract --bin pkg-extract-cli

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps" dist
install -m755 target/release/pkg-extract target/release/pkg-extract-cli "$APPDIR/usr/bin/"
install -m644 packaging/pkg-extract.desktop "$APPDIR/usr/share/applications/"
install -m644 packaging/pkg-extract.desktop "$APPDIR/"
install -m644 packaging/pkg-extract.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/"
install -m644 packaging/pkg-extract.png "$APPDIR/pkg-extract.png"
ln -sf pkg-extract.png "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
# `PKG_Extract.AppImage cli …` lance l'outil en ligne de commande.
if [ "$1" = "cli" ]; then shift; exec "$HERE/usr/bin/pkg-extract-cli" "$@"; fi
exec "$HERE/usr/bin/pkg-extract" "$@"
EOF
chmod +x "$APPDIR/AppRun"

TOOL="${APPIMAGETOOL:-target/appimagetool-${ARCH}.AppImage}"
if [ ! -x "$TOOL" ]; then
    curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${ARCH}.AppImage"
    chmod +x "$TOOL"
fi

UPDATE_ARGS=()
if [ -n "${PKGX_REPO:-}" ]; then
    # Permet la mise à jour différentielle avec AppImageUpdate / appimageupdatetool.
    UPDATE_ARGS=(-u "gh-releases-zsync|${PKGX_REPO%%/*}|${PKGX_REPO##*/}|latest|PKG_Extract-*-${ARCH}.AppImage.zsync")
fi

rm -f "$OUT" "$OUT.zsync"
ARCH=$ARCH APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "${UPDATE_ARGS[@]}" "$APPDIR" "$OUT"
[ -f "$(basename "$OUT").zsync" ] && mv "$(basename "$OUT").zsync" dist/
ls -la dist/
