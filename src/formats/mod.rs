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
//! - [`xml`] : description des écrans de l'interface (`menus\*.xml`)

pub mod bink;
pub mod dds;
pub mod esm;
pub mod fnt;
pub mod ini;
pub mod nif;
pub mod xml;

/// Les réglages et les menus peuvent venir de plusieurs éditeurs. Une marque
/// UTF-16 est explicite. Sinon on garde l'UTF-8 valide, même si une traduction
/// ou un commentaire a introduit quelques caractères Windows-1252.
fn decode_text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};
    use std::borrow::Cow;

    if let Some((encoding, skip)) = Encoding::for_bom(bytes)
        && encoding != UTF_8
    {
        return encoding.decode_without_bom_handling(&bytes[skip..]).0;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(text);
    }
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            text.push_str(&WINDOWS_1252.decode_without_bom_handling(chunk.invalid()).0);
        }
    }
    Cow::Owned(text)
}
