# FNV_REngine

## Nouvelle partie

Le moteur lit les données de Fallout New Vegas depuis l’installation Steam locale.
Pour une autre installation, indiquez le dossier `Data` avec `--data`.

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
