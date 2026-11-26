#!/usr/bin/env bash
# Publie RSE-FS sur GitHub, une seule fois. À lancer dans le dossier du projet :
#
#   ./publier-github.sh            dépôt public « rse-fs »
#   ./publier-github.sh autre-nom  autre nom de dépôt
#
# Le script crée le dépôt sur votre compte, envoie le code, puis l'étiquette de la
# version (Cargo.toml) :
# GitHub compile alors l'AppImage et le .exe Windows (onglet Actions, une dizaine de
# minutes) et les met dans Releases.
set -euo pipefail
cd "$(dirname "$0")"
NAME="${1:-rse-fs}"
VERSION="v$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"

if ! command -v gh >/dev/null; then
    echo "GitHub CLI (gh) manque. Installez-le, puis relancez :" >&2
    echo "  brew install gh        (Bluefin, hors conteneur)" >&2
    echo "  sudo dnf install gh    (Fedora, dans la distrobox)" >&2
    exit 1
fi
if ! gh auth status >/dev/null 2>&1; then
    echo "==> Connexion à GitHub (le navigateur va s'ouvrir)"
    gh auth login --web --git-protocol https
fi
if ! git config user.name >/dev/null || ! git config user.email >/dev/null; then
    echo "Indiquez d'abord votre nom et votre e-mail pour git, par exemple :" >&2
    echo '  git config --global user.name "Roberto Segalla"' >&2
    echo '  git config --global user.email "adresse@exemple.ch"' >&2
    exit 1
fi

# Adresses de la fiche AppStream (logithèques, Flathub) : votre nom GitHub
OWNER="$(gh api user -q .login)"
# Identifiant Flathub : minuscules, « - » remplacé par « _ » (RSE-1967 -> rse_1967)
OWNER_ID="$(printf '%s' "$OWNER" | tr 'A-Z-' 'a-z_')"
sed -i -e "s|@OWNER_ID@|$OWNER_ID|g" -e "s|@OWNER@|$OWNER|g" packaging/rse-fs.metainfo.xml

if [ ! -d .git ]; then
    git init -b main
fi
git add -A
git commit -m "RSE-FS ${VERSION#v} : première publication" || echo "(rien de nouveau à enregistrer)"

echo "==> Création du dépôt $NAME"
gh repo create "$NAME" --public --source . --remote origin --push \
    --description "Gestionnaire de fichiers en Rust, rapide, avec aperçu intégré (GPL-3.0)"

echo "==> Étiquette $VERSION : lance la compilation des versions Linux et Windows"
git tag -a "$VERSION" -m "RSE-FS $VERSION"
git push origin "$VERSION"

echo
echo "Terminé : $(gh repo view --json url -q .url)"
echo "Suivi de la compilation : onglet Actions ; fichiers prêts dans Releases."
