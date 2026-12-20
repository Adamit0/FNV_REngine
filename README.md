# FNV_REngine

## Nouvelle partie

Le moteur cherche d’abord le dossier `Data` à côté de l’exécutable, puis dans
l’installation Steam habituelle. Pour choisir une autre installation, passez
le dossier du jeu ou son dossier `Data` à `--data`. Sous Windows, vous pouvez aussi
glisser ce dossier sur `fnv_rengine.exe`.

- `cargo run --release` ouvre le menu principal. Choisissez **Nouvelle partie**.
- `cargo run --release -- --skip-intro --radius 2` commence directement chez Doc Mitchell
  et limite le chargement extérieur pour un essai rapide.
- `cargo run --release -- --play` conserve le démarrage libre dans la Mojave.

Pendant la vidéo, **Échap**, **Espace**, **Entrée** ou un **clic gauche** passent l’intro.
La fin normale de la vidéo et l’absence du fichier vidéo mènent au même réveil.

Chez Doc Mitchell, **Espace**, **Entrée** ou un **clic gauche** avancent d’une réplique.
Saisissez votre nom puis validez avec **Entrée**. Un champ vide conserve le nom par défaut.
**Échap** rend immédiatement la main. Après les présentations, vous pouvez explorer la maison.
La suite de la création du personnage et les tests du docteur restent à implémenter.

## Sauvegarder et charger

**Continuer** reprend la partie la plus récente. **Charger** affiche les parties REngine
et New Vegas avec leur miniature, le personnage, le niveau, la durée et le lieu.
Parcourez la liste avec les flèches, les touches Page précédente et Page suivante ou
la molette. Validez avec Entrée ou un clic. Échap ferme la liste.

- **Échap → Sauvegarder la partie** crée un nouveau fichier après le réveil.
- **F5** remplace la sauvegarde rapide REngine. **F9** la recharge immédiatement.
- Le passage d'une porte avec changement de zone actualise la sauvegarde automatique.

Par défaut, le moteur cherche les `.fos` dans `%USERPROFILE%\Documents\My Games\FalloutNV\Saves`.
Les parties natives `.reng` se trouvent dans le sous-dossier `REngine`, y compris
`Rapide.reng` et `Auto.reng`. Utilisez `--save-dir` si vos documents sont redirigés.
Les parties natives gardent la fiche du personnage, la position, la caméra, l'horloge,
l'inventaire, les objets ramassés, les quêtes et l'état de la machine de scripts.
L'aperçu reste lisible sans décompresser la partie.

### Échanger une partie avec Fallout New Vegas

Ouvrez un **FOS** avec **Charger**. Pour revenir au jeu d'origine, l'option
`--export-fos` en ligne de commande crée un nouveau fichier et laisse l'original intact.
Une sauvegarde `.reng` issue d'un import contient aussi le modèle FOS compressé.
Si vous avez commencé dans REngine, indiquez un modèle avec `--fos-template`.
Dans ce cas, les objets du modèle absents du sac REngine sont conservés.

**Compatibilité partielle, format PC v48.** Le moteur transfère la position dans le
Mojave ou un intérieur reconnu du jeu de base, l'orientation, l'heure, les jours écoulés,
le nom, le niveau affiché, le S.P.E.C.I.A.L., le karma, l'XP et les quantités d'objets.
Il lit aussi les étapes et objectifs de quête reconnus. À l'export, les quêtes, scripts,
changements du monde, aptitudes et propriétés de l'équipement restent ceux du modèle.
Les PV et compétences sont recalculés à l'import. Un objet ramassé dans REngine peut
donc encore se trouver dans le monde du jeu d'origine. Les zones de DLC, les extensions
de format inconnues et les fichiers annexes NVSE ne sont pas pris en charge.
Gardez le même ordre de plugins dans New Vegas et conservez votre partie native.

### Exemples PowerShell

```powershell
$saves = "$HOME\Documents\My Games\FalloutNV\Saves"
cargo run --release -- --load "$saves\quicksave.fos" --save-as .\partie.reng
cargo run --release -- --load .\partie.reng --export-fos "$saves\Retour.fos"
cargo run --release -- --load .\autre.reng --fos-template "$saves\autosave.fos" --export-fos "$saves\Copie.fos"
```

Les options `--save-as` et `--export-fos` exécutent d'abord les éventuelles commandes
`--commande`, écrivent dans un fichier neuf puis quittent le moteur. Sans ces options,
`--load` ouvre la partie pour jouer. Pour tester vos propres fichiers sans les modifier,
lancez `cargo test saves::tests::installed_fos_roundtrips -- --ignored`.

## D’où vient une ressource ?

Si une texture reste inchangée après l’installation d’un mod, cherchez son nom
dans la console du jeu (touche `²`) avec `source porte.dds`. La même commande fonctionne aussi dans
le terminal sans ouvrir de fenêtre.

```sh
cargo run --release -- --data "chemin/vers/Data" source "Textures/Atelier/porte.dds"
```

Un chemin exact donne la version que le moteur va lire, puis celles qu’elle masque,
dans l’ordre de priorité. Un fichier libre passe avant les archives. Un fragment de
nom donne jusqu’à douze chemins. La recherche ignore la casse, accepte
les deux types de barres et le préfixe facultatif `Data/`. Elle consulte l’index monté
sans décompresser les fichiers.

### Tester l’effet d’une archive sans la déplacer

```sh
cargo run --release -- --data "chemin/vers/Data" audit rapport.html
cargo run --release -- --data "chemin/vers/Data" audit textures.json "textures/"
```

Ouvrez `rapport.html` hors ligne dans un navigateur. Sélectionnez **En conflit**
pour voir les chemins présents dans plusieurs sources au montage initial. Coupez
une ou plusieurs sources dans le panneau **Sources**. **Remplacées** affiche les
ressources qui changeraient de source et **Absentes** celles qui disparaîtraient.
Le bouton d’export enregistre la simulation pour tous les résultats filtrés.

Le moteur ne modifie aucun fichier de l’installation. Les fichiers libres forment
un groupe unique. Deux versions peuvent avoir le même contenu. L’inventaire décrit
les chemins indexés et la priorité des archives, sans comparer leurs octets ni les
enregistrements ESM et ESP. Un rapport peut révéler les noms des mods installés.

Pour les scripts, `audit` avec une sortie `.json` écrit un inventaire de version 1.
Chaque ligne de `rows` contient le chemin relatif suivi des indices dans `sources`,
par priorité décroissante. Le premier indice désigne la version retenue.
`filtered` indique si un motif a limité le rapport. Choisissez un nouveau nom
à chaque exécution, les deux formats refusent d’écraser un fichier existant.
