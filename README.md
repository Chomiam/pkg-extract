# PKG Extract — PS4

Application Rust + Slint qui **reconnaît** les `.pkg` PS4 d'un dossier de dumps (jeu, mises à jour, DLC)
et les **extrait** dans une arborescence prête à l'emploi (ShadPS4, analyse…).

![Extraction en cours (thème sombre)](docs/screenshot-dark.png)

| Thème clair | Accueil |
|---|---|
| ![Thème clair](docs/screenshot-light.png) | ![Écran d'accueil](docs/screenshot-empty.png) |

## Installation

Télécharge `PKG_Extract-<version>-x86_64.AppImage` depuis les
[releases](https://github.com/Chomiam/pkg-extract/releases/latest), puis :

```bash
chmod +x PKG_Extract-*-x86_64.AppImage && ./PKG_Extract-*-x86_64.AppImage
```

## Utilisation

```bash
cargo build --release
./target/release/pkg-extract                 # interface graphique
./target/release/pkg-extract "/chemin/dumps" # analyse directe au démarrage
```

1. Choisis le dossier des dumps (sous-dossiers inclus) → **Analyser**.
2. Coche les PKG voulus (jeu / MAJ / DLC, icône et titre lus dans `param.sfo`).
3. Choisis le dossier de sortie → **Extraire**.

Organisation de la sortie :

| Type        | Dossier                                    |
|-------------|--------------------------------------------|
| Jeu         | `<sortie>/CUSA00242/`                      |
| Mise à jour | `<sortie>/CUSA00242-UPDATE/` (ou fusionnée dans le jeu avec l'option) |
| DLC         | `<sortie>/CUSA00242-DLC/<LABEL>/`          |

Ordre d'extraction : jeu, puis mises à jour par version croissante, puis DLC. Avec la fusion activée,
la MAJ écrase donc bien les fichiers du jeu de base.

Les MAJ et DLC sont rattachés à leur jeu par Title ID (une carte par jeu, même si le
jeu de base n'est pas dans le dossier). Bouton soleil/lune en haut à droite pour le thème.

## AppImage et mises à jour

Chaque tag `vX.Y.Z` poussé sur GitHub lance `.github/workflows/release.yml`, qui :

1. vérifie que le tag correspond à la `version` de `Cargo.toml` ;
2. lance les tests puis `packaging/build-appimage.sh` ;
3. publie `PKG_Extract-X.Y.Z-x86_64.AppImage` et son `.zsync` dans la release.

Publier une nouvelle version :

```bash
# 1. changer `version` dans Cargo.toml, puis :
git commit -am "v0.2.0" && git tag v0.2.0 && git push --follow-tags
```

Au lancement, l'app interroge (en arrière-plan) la dernière release GitHub et affiche
une bannière si une version plus récente existe, avec un lien vers la release.
La mise à jour reste manuelle : télécharger la nouvelle AppImage, ou utiliser
[AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate) grâce aux
informations zsync embarquées (`appimageupdatetool PKG_Extract-*.AppImage`).
`PKGX_NO_UPDATE_CHECK=1` désactive la vérification.

`PKG_Extract-*.AppImage cli scan <dossier>` donne accès à l'outil en ligne de commande.

### Ligne de commande

```bash
pkg-extract-cli scan    <dossier>
pkg-extract-cli info    <fichier.pkg>
pkg-extract-cli list    <fichier.pkg>
pkg-extract-cli extract <fichier.pkg|dossier> <sortie> [--merge]
```

## Fonctionnement

```text
.pkg ─┬─ table d'entrées → sce_sys/ (param.sfo, icon0.png, license.dat, trophées…)
      └─ PFS externe (AES-XTS, clés dérivées de l'EKPFS)
           └─ uroot/pfs_image.dat (PFSC : blocs zlib de 64 Kio)
                └─ PFS interne → fichiers du jeu
```

* Seuls les **fake PKG (fpkg)** sont déchiffrables : leurs clés RSA sont publiques
  (`src/keys.rs`, générées depuis LibOrbisPkg). Les PKG officiels Sony sont détectés
  et signalés « non déchiffrable ».
* L'extraction est parallèle (jusqu'à 8 threads) avec progression, débit et annulation.
* Les chemins provenant du PKG sont validés (pas de `..` ni de chemin absolu).
* `license.info` reste chiffré (clé n°2, inconnue) : c'est normal.
