//! Lecteurs des formats de fichiers de Fallout New Vegas.
//!
//! Ces modules ne dépendent ni de wgpu ni de winit : ils transforment des octets en structures
//! de données neutres. C'est ce qui permet de les tester sans GPU (`cargo test`) et de les
//! réutiliser depuis des outils en ligne de commande.
//!
//! - [`nif`] : maillages et matériaux (Gamebryo 20.2.0.7)
//! - [`esm`] : contenu du monde (records TES4 : objets, références, terrain, textes)
//! - [`bink`] : vidéos (la cinématique d'ouverture)
//! - [`dds`] : en-têtes de textures compressées
//! - [`fnt`] : polices bitmap de l'interface
//! - [`ini`] : réglages du moteur d'origine (`Fallout_default.ini`)
//! - [`lip`] : mouvements du visage au fil d'une réplique
//! - [`spt`] : recettes de croissance des arbres SpeedTree
//! - [`tri`] : formes du visage pour les expressions FaceGen
//! - [`xml`] : description des écrans de l'interface (`menus\*.xml`)

pub mod bink;
pub mod dds;
pub mod esm;
pub mod fnt;
pub mod ini;
pub mod lip;
pub mod nif;
pub mod spt;
pub mod tri;
pub mod xml;
