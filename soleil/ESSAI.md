# Ombres solaires · essai Vulkan hors moteur

Le test trace des rayons depuis un sol plat vers un soleil oblique. Deux instances du même triangle opaque partagent une seule structure géométrique (BLAS). L’une subit un quart de tour autour de Z. La seconde construction de la scène (TLAS) déplace cette instance, la troisième lui donne un masque nul. Les matrices affines 3 × 4 sont rangées par lignes.

## Reproduction

Ouvrir le sous-dossier `soleil` qui contient le manifeste et le fichier de verrouillage Cargo. Utiliser la chaîne Rust 1.100 et un pilote Vulkan prenant en charge les requêtes de rayons.

Lancer `cargo run --locked --bin soleil` puis `cargo run --locked --bin soleil -- --sans-rayons`. Le second appel sort avant toute création d’adaptateur. Le programme ne lit aucun fichier du jeu. Sans adaptateur Vulkan ou sans la fonction requise, il indique le repli. Seul le message final avec le nombre de rayons confirme une passe complète.

## Résultats sous Mesa 25.0.7, llvmpipe, Linux x64

Sur chaque grille de 64 × 48, les six colonnes comptent les rayons bloqués. Le mode « Premier » arrête le parcours dès le premier obstacle, suffisant pour une ombre binaire. Dans ce mode, deux obstacles superposés autorisent deux identifiants possibles. Le premier plan exige l’obstacle le plus proche.

| Scène | Tous | Masque A | Masque B | Fin à 9 | Début à 9 | Premier |
|---|---:|---:|---:|---:|---:|---:|
| Instances séparées | 256 | 120 | 136 | 120 | 136 | 256 |
| Deuxième déplacée | 177 | 120 | 136 | 120 | 136 | 177 |
| Deuxième masquée | 120 | 120 | 0 | 120 | 0 | 120 |

**55 296 rayons contrôlés, aucune divergence.** Le calcul de référence projette le point du sol au niveau de chaque triangle et vérifie ses trois demi-plans. Les distances attendues sont 6,5 et 13. L’écart maximal lu sur cet adaptateur est nul, avec une tolérance de 0,0001. Le programme efface le tampon entre les passes et contrôle aussi le numéro de rayon, l'identifiant fourni par l’application et l’index d’instance. Le chemin de lecture synchronisé sert uniquement à la validation.

## Limites pour une intégration

- Le pilote est logiciel. Les performances sur RTX restent à mesurer.
- Le test ne couvre ni l’alpha des feuilles, ni les corps déformés, ni l’auto-ombrage. Pour une première intégration, limiter les requêtes aux objets opaques fixes et garder les autres ombres sur le chemin classique.
- L’API wgpu reste expérimentale. Demander `EXPERIMENTAL_RAY_QUERY` si l’option est activée et la carte compatible. Le test utilise `using_acceleration_structure_values(adapter.limits())`. Le préréglage `using_minimum_supported_acceleration_structure_values()` réclame davantage de primitives par BLAS que les 16 777 215 annoncées par cet adaptateur.
- La BLAS reste inchangée. La TLAS est reconstruite. Ce test ne démontre aucune mise à jour incrémentale.
