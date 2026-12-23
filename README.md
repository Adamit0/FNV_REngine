# REngine · Contrôle du rendu sur RTX 5070 Ti

Ce kit vérifie le passage de [wgpu 0.19, moteur de départ](https://github.com/PainDe0Mie/FNV_REngine/tree/ee67caf7be3a9f8731e0b0c660cdc51196498574) à [wgpu 30.0.2, port isolé](https://github.com/Adamit0/FNV_REngine/tree/2185508790564866ead7f14b4ec2db65971f671e). Il s'adresse aux personnes équipées d'une RTX 5070 Ti sous Windows x64, avec une installation locale de Fallout New Vegas. Il n'active aucun nouvel effet graphique.

**[Télécharger le kit x64](https://raw.githubusercontent.com/Adamit0/FNV_REngine/test/controle-rtx-5070/REngine-Controle-RTX-5070-Ti.zip)** · [Guide complet](GUIDE.md) · [Lire le script](Controle-5070.ps1) · [SHA-256](SHA256SUMS.txt)

1. Vérifie la provenance de cette préversion non signée. Extrais le ZIP dans un dossier local vide et accessible en écriture, en dehors du jeu et des dossiers synchronisés.
2. Dans ce dossier, ouvre Windows PowerShell 5.1 avec un compte ordinaire. Lance `.\Controle-5070.ps1` si la stratégie de ton poste l'autorise. Indique le chemin complet de ton dossier **Data**.
3. Consulte **Bilan-5070.txt** dans le nouveau dossier d'essai. Si tu souhaites faire un retour, partage uniquement ce résumé et la version du pilote. Garde les fichiers du jeu et les captures sur ton PC.

Le contrôle prend 24 images hors écran à 640 × 360. Les deux moteurs reprennent trois angles, avec et sans élimination hors champ, deux fois chacun. Un résultat qui varie d'un lancement à l'autre demande une vérification. Si les deux moteurs utilisent des API finales différentes, si une archive attendue manque ou si la caméra ne correspond pas, le bilan reste incomplet.

Les deux exécutables de contrôle ont été essayés sous Wine avec Vulkan logiciel. Les fonctions indépendantes de l'interface Windows ont été exercées sous PowerShell 7. L'essai complet sous Windows PowerShell 5.1 sur RTX 5070 Ti reste à réaliser. Ce contrôle porte sur le rendu de ces vues. Il ne mesure ni la fluidité du jeu ni les performances du ×2.
