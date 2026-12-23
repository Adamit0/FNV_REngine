# Vérifier le port wgpu 30 sur une RTX 5070 Ti

Deux moteurs Windows x64 non instrumentés prennent chacun deux fois les mêmes vues. Le contrôle compare exactement les pixels et les compteurs. Le rapport reste chez toi.

## Lancer

1. Vérifie la provenance du kit avant toute exécution. Décompresse-le dans un dossier local vide et court, par exemple `D:\Essai privé`, hors du jeu, du profil FalloutNV et de tout espace synchronisé. Évite les jonctions et les liens. Ferme les outils qui modifient le jeu.
2. Ouvre **Windows PowerShell 5.1** dans ce dossier, sans élévation. Respecte la stratégie d’exécution de ton poste. Si elle bloque le script, arrête-toi.
3. Lance la commande suivante puis colle le chemin complet de ton dossier `Data` local quand il te le demande.

```powershell
.\Controle-5070.ps1
```

Pour tout donner en une ligne, adapte le chemin entre apostrophes.

```powershell
.\Controle-5070.ps1 -Data 'D:\Jeux\Fallout New Vegas\Data'
```

Le script lance automatiquement un autotest en mémoire, vérifie `SHA256SUMS.txt` et les en-têtes x64 puis exécute 24 prises hors écran. Le manifeste contrôle les erreurs de copie. Il ne prouve pas la provenance du kit. `-AutoTest` seul teste le calcul, le PNG synthétique et les traces françaises. `-Verifier` seul ajoute les contrôles du kit. Ces deux options ne lancent aucun moteur et ne lisent pas le jeu.

## Lire le bilan

Ouvre le nouveau fichier `Essai-…\Bilan-5070.txt`. Seul ce résumé est utile si tu choisis de le transmettre. A désigne `Reference.exe` (ee67caf) et B `Candidat.exe` (port wgpu 30). Leurs SHA-256 et l’API effectivement annoncée figurent en tête.

- Code 0, les 6 séries sont identiques pour ces vues. Code 3, au moins une série varie ou diffère. Code 1, contrôle incomplet, ne tire pas de conclusion. Le code est disponible dans `$LASTEXITCODE`.
- Les colonnes A1/A2 et B1/B2 comptent les pixels RGB qui varient entre deux lancements du même moteur, sur 230 400. A1/B1 compare les deux premières prises.
- « hors » compte les pixels dont au moins un canal présente deux intervalles sans chevauchement entre les répétitions de A et de B. « >8 », « >32 » et « max » portent sur la plus grande distance entre intervalles par pixel, de 0 à 255. Alpha est compté séparément, toute variation puis intervalles disjoints.
- Une différence stable à compteurs égaux mérite une vérification. Deux répétitions ne suffisent pas pour attribuer une différence au port. L’ordre de dessin naturel peut varier entre lancements. Ne compare que A et B à vue et culling identiques.

## Cadre du test

Trois orientations fixes (17, −6), (77, −12) et (−43, −28) au même point extérieur, chacune avec `culling on` puis `off`, dans l’ordre A1, B1, A2, B2. Rendu natif 640 × 360 sans TAA, interface ni DLC. Désactiver le culling change aussi les niveaux de détail et l’herbe. Ce contrôle ne démontre ni le chemin indirect choisi, ni la présentation en fenêtre, ni les performances. Il teste une seule API (Vulkan ou Dx12) et exige la même carte déclarée à chaque prise.

Pour cette scène extérieure, chaque prise doit confirmer la caméra demandée, neuf cellules de terrain, des modèles et des textures chargés, ainsi que le montage des trois archives graphiques de base (Meshes, Textures et Textures2). La casse du nom peut varier. Les fichiers libres et les autres archives restent autorisés. Une installation incomplète ou réorganisée peut donner un code 1 même si le jeu fonctionne. Le bilan est alors non concluant. Garde ton installation telle quelle. Le contrôle ne vérifie ni chaque texture ni l’intégrité de toutes les ressources.

Le kit ne demande aucune installation et ne transmet rien. Chaque moteur reçoit son propre dossier de travail, profil et répertoire de sauvegardes. Les traces restent en mémoire. Les captures et profils temporaires sont supprimés après lecture. Une interruption brutale peut laisser des fichiers locaux dans `Essai-…`. Le délai du script est de 300 s par prise, ajustable avec `-Delai 600`. Dans B, chaque attente de retour du GPU pour la capture a sa propre limite de 30 s. Le script compare en mémoire les tailles et dates des ESM, ESP, BSA et NAM à la racine de Data. Ce contrôle ne verrouille pas le disque et ne couvre pas les fichiers libres, les caches du pilote ni les opérations de Windows. Utilise des exécutables de confiance.


## Versions à comparer

- A, [base de Pain](https://github.com/PainDe0Mie/FNV_REngine/tree/ee67caf7be3a9f8731e0b0c660cdc51196498574), wgpu 0.19.
- B, [branche de travail](https://github.com/Adamit0/FNV_REngine/tree/2185508790564866ead7f14b4ec2db65971f671e), wgpu 30.0.2.

Ces exécutables de contrôle ne sont pas signés. Ils ont été compilés depuis les deux révisions indiquées avec la même chaîne Rust pour Windows x64 GNU et le même degré d’optimisation pour le moteur. Cette comparaison vise la compatibilité du rendu. Les temps de capture ne prédisent pas les performances de la version de diffusion.

Si la première API graphique ne parvient pas à ouvrir le périphérique, B essaie l’autre API disponible sur une carte compatible. Le rapport doit confirmer la même RTX et la même API finale pour comparer les images dans les mêmes conditions. Indique aussi la version de ton pilote dans ton retour si tu la connais. Un essai sous Wine et Vulkan logiciel a montré des différences minimes entre les deux versions et entre deux exécutions de chacune. La mesure sur ta machine reste à faire.

Les deux versions conservent le FSR 1 existant, éteint pendant ce test. Le port n’ajoute ni ray tracing, ni DLSS, ni nouvelle version de FSR.

## Licence du composant FidelityFX déjà présent

```text
FidelityFX Super Resolution 1.0.2
https://github.com/GPUOpen-Effects/FidelityFX-FSR/tree/a21ffb8f6c13233ba336352bdff293894c706575

FidelityFX Super Resolution Sample

Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files(the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and / or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions :
The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```
