# REngine pour Windows x64

Cette branche conserve les fichiers de test du fork Adamit0 à l’écart du code du moteur.

**[Télécharger la préversion Windows x64](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/v0.2.0-inspecteur.2/FNV_REngine-Windows-x64.zip)** · [Tests et mesures](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/v0.2.0-inspecteur.2/FNV_REngine-Tests.zip) · [Sources compilées](https://github.com/Adamit0/FNV_REngine/tree/063a1fea8c59b08a1b7491c489332fb369d8b8eb)

La deuxième préversion corrige la lecture des espaces après la barre oblique dans la console. Le ZIP contient l’exécutable non signé, la notice, un exemple de rapport, le comparateur et les mentions des dépendances. Décompressez-le, puis glissez le dossier de votre installation sur `fnv_rengine.exe`. Les ressources du jeu restent à fournir par l’utilisateur.

Vous pouvez vérifier le fichier avec `Get-FileHash -Algorithm SHA256 .\fnv_rengine.exe` dans PowerShell. Les [empreintes](v0.2.0-inspecteur.2/SHA256SUMS.txt) couvrent le programme et les deux archives de téléchargement. La [première préversion](https://github.com/Adamit0/FNV_REngine/releases/tag/v0.2.0-inspecteur.1) reste disponible.

## Mesurer l’effet d’un mod

**[Télécharger le comparateur hors ligne](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/outils/Comparateur-REngine.zip)** · [Empreinte SHA-256](outils/SHA256SUMS.txt) · [Code HTML](outils/comparer.html) · [Tests](outils/test_comparateur.py)

Ouvrez `comparer.html`, puis cliquez sur **Voir l’exemple**. Pour tester votre propre configuration, déposez deux rapports HTML ou JSON produits par `audit`, avant et après un changement. Vous pouvez aussi comparer le rapport initial à une simulation exportée. Dépliez une ligne pour voir dans quel ordre le moteur consulte les archives.

Les résultats couvrent les chemins et l’ordre des sources. Une modification du contenu sous un chemin et un nom d’archive identiques reste invisible. Un rapport filtré limite la comparaison aux chemins communs. Les fichiers restent sur votre machine.

![Exemple de deux inventaires fictifs montrant la nouvelle source du fichier cadre.xml](outils/comparaison.png)

Pour reproduire les contrôles avec Python, Playwright et Chromium, téléchargez le [script de test](outils/test_comparateur.py) dans le dossier décompressé. Lancez `python test_comparateur.py --inspecteur exemples/avant.html`. L’option `--grand` accepte un inventaire JSON de plus de 60 chemins pour tester la pagination.

## Vérifier les sauvegardes sans toucher à une partie personnelle

**[Télécharger le test FOS v48](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/outils/sauvegardes/REngine-Tests-FOS.zip)** · [Code du test](outils/sauvegardes/controle_echanges.py) · [Empreinte SHA-256](outils/sauvegardes/SHA256SUMS.txt)

Décompressez les trois scripts dans un même dossier. Lancez `python .\controle_echanges.py .\fnv_rengine.exe` en adaptant le chemin du programme. Le test utilise Python 3.10 ou plus récent, un affichage et un pilote Vulkan ou DX12. Il crée une sauvegarde fictive, neuf cellules et 65 types d’objets dans un dossier temporaire.

Les 14 contrôles couvrent deux allers-retours entre FOS et REngine, les refus d’écrasement, le passage de 65 à 63 piles et la conservation des objets propres à un modèle FOS. Les trois essais ont réussi sur Linux, avec le programme Windows sous Wine et en alternant les deux compilations. La compatibilité avec une sauvegarde personnelle ou le jeu d’origine reste à vérifier.
