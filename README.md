# FNV_REngine

## Comparer les plugins et vérifier une sauvegarde

`cargo run --release -- --data "D:\Jeux\FalloutNV\Data" plugins plugins.html`
crée un [rapport interactif hors ligne](outils/PLUGINS.md). Ouvrez-le pour
prévoir les effets du retrait d’un mod, comparer deux ordres ou retrouver les
plugins manquants d’une sauvegarde FOS v48. La simulation laisse le profil intact.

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

Les fichiers libres forment un groupe unique. L’inventaire rapide consulte
l’index. Il suffit pour comprendre la priorité des sources. Pour savoir si
deux versions ont les mêmes octets, ajoutez `--contenu` à la commande.

### Comparer deux états de l’installation

Sous Windows, placez les trois raccourcis à côté de `fnv_rengine.exe`,
dans un dossier séparé du jeu. Glissez le dossier `Data` sur le raccourci voulu.

| Raccourci | Fichiers traités | Résultat |
|---|---|---|
| [Inventaire.cmd](outils/Inventaire.cmd) | Ressources du moteur, versions masquées incluses | `ressources-*.html` |
| [Controle-copie.cmd](outils/Controle-copie.cmd) | BSA, ESM, ESP et NAM à la racine | `copie-*.json` |
| [Controle-complet.cmd](outils/Controle-complet.cmd) | Tous les fichiers ordinaires de Data et de ses sous-dossiers | `dossier-*.json` |

Chaque rapport reçoit un nouveau nom dans le dossier de l’exécutable.
Les commandes équivalentes sont disponibles sur toutes les plateformes.

```sh
cargo run --release -- --data "chemin/vers/Data" audit avant.html --contenu
# Après la mise à jour du mod, une fois les copies terminées
cargo run --release -- --data "chemin/vers/Data" audit apres.html --contenu
```

Avec `--contenu`, chaque version est lue, même masquée. Cette opération peut
prendre plusieurs minutes. Pour cibler un seul dossier, précisez le même motif
dans les deux commandes. Ne modifiez pas les archives pendant la lecture.
Conservez les rapports en dehors de `Data` afin de ne pas les indexer à leur tour.
Ils contiennent les noms des fichiers et des mods, sans les données du jeu.
Les enregistrements ESM et ESP sont hors du périmètre de cet inventaire.

Ouvrez [outils/comparer.html](outils/comparer.html) dans un navigateur depuis
votre copie locale. Pour un premier essai sans installation, cliquez sur
**Voir l’exemple**. Déposez ensuite vos deux inventaires dans les cases
**Avant** et **Après**. Le comparateur traite les fichiers localement.
Il accepte les rapports HTML et JSON, ainsi que la simulation exportée
depuis un rapport. Si l’un des rapports est partiel, seuls les chemins
communs sont comparés. Un chemin omis ne prouve pas qu’il a disparu.

Dans **Modifiés sur place**, le chemin et la source retenue restent identiques.
**Source modifiée** peut inclure des copies identiques. Le filtre **Contenu
différent** retrouve les changements d’octets dans les deux catégories.
Chaque chemin ne compte qu’une fois. Les résultats et les empreintes sont
exportables en JSON. Si un des inventaires a été créé sans `--contenu`,
la comparaison se limite aux chemins et aux sources.

Dans le rapport, **Copies identiques** sélectionne les chemins dont toutes les
versions ont été lues et ont la même empreinte.
**Remplacement identique** permet de vérifier une désactivation sans incidence
sur les octets chargés. **Version illisible** retrouve les erreurs, y compris
dans une archive masquée. Aucune source n’est déplacée par la simulation.

Pour les scripts, `audit` avec une sortie `.json` écrit un inventaire de version 1.
Chaque ligne de `rows` contient le chemin relatif suivi des indices dans `sources`,
par priorité décroissante. Le premier indice désigne la version retenue.
`filtered` indique si un motif a limité le rapport. Choisissez un nouveau nom
à chaque exécution, les deux formats refusent d’écraser un fichier existant.

Le tableau facultatif `sha256` suit exactement les lignes de `rows`. La case
`sha256[i][j]` correspond à `rows[i][j+1]` et donne la paire
`[taille en octets, SHA-256 hexadécimal]` après décompression ou `null` si la
lecture a échoué. Une simulation exportée contient seulement la case de la
source sélectionnée et une liste vide si le chemin disparaît. Les archives
ignorées au montage figurent dans `unavailable`, le nombre d’erreurs de parcours
de l’installation dans `scanErrors`. Ces deux champs sont omis en l’absence
d’erreur.

### Contrôler la copie d’un dossier Data

Pour savoir si les archives ont été transférées en entier, produisez une
empreinte des fichiers physiques sur chaque ordinateur, une fois la copie
terminée. Choisissez des noms distincts pour les deux relevés.

```sh
cargo run --release -- --data "chemin/vers/Data" empreintes depart.json
cargo run --release -- --data "chemin/vers/Copie/Data" empreintes arrivee.json
```

Déposez les deux JSON dans [le comparateur](outils/comparer.html). Chaque
fichier BSA, ESM, ESP ou NAM à la racine est comparé par **nom exact**, taille
et SHA-256. Les sous-dossiers et les liens symboliques sont exclus. La lecture
est séquentielle, sans extraction. Même un fichier tronqué peut être mesuré.
Un résultat identique confirme que les deux copies correspondent, sans
garantir que le fichier d’origine fonctionne dans le jeu.

Pour inclure les musiques, les vidéos, les shaders et les fichiers libres,
utilisez le mode complet **sur les deux ordinateurs**.

```sh
cargo run --release -- --data "chemin/vers/Data" empreintes complet-avant.json --complet
cargo run --release -- --data "chemin/vers/Copie/Data" empreintes complet-apres.json --complet
```

Le mode complet demande au moins un fichier BSA, ESM, ESP ou NAM à la racine
et une sortie hors de Data. Il ignore les liens symboliques et les jonctions
de dossiers Windows. Il relève aussi les fichiers sans rapport avec le jeu si
vous les avez placés dans Data. Vérifiez les chemins avant de partager le JSON.

Une seconde lecture des noms, des tailles et des dates de modification
disponibles signale les changements détectés pendant le calcul. Laissez la copie
se terminer avant de lancer la commande. Le contrôle ne verrouille pas le dossier.

Le format `scope: "files"` contient une liste `files` de triplets
`[nom, taille, empreinte]`. Le format `scope: "tree"` utilise le chemin relatif
avec le séparateur `/`. Le comparateur refuse de mélanger ces deux périmètres.
Les rapports d’archives et de ressources sont
distincts. Une recompression peut modifier la BSA tout en laissant son contenu
décompressé inchangé. Les rapports restent locaux et révèlent les noms des
fichiers. Gardez les données du jeu hors du dépôt.

Le test facultatif du comparateur nécessite Python, Playwright et Chromium.
Lancez `python outils/test_comparateur.py` pour tester l’exemple, les exports,
les formats incomplets et les dispositions mobile et bureau.
