# REngine · Essais Vulkan

Ces trois essais Rust vérifient la compatibilité du rendu avant toute intégration dans le moteur. Ils génèrent leurs propres triangles, couleurs, profondeurs et mouvements. Aucun jeu, fichier de texture ni SDK NVIDIA n’est nécessaire.

| Essai | Contrôle | Résultat sur le pilote logiciel Mesa |
|---|---|---|
| [Ombres](soleil/ESSAI.md) | Deux instances d’un triangle, déplacement, portée et masquage | 55 296 requêtes comparées à une projection calculée sur CPU, aucun désaccord |
| [FSR 3.1.4](fsr/ESSAI.md) | Stabilité, fidélité, profondeur, mouvement et remise à zéro | 418 images HDR, 4 280 320 couples profondeur et mouvement contrôlés |
| [Périphérique commun](fsr/ensemble.rs) | Une seule file Vulkan, compression BC activée, ombres puis reconstruction puis ombres | Deux séries identiques de 55 296 rayons autour de 76 images FSR |

Le traitement FSR reconstruit l’image à afficher. L’option **Local x2** du moteur améliore les textures des objets avant le rendu. Ces essais ne changent ni cette option ni le moteur. Il n’y a pas de génération d’images intermédiaires.

## Essai rapide sur le PC de jeu

Utiliser une copie séparée de cette branche et lancer les commandes depuis sa racine. Rust 1.100 et un pilote Vulkan récent sont recommandés. Cargo récupère ses dépendances au premier lancement.

```sh
cargo run --locked --manifest-path soleil/Cargo.toml --bin soleil
cargo run --locked --manifest-path soleil/Cargo.toml --bin soleil -- --sans-rayons
```

Le premier lancement doit se terminer par `55296 rayons vérifiés` si les requêtes de rayons sont disponibles. Le deuxième s’arrête avant de demander un périphérique. Un message de repli indique que l’essai a été ignoré. Pour un retour, le modèle de carte, la version du pilote et le bilan final suffisent.

## Préparer le port FSR une seule fois

Les sources du port WGSL [sp-fidelity 0.3.8](https://crates.io/crates/sp-fidelity/0.3.8) sont à récupérer séparément. La petite correction locale [naga30.patch](fsr/naga30.patch) évite un échec du compilateur de shaders Naga sur un pointeur vers un champ. Elle s’applique uniquement à cette copie du port non officiel, sous [licence MIT](fsr/LICENCE-FidelityFX.txt).

Depuis la racine, sur une copie neuve avec Git et tar disponibles, les commandes suivantes préparent le dossier `fsr/port`. Vérifier que le dossier est encore absent avant de commencer.

### Windows · PowerShell

```powershell
$url = 'https://static.crates.io/crates/sp-fidelity/sp-fidelity-0.3.8.crate'
$hash = '84c4e64f76caff8e13fd1449f7fd9632d05414bbd32d8a85f1775ee1d160c284'
if ((Test-Path fsr/port) -or (Test-Path fsr/port.crate)) { throw 'Utiliser un dossier neuf.' }
Invoke-WebRequest -Uri $url -OutFile fsr/port.crate
if ((Get-FileHash fsr/port.crate -Algorithm SHA256).Hash -ne $hash) { throw 'Archive inattendue.' }
New-Item -ItemType Directory -Path fsr/port
tar -xzf fsr/port.crate --strip-components 1 -C fsr/port
if ($LASTEXITCODE -ne 0) { throw 'Extraction impossible.' }
git apply --check --directory=fsr/port fsr/naga30.patch
if ($LASTEXITCODE -ne 0) { throw 'Version du port inattendue.' }
git apply --directory=fsr/port fsr/naga30.patch
```

### Linux · shell

```sh
(
    set -eu
    test ! -e fsr/port
    test ! -e fsr/port.crate
    curl --fail -L https://static.crates.io/crates/sp-fidelity/sp-fidelity-0.3.8.crate -o fsr/port.crate
    echo '84c4e64f76caff8e13fd1449f7fd9632d05414bbd32d8a85f1775ee1d160c284  fsr/port.crate' | sha256sum --check
    mkdir fsr/port
    tar -xzf fsr/port.crate --strip-components 1 -C fsr/port
    git apply --check --directory=fsr/port fsr/naga30.patch
    git apply --directory=fsr/port fsr/naga30.patch
)
```

## Reproduire les deux autres essais

```sh
cargo run --locked --manifest-path fsr/Cargo.toml --bin fsr_sequence -- auto banc
cargo run --locked --manifest-path fsr/Cargo.toml --bin ensemble
```

Les deux manifestes verrouillent wgpu et Naga en version 30.0.2. Dans l’essai commun, les requêtes de rayons utilisent une fonction expérimentale. Le repli du programme de test évite de demander une fonction absente. En cas de repli, on peut encore exécuter les essais individuels si la carte prend en charge une seule des deux techniques.

## Ce que les résultats permettent de conclure

Les calculs ont été vérifiés sous Linux sur Vulkan logiciel Mesa llvmpipe. Le banc relit les résultats sur CPU. Ces transferts synchrones servent aux vérifications et ne permettent aucune estimation des performances en jeu.

Sur les cinq fréquences étudiées, FSR réduit les variations entre images. Sans accentuation, son erreur spatiale dépasse légèrement celle du bilinéaire. Avec RCAS à 0,25, elle est inférieure sur les trois fréquences intermédiaires. Voir [les mesures](fsr/resultats.csv) et [le protocole](fsr/ESSAI.md).

Les corps animés, l’alpha du feuillage, l’auto-ombrage et la comparaison au rendu temporel du moteur demandent encore des essais en situation. Le DLSS n’a pas été exécuté. Aucun résultat sur carte physique n’est présumé.
