# REngine pour Windows x64

Cette branche conserve les fichiers de test du fork Adamit0 à l’écart du code du moteur.

**[Télécharger le ZIP de la préversion](https://raw.githubusercontent.com/Adamit0/FNV_REngine/bd16060b08f27701266b5ed58f5f21fdae1f173d/v0.2.0-inspecteur.1/FNV_REngine-Windows-x64.zip)** · [Guide et résultats](https://github.com/Adamit0/FNV_REngine/releases/tag/v0.2.0-inspecteur.1) · [Sources compilées](https://github.com/Adamit0/FNV_REngine/tree/9e09d3eb7ceb5bea408574010e7771b05e3ee7ef)

Le ZIP contient l’exécutable non signé, la notice, un exemple de rapport et les mentions des dépendances. Décompressez-le, puis glissez le dossier de votre installation sur `fnv_rengine.exe`. Les ressources du jeu restent à fournir par l’utilisateur.

Vous pouvez vérifier le fichier avec `Get-FileHash -Algorithm SHA256 .\fnv_rengine.exe` dans PowerShell. Les [empreintes](v0.2.0-inspecteur.1/SHA256SUMS.txt) couvrent le programme et les deux archives de téléchargement.

## Mesurer l’effet d’un mod

**[Télécharger le comparateur hors ligne](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/outils/Comparateur-REngine.zip)** · [Empreinte SHA-256](outils/SHA256SUMS.txt) · [Code HTML](outils/comparer.html) · [Tests](outils/test_comparateur.py)

Ouvrez `comparer.html`, puis cliquez sur **Voir l’exemple**. Pour tester votre propre configuration, déposez deux rapports HTML ou JSON produits par `audit`, avant et après un changement. Vous pouvez aussi comparer le rapport initial à une simulation exportée. Dépliez une ligne pour voir dans quel ordre le moteur consulte les archives.

Les résultats couvrent les chemins et l’ordre des sources. Une modification du contenu sous un chemin et un nom d’archive identiques reste invisible. Un rapport filtré limite la comparaison aux chemins communs. Les fichiers restent sur votre machine.

![Exemple de deux inventaires fictifs montrant la nouvelle source du fichier cadre.xml](outils/comparaison.png)

Pour reproduire les contrôles avec Python, Playwright et Chromium, téléchargez le [script de test](outils/test_comparateur.py) dans le dossier décompressé. Lancez `python test_comparateur.py --inspecteur exemples/avant.html`. L’option `--grand` accepte un inventaire JSON de plus de 60 chemins pour tester la pagination.
