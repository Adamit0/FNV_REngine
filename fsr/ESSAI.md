# FSR 3.1.4 · validation temporelle hors moteur

Cet essai rend des motifs de synthèse en Vulkan, exécute le port WGSL de FSR 3.1.4 et relit les textures produites. Chaque entrée correspond à une sortie. La génération d’images est désactivée. Le programme ne charge aucune donnée du jeu.

## Reproduire

Préparer la dépendance et appliquer la correction depuis la racine du dépôt en suivant le [guide commun](../README.md). Lancer ensuite les commandes suivantes depuis le sous-dossier `fsr`.

```sh
cargo run --locked --bin fsr_sequence
cargo run --locked --bin fsr_sequence -- auto banc
cargo run --locked --bin fsr_sequence -- core
```

La première commande Cargo sélectionne le chemin disponible. La deuxième compare cinq fréquences avec et sans accentuation RCAS à 0,25. Elle termine par un témoin qui réinitialise le filtre à chaque vue. La troisième vérifie les formats de base. Les autres sélections possibles sont `formats`, `sansgroupe` et `fp16`. Le bilan des vues relues confirme l’exécution. Un message de repli indique qu’aucune mesure n’a été faite.

Le correctif concerne le port non officiel [sp-fidelity](https://github.com/stevepryde/sp-fidelity) sous licence MIT, reproduite dans `LICENCE-FidelityFX.txt`. Avec Naga 30.0.2, la génération du SPIR-V pour la passe d’accumulation échouait sur un pointeur vers un champ de structure. Le correctif passe une variable locale aux deux fonctions, puis recopie le résultat dans le champ. Les calculs du filtre restent les mêmes.

## Protocole

- Grille 128 × 80, affichage 192 × 120, 18 phases de décalage sous-pixel. Les 18 premières vues stabilisent la scène. Sur les 18 suivantes, un rectangle HDR avance de 2 pixels en X et de 0,75 en Y par vue d’entrée.
- Le premier changement de scène remplace la mire par une teinte unie. Le deuxième rétablit la première vue, avec le décalage initial. Chaque changement réinitialise l’historique.
- Le processeur vérifie la profondeur la plus proche dans chaque voisinage de 3 × 3, le signe et les deux composantes du mouvement associé, la finitude des quatre canaux et l’alpha. Il mesure la position du rectangle, son masque et le fond à plus de deux pixels d’entrée de ses bords. Il vérifie les deux coupures.
- Sur la bande sinusoïdale immobile, le canal vert est connu analytiquement. Le témoin bilinéaire compense le même décalage de chaque vue. L’erreur spatiale est la moyenne de 18 racines de l’erreur quadratique moyenne. La variation temporelle est la racine de la moyenne des écarts au carré entre vues successives, pour 18 transitions. Des valeurs faibles sont préférables. Un filtre qui floute peut réduire la variation temporelle, d’où la présence des deux mesures.

## Mesures sur Mesa 25.0.7, llvmpipe, Vulkan, Linux x64

Le banc comporte 11 séquences de 38 vues, soit 418 sorties HDR. Les 4 280 320 profondeurs du voisin le plus proche et autant de couples de mouvement ont passé les contrôles. La tolérance en profondeur est de 0,000001 et celle des composantes de mouvement vaut 0,00001. Le retour à la première scène reproduit ses valeurs HDR sans écart mesuré après chaque remise à zéro.

| Fréquence en rad/px | Traitement | Erreur spatiale | Bilinéaire | Variation temporelle | Bilinéaire |
|---:|---|---:|---:|---:|---:|
| 0,72 | FSR | 0,006778 | 0,005627 | 0,000580 | 0,003844 |
| 1,23 | FSR | 0,016430 | 0,016035 | 0,000907 | 0,011582 |
| 1,81 | FSR | 0,033669 | 0,033459 | 0,001336 | 0,026267 |
| 2,42 | FSR | 0,058479 | 0,056421 | 0,002224 | 0,048651 |
| 2,94 | FSR | 0,088266 | 0,078552 | 0,003897 | 0,072866 |
| 0,72 | FSR + RCAS | 0,006122 | 0,005627 | 0,000719 | 0,003844 |
| 1,23 | FSR + RCAS | 0,013034 | 0,016035 | 0,001083 | 0,011582 |
| 1,81 | FSR + RCAS | 0,027513 | 0,033459 | 0,001551 | 0,026267 |
| 2,42 | FSR + RCAS | 0,051063 | 0,056421 | 0,002530 | 0,048651 |
| 2,94 | FSR + RCAS | 0,082348 | 0,078552 | 0,004510 | 0,072866 |
| 1,81 | FSR réinitialisé | 0,037277 | 0,033459 | 0,021232 | 0,026267 |

Sur ces cinq fréquences, la variation entre images est plus faible avec FSR. Sans accentuation, l’erreur spatiale dépasse celle du témoin aux cinq fréquences. Avec RCAS à 0,25, elle diminue aux trois fréquences centrales et reste supérieure aux deux extrémités. Cette observation concerne uniquement la mire testée.

À 1,81 rad/px, la position du centre s’écarte au maximum de 0,625 pixel avec l’historique actif, contre 1,398 pixel si on réinitialise à chaque vue. Le masque du rectangle, déterminé au seuil rouge de 0,85, diffère du modèle sur 114 des 23 040 pixels au pire avec l’historique, et 177 dans ce dernier témoin. Les mesures du fond et des coupures figurent dans `resultats.csv`.

Le manifeste verrouille wgpu et Naga 30.0.2. La même série avec Naga 30.0.1 présente les mêmes mesures à la précision indiquée. Le chemin Core reproduit aussi, sur ce pilote, la séquence normale à 1,81 rad/px.

## Points de raccord à REngine

- Conserver l’option désactivée par défaut. Vérifier `ffx::features_for` et les six textures de stockage par étage avant de demander le périphérique. Garder le rendu habituel si le pilote refuse la configuration.
- Le chargement de la zone transfère `Renderer` à un autre fil. Le contexte du port repose sur `Rc<RefCell<_>>`. Le garder dans la boucle de la fenêtre, le prêter au rendu pendant la partie et l’invalider si le périphérique change.
- Sous wgpu 30, `TextureView::texture()` donne la texture d’une vue. Cet essai lit directement les trois formats du moteur après une passe de dessin, avec `Rgba16Float` pour la couleur HDR, `Depth32Float` pour la profondeur normale non inversée et `Rg16Float` pour les mouvements. Le dessin et les calculs partagent le même encodeur.
- Fournir les mouvements complets à la résolution de la scène. Dans `temporal.wgsl`, la cible des objets seuls est effacée à 16 et le seuil de validité est 8. Réutiliser `travel(coord, size)` pour le décor, le ciel, le vent et les objets. Traiter les pixels sans projection antérieure avec un masque réactif. Le FSR dilate lui-même les vecteurs en fonction de la profondeur.
- Les mouvements de REngine sont exprimés en UV actuels moins UV précédents, sans le décalage de caméra. La convention de l’essai utilise `motion_vector_scale = (−largeur, −hauteur)`. Le décalage de la projection en coordonnées normalisées vaut `(2 × jx / largeur, −2 × jy / hauteur)`. Le FSR reçoit `(jx, jy)` en pixels de la scène. La conversion des unités de jeu en mètres vaut `1 / 69,99`.
- Partir de la composition HDR avant le cumul temporel existant. La sortie remplace ce cumul et l’agrandissement spatial. Préserver le développement des couleurs et l’interface à la résolution finale. Réinitialiser l’historique aux coupures, aux changements de taille et après le chargement. Les vignettes et captures ponctuelles doivent garder un historique distinct.
- L’interface du port prend l’encodeur par valeur. Le récupérer par `ffx_take_command_list_wgpu`, même si un travail échoue, et contrôler le résultat du dispatch et `take_job_error()`. Les lectures synchrones de cet essai servent à la validation et seraient trop coûteuses dans la boucle de jeu.

## Limites

Le pilote est logiciel. Le contrôle couvre des motifs de synthèse avec profondeur et déplacements connus. Les effets de fumée, la transparence, les déformations, les changements d’échelle, les performances sur une carte physique et la comparaison au rendu temporel existant restent à mesurer. Le FSR reconstruit l’image affichée. Le filtre local ×2 des textures agit à une autre étape.
