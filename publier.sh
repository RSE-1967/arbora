#!/usr/bin/env bash
# Publie une modification d'Arbora sur GitHub, en une commande.
# À lancer dans un terminal normal (hors distrobox), dans le dossier du projet :
#
#   ./publier.sh "Message du commit"              compile, teste, commit, push
#   ./publier.sh --tag "Message du commit"        idem + étiquette vX.Y.Z (Cargo.toml)
#   ./publier.sh --sans-build "Message"           saute la compilation et les tests
#
# Étapes :
#   1. remet le nom GitHub dans la fiche AppStream ;
#   2. compile et teste dans la distrobox (cargo build --release, cargo test,
#      ./build-appimage.sh) : si quelque chose échoue, rien ne part sur GitHub ;
#   3. vérifie qu'aucune donnée personnelle n'est dans les lignes ajoutées ;
#   4. git add, commit, push ; puis étiquette si --tag (GitHub Actions compile
#      alors l'AppImage et le .exe et les met dans Releases).
#
# Conteneur utilisé : BOX=autre ./publier.sh ... pour en changer.
set -euo pipefail
cd "$(dirname "$0")"

BOX="${BOX:-tauri}"
TAG=0
BUILD=1

# --- Lecture des options -------------------------------------------------------
while [ $# -gt 0 ]; do
    case "$1" in
        --tag)        TAG=1; shift ;;
        --sans-build) BUILD=0; shift ;;
        -h|--help)    sed -n '2,17p' "$0"; exit 0 ;;
        --*)          echo "Option inconnue : $1" >&2; exit 1 ;;
        *)            break ;;
    esac
done
MSG="${1:-}"
if [ -z "$MSG" ]; then
    echo "Il manque le message du commit, par exemple :" >&2
    echo '  ./publier.sh "Vue colonnes : tri par date"' >&2
    exit 1
fi

VERSION="v$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
BRANCHE="$(git rev-parse --abbrev-ref HEAD)"

# Contrôle de l'étiquette avant tout travail : inutile de compiler pour rien
if [ "$TAG" = 1 ] && git rev-parse -q --verify "refs/tags/$VERSION" >/dev/null; then
    echo "L'étiquette $VERSION existe déjà. Montez la version dans Cargo.toml." >&2
    exit 1
fi

# --- 1. Nom GitHub dans la fiche AppStream --------------------------------------
sed -i -e "s|@OWNER_ID@|rse_1967|g" -e "s|@OWNER@|RSE-1967|g" packaging/arbora.metainfo.xml

# --- 2. Compilation et tests dans la distrobox ----------------------------------
if [ "$BUILD" = 1 ]; then
    echo "==> Compilation et tests dans la distrobox « $BOX »"
    # Le dossier personnel est partagé avec la distrobox : même chemin des deux côtés
    distrobox enter "$BOX" -- bash -lc "
        set -e
        source \"\$HOME/.cargo/env\" 2>/dev/null || true
        cd '$(pwd)'
        cargo build --release
        cargo test
        ./build-appimage.sh
    "
fi

# --- 3. Données personnelles ----------------------------------------------------
git add -A
if git diff --cached --quiet; then
    echo "Rien de nouveau à enregistrer."
else
    # On ne regarde que les lignes ajoutées. Le motif est coupé en deux pour que
    # ce script ne se signale pas lui-même.
    PERSO="$(git diff --cached -U0 | grep '^+' | grep -v '^+++' \
        | grep -nE "/home/""rse|[a-z0-9-]+\.sharepoint\.com" \
        | grep -viE "exemple|example|contoso|tenant|votre|your" || true)"
    if [ -n "$PERSO" ]; then
        echo "Données personnelles possibles dans les ajouts, publication annulée :" >&2
        echo "$PERSO" >&2
        echo "Corrigez, ou retirez le fichier avec : git restore --staged <fichier>" >&2
        exit 1
    fi

    # --- 4. Commit et envoi -----------------------------------------------------
    echo "==> Fichiers enregistrés"
    git status --short
    git commit -m "$MSG"
fi

echo "==> Envoi sur GitHub (branche $BRANCHE)"
git push origin "$BRANCHE"

if [ "$TAG" = 1 ]; then
    echo "==> Étiquette $VERSION : GitHub compile l'AppImage et le .exe"
    git tag -a "$VERSION" -m "Arbora $VERSION"
    git push origin "$VERSION"
fi

echo
echo "Terminé. Suivi : https://github.com/RSE-1967/arbora/actions"
