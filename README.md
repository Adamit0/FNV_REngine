# REngine pour Windows x64

**[Télécharger le kit Windows x64](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/v0.2.0-inspecteur.4/FNV_REngine-Windows-x64.zip)** · [Démo sans installation](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/v0.2.0-inspecteur.4/REngine-Plugins-Demo.zip) · [Tests et mesures](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/v0.2.0-inspecteur.4/FNV_REngine-Tests.zip) · [Empreintes SHA-256](v0.2.0-inspecteur.4/SHA256SUMS.txt) · [Sources compilées](https://github.com/Adamit0/FNV_REngine/tree/c5f91f77148e328d49160556936d7d94733d3b03)

La quatrième préversion du fork Adamit0 ajoute l’analyse des plugins ESM et ESP et la comparaison avec les sauvegardes FOS v48. Elle reprend les changements FaceGen de PainDe0Mie, l’inspecteur de ressources et le comparateur de fichiers. Les [préversions précédentes](https://github.com/Adamit0/FNV_REngine/releases) restent disponibles.

Décompressez le kit dans un dossier à part. Faites glisser votre propre dossier Data sur `fnv_rengine.exe` pour lancer le moteur. Le programme est non signé et testé sous Wine. Le rendu nécessite Vulkan ou DirectX 12. Le kit inclut une notice et les licences des dépendances. Aucune ressource du jeu n’est fournie.

Vérifiez le téléchargement dans PowerShell avec `Get-FileHash -Algorithm SHA256 .\FNV_REngine-Windows-x64.zip`, puis comparez le résultat à la ligne correspondante du fichier d’empreintes.

## Prévoir les effets du retrait d’un plugin

1. Décompressez la [démo autonome](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/v0.2.0-inspecteur.4/REngine-Plugins-Demo.zip) et ouvrez `plugins-demo.html` dans un navigateur récent. Choisissez **Lumières.esp** dans **Tous les plugins**. Sa fiche prévoit neuf changements et le blocage de son correctif dépendant.
2. Cliquez sur **Simuler le retrait**, revenez à **Tous les plugins**, puis filtrez par **Écarts**. Ouvrez un objet pour voir quelle version l’emporte. Les exemples sont fictifs et fonctionnent hors ligne.
3. Pour votre profil, glissez votre dossier Data sur `Plugins.cmd` dans le kit Windows. Ouvrez le rapport généré. Vous pouvez importer une sélection, définir une référence et essayer un autre ordre sans toucher aux fichiers.
4. Dans le rapport de votre installation, **Vérifier une sauvegarde** compare les noms et l’ordre des plugins d’un fichier New Vegas PC v48. En cas de fichier manquant, le diagnostic l’indique sans appliquer une liste incomplète.

Le [guide de l’inspecteur](https://github.com/Adamit0/FNV_REngine/blob/c5f91f77148e328d49160556936d7d94733d3b03/outils/PLUGINS.md) décrit le calcul, les exports et les limites. Les en-têtes indiquent une priorité estimée. Un remplacement peut être intentionnel. Un accord des noms et de l’ordre ne garantit pas la compatibilité d’une partie.

![Aperçu du retrait de Lumières.esp avec neuf écarts et un autre plugin bloqué](v0.2.0-inspecteur.4/retrait.png)

## Mesurer l’effet d’un mod sur les ressources

**[Télécharger le comparateur et ses exemples](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/outils/Comparateur-REngine.zip)** · [Empreinte SHA-256](outils/SHA256SUMS.txt) · [Code HTML](outils/comparer.html) · [Tests](outils/test_comparateur.py)

1. Ouvrez `comparer.html`, puis cliquez sur **Voir l’exemple**. Sélectionnez **Modifiés sur place** pour voir comment le comparateur retrouve deux versions de taille identique sous le même nom.
2. Pour essayer votre configuration, faites glisser Data sur `Inventaire.cmd` avant et après la modification. Déposez les deux rapports HTML dans le comparateur. Il distingue les changements de contenu, de priorité et de versions masquées.
3. Pour simuler la désactivation d’une archive, ouvrez un inventaire, décochez une source et exportez la simulation. Comparez le JSON au rapport initial. Les fichiers du disque restent en place.

La comparaison du contenu demande des empreintes dans les deux rapports. `Inventaire.cmd` active l’option `--contenu` de la commande `audit`. Les simulations et les rapports filtrés ou incomplets limitent l’analyse aux chemins communs. Les calculs ont lieu sur votre machine.

![Le comparateur trouve deux fichiers bouton.xml de 43 octets avec des empreintes différentes](outils/comparaison.png)

## Vérifier un transfert de Data

Attendez la fin des écritures, puis déposez Data sur le même raccourci sur chaque ordinateur. Comparez les deux rapports JSON dans `comparer.html`. Les rapports contiennent les chemins relatifs, les tailles et les empreintes. Vérifiez les noms avant de partager ces rapports.

- `Controle-copie.cmd` lit les BSA, ESM, ESP et NAM à la racine.
- `Controle-complet.cmd` vérifie tous les fichiers ordinaires de Data, sous-dossiers compris. Il ignore les liens symboliques et les jonctions.

Le comparateur refuse de mélanger ces deux périmètres. Si la copie de départ est incomplète, une reproduction identique peut présenter le même défaut.

Pour rejouer les contrôles avec Python, Playwright et Chromium, décompressez le kit du comparateur et lancez `python test_comparateur.py comparer.html --inspecteur exemples/avant.html --transfert exemples/copie`.

## Vérifier les sauvegardes sans toucher à une partie personnelle

**[Télécharger le test FOS v48](https://raw.githubusercontent.com/Adamit0/FNV_REngine/refs/heads/downloads/windows-x64/outils/sauvegardes/REngine-Tests-FOS.zip)** · [Code du test](outils/sauvegardes/controle_echanges.py) · [Empreinte SHA-256](outils/sauvegardes/SHA256SUMS.txt)

Décompressez les trois scripts dans un même dossier. Lancez `python .\controle_echanges.py .\fnv_rengine.exe` en adaptant le chemin du programme. Le test utilise Python 3.10 ou plus récent, un affichage et un pilote Vulkan ou DX12. Il crée une sauvegarde fictive, neuf cellules et 65 types d’objets dans un dossier temporaire.

Les 14 contrôles couvrent deux allers-retours entre FOS et REngine, les refus d’écrasement, le passage de 65 à 63 piles et la conservation des objets propres à un modèle FOS. Les trois essais ont réussi sur Linux, avec le programme Windows sous Wine et en alternant les deux compilations. La compatibilité avec une sauvegarde personnelle ou le jeu d’origine reste à vérifier.
