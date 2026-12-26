//! Sauvegardes REngine et passerelle vers les fichiers FOS de New Vegas.
mod browser;
mod fos;

use crate::game::talk::MessageView;
use crate::{App, Character, Command, EsmContents, Mode, Screen, script, ui};
use crate::game::chargen::{Choice, Chooser};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use image::RgbImage;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, String>;
const MAGIC: &[u8; 8] = b"RENGSV01";
const MAX_FILE: usize = 128 * 1024 * 1024;
const MAX_STATE: usize = 32 * 1024 * 1024;
const THUMB: (u32, u32) = (384, 216);
const QUICK: &str = "Rapide.reng";
const AUTO: &str = "Auto.reng";

/// Une question de script en attente. Seul le bouton validé doit alimenter
/// GetButtonPressed. Charger la partie ne vaut pas réponse.
#[derive(Serialize, Deserialize)]
struct QuestionSave {
    owner: u32,
    message: u32,
    selected: usize,
    page: usize,
}

impl QuestionSave {
    fn capture((owner, view): &(u32, MessageView)) -> Self {
        Self { owner: *owner, message: view.form, selected: view.selected, page: view.page }
    }

    fn resume(self, contents: &EsmContents) -> Option<(u32, MessageView)> {
        let mut view = MessageView::from_message(contents, self.message)?;
        view.selected = self.selected.min(view.buttons.len().saturating_sub(1));
        // Le menu recalcule les coupures selon la fenêtre et la traduction.
        view.page = self.page.min(view.text.len());
        Some((self.owner, view))
    }
}

#[derive(Serialize, Deserialize)]
struct Info {
    name: String,
    level: u32,
    location: String,
    time: String,
}

#[derive(Serialize, Deserialize)]
struct State {
    character: Character,
    machine: script::MachineSave,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dialogue: Option<crate::game::dialogue::DialogueSave>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speaker_seat: Option<u32>,
    elapsed: u64,
    #[serde(default, skip_serializing_if = "crate::game::hud::Notices::is_empty")]
    notices: crate::game::hud::Notices,
    location: String,
    cell: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    creation: Option<crate::play::CreationSave>,
    feet: [f32; 3],
    outdoor: Option<[f32; 3]>,
    yaw: f32,
    pitch: f32,
    god: bool,
    #[serde(default)]
    sneaking: bool,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    greeted: HashMap<u32, u32>,
    day: u32,
    hour: f32,
    /// Seuls les sièges attribués par les scripts sont lus par les conditions.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    resident_seats: HashMap<u32, u32>,
    hidden: HashSet<u32>,
    /// Référence du siège, absente des anciennes parties et des imports FOS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seat: Option<u32>,
    // Absent des premières sauvegardes, qui n'enregistraient pas les découvertes.
    #[serde(default)]
    markers: Option<HashSet<u32>>,
    /// Ceux où l'on peut voyager.
    #[serde(default)]
    visited: Option<HashSet<u32>>,
    // Un FormID nul signifie « éteinte ». Sans ce champ, la partie précède la
    // radio et les stations désactivées n'ont pas encore rejoint hidden.
    #[serde(default)]
    radio: Option<u32>,
    vertical: f32,
    grounded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    question: Option<QuestionSave>,
    #[serde(default)]
    in_bed: bool,
    /// Où en est l'animation du réveil : le paquet, la séquence et son avancée.
    #[serde(default)]
    bed_pose: (u32, u32, f32),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name_entry: Option<String>,
    center: Option<(i32, i32)>,
    world: String,
    esm: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    choice: Option<ChoiceSave>,
}

/// Les cases ne passent sur la fiche qu'à la validation. La liste et les
/// suggestions viennent du plugin et de la quête relue au chargement.
#[derive(Serialize, Deserialize)]
struct ChoiceSave {
    chooser: Chooser,
    chosen: Vec<u32>,
    focus: Option<u32>,
    quest: bool,
}

impl ChoiceSave {
    fn capture(choice: &Choice) -> Self {
        Self {
            chooser: choice.chooser,
            chosen: choice.chosen.clone(),
            focus: choice.options.get(choice.cursor).copied(),
            quest: choice.quest,
        }
    }

    fn resume(self, choice: &mut Choice) {
        // Un trait peut avoir disparu ou changé de ligne. Ne jamais garder
        // non plus un indice de compétence hors de la liste courante.
        choice.chosen.clear();
        for id in self.chosen {
            if choice.chosen.len() == choice.chooser.max() {
                break;
            }
            if choice.options.contains(&id) && !choice.chosen.contains(&id) {
                choice.chosen.push(id);
            }
        }
        if let Some(row) = self.focus.and_then(|id| choice.options.iter().position(|&v| v == id)) {
            choice.cursor = row;
        }
    }
}

impl State {
    fn time(&self) -> String {
        format!(
            "{:03}.{:02}.{:02}",
            self.elapsed / 3600,
            self.elapsed / 60 % 60,
            self.elapsed % 60
        )
    }
    fn info(&self) -> Info {
        Info {
            name: self.character.name.clone(),
            level: self.character.level,
            location: self.location.clone(),
            time: self.time(),
        }
    }
    fn validate(&self) -> Result<()> {
        if self
            .feet
            .iter()
            .chain(self.outdoor.iter().flatten())
            .any(|x| !x.is_finite() || x.abs() > 1.0e7)
            || self
                .center
                .is_some_and(|(x, y)| x.unsigned_abs() > 65535 || y.unsigned_abs() > 65535)
            || !self.yaw.is_finite()
            || !self.vertical.is_finite()
            || !self.pitch.is_finite()
            || self.pitch.abs() > 91.
            || !(0.0..24.).contains(&self.hour)
            || self.day > 10_000_000
            || self.elapsed > 1_000_000_000
            || self.character.name.is_empty()
            || self.character.name.len() > 512
            || !(1..=10000).contains(&self.character.level)
            || !self.character.special.iter().all(|n| (1..=10).contains(n))
            || self
                .machine
                .player
                .inventory
                .values()
                .any(|&v| v <= 0 || v > 100_000_000)
        {
            return Err("données de partie hors limites".into());
        }
        Ok(())
    }
}

struct Loaded {
    state: State,
    base: Option<Vec<u8>>,
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn bytes(path: &Path) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    File::open(path)
        .map_err(err)?
        .take((MAX_FILE + 1) as u64)
        .read_to_end(&mut b)
        .map_err(err)?;
    if b.len() > MAX_FILE {
        return Err("fichier de sauvegarde trop volumineux".into());
    }
    Ok(b)
}
fn take_block<'a>(input: &mut &'a [u8], max: usize) -> Result<&'a [u8]> {
    let (size, rest) = input.split_at_checked(4).ok_or("taille absente")?;
    let n = u32::from_le_bytes(size.try_into().unwrap()) as usize;
    if n > max {
        return Err("bloc de sauvegarde trop volumineux".into());
    }
    let (block, tail) = rest.split_at_checked(n).ok_or("sauvegarde tronquée")?;
    *input = tail;
    Ok(block)
}
fn block(out: &mut Vec<u8>, b: &[u8]) {
    out.extend((b.len() as u32).to_le_bytes());
    out.extend(b);
}
fn compress(data: &[u8]) -> Result<Vec<u8>> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(data).map_err(err)?;
    z.finish().map_err(err)
}
fn decompress(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut result = Vec::new();
    ZlibDecoder::new(data)
        .take(limit as u64 + 1)
        .read_to_end(&mut result)
        .map_err(err)?;
    if result.len() > limit {
        return Err("bloc décompressé trop grand".into());
    }
    Ok(result)
}
fn native(state: &State, shot: &RgbImage, base: Option<&[u8]>) -> Result<Vec<u8>> {
    state.validate()?;
    let mut b = MAGIC.to_vec();
    let info = serde_json::to_vec(&state.info()).map_err(err)?;
    if info.len() > 8192 || shot.dimensions() != THUMB {
        return Err("aperçu invalide".into());
    }
    block(&mut b, &info);
    block(&mut b, shot.as_raw());
    // Lister les parties ne décompresse ni la VM ni le modèle FOS.
    let json = serde_json::to_vec(state).map_err(err)?;
    if json.len() > MAX_STATE {
        return Err("état trop volumineux".into());
    }
    block(&mut b, &compress(&json)?);
    if let Some(base) = base {
        block(&mut b, &compress(base)?);
    } else {
        block(&mut b, &[]);
    }
    if b.len() > MAX_FILE {
        return Err("sauvegarde trop volumineuse".into());
    }
    Ok(b)
}
fn decode(b: Vec<u8>, esm: &EsmContents) -> Result<Loaded> {
    if b.starts_with(fos::MAGIC) {
        return Ok(Loaded {
            state: fos::read(&b, esm)?,
            base: Some(b),
        });
    }
    let mut input = b
        .strip_prefix(MAGIC)
        .ok_or("format de sauvegarde inconnu")?;
    let _: Info = serde_json::from_slice(take_block(&mut input, 8192)?).map_err(err)?;
    if take_block(&mut input, THUMB.0 as usize * THUMB.1 as usize * 3)?.len()
        != THUMB.0 as usize * THUMB.1 as usize * 3
    {
        return Err("aperçu incomplet".into());
    }
    let data = decompress(take_block(&mut input, MAX_FILE)?, MAX_STATE)?;
    let state: State = serde_json::from_slice(&data).map_err(err)?;
    state.validate()?;
    let base = take_block(&mut input, MAX_FILE)?;
    if !input.is_empty() {
        return Err("fin de sauvegarde inattendue".into());
    }
    let base = if base.is_empty() {
        None
    } else {
        let b = decompress(base, MAX_FILE)?;
        fos::info(&b)?;
        Some(b)
    };
    Ok(Loaded { state, base })
}

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}
pub(crate) fn publish(path: &Path, b: &[u8], replace: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(err)?;
    let tmp = parent.join(format!(".rengine-{}-{}.tmp", std::process::id(), stamp()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(err)?;
    let result = (|| -> std::io::Result<()> {
        file.write_all(b)?;
        file.sync_all()?;
        drop(file);
        if replace {
            fs::rename(&tmp, path)
        } else {
            // Le lien publie le fichier complet sans jamais remplacer une partie existante.
            fs::hard_link(&tmp, path)
        }
    })();
    let _ = fs::remove_file(&tmp);
    result.map_err(|e| format!("{} : {e}", path.display()))
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Options {
    pub dir: Option<PathBuf>,
    pub load: Option<PathBuf>,
    pub save: Option<PathBuf>,
    pub export: Option<PathBuf>,
    pub template: Option<PathBuf>,
}
impl Options {
    fn dir(&self) -> PathBuf {
        self.dir.clone().unwrap_or_else(|| {
            let home = std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .unwrap_or_default();
            PathBuf::from(home).join("Documents/My Games/FalloutNV/Saves")
        })
    }
    fn local(&self) -> PathBuf {
        self.dir().join("REngine")
    }
}

#[derive(Default)]
pub(crate) struct Session {
    initial_center: Option<(i32, i32)>,
    pending: Option<Loaded>,
    base: Option<Vec<u8>>,
    elapsed: f64,
    browser: Option<browser::Browser>,
    message: Option<(String, Instant)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_cancels_a_reload_and_releases_the_trigger() {
        let mut app = App::new(crate::Options::default());
        let mut data = EsmContents::default();
        data.weapons.insert(1, crate::esm::Weapon {
            ammo: 2, clip: 5, automatic: true, ..Default::default()
        });
        app.scene.machine = script::Machine::load(&data);
        app.scene.contents = std::sync::Arc::new(data);
        app.scene.machine.equip_weapon(1);
        app.scene.machine.give(2, 8);
        app.scene.machine.set_weapon_out(false);
        let saved = app.scene.machine.snapshot();

        app.trigger(true);
        assert!(app.scene.machine.player().weapon_out);
        app.ready_or_reload();
        app.mouse_fire = true;
        app.sights.held = true;
        app.sights.level = 1.0;
        app.begin_restore();
        assert!(!app.mouse_fire && !app.sights.held && app.sights.level == 0.0);
        app.scene.machine.restore(saved);
        app.tick_weapon(2.);

        let player = app.scene.machine.player();
        assert_eq!(player.clip, 0);
        assert_eq!(player.inventory.get(&2), Some(&8));
        assert!(!player.weapon_out);
    }

    #[test]
    fn pending_tags_stay_editable_without_applying_them() {
        let mut app = App::new(crate::Options::default());
        app.character.tags = vec![0, 2, 4];
        app.open_choice(Chooser::TagSkills, true);
        let menu = app.choice.as_mut().unwrap();
        assert!(menu.toggle(2));
        menu.move_cursor(1);
        let save = ChoiceSave::capture(menu);
        assert!(menu.toggle(1));
        app.restore_choice(Some(save));
        let menu = app.choice.as_mut().unwrap();
        assert!(menu.quest && !menu.complete());
        assert_eq!(menu.cursor, 3);
        assert_eq!(menu.chosen, [0, 4]);
        assert_eq!(app.character.tags, [0, 2, 4]);
        assert!(app.scene.machine.drain_effects().is_empty());
        menu.reset();
        assert_eq!(menu.chosen, [0, 2, 4]);
        app.restore_choice(None);
        assert!(!app.talk_menu_open());
    }

    #[test]
    fn pending_traits_follow_their_ids_and_ignore_invalid_choices() {
        let rows = vec![22, 11, 33];
        let mut menu = Choice::new(Chooser::Traits, rows, vec![], vec![], false);
        let saved = ChoiceSave {
            chooser: Chooser::Traits,
            chosen: vec![44, 11, 11, 22, 33],
            focus: Some(11),
            quest: false,
        };
        saved.resume(&mut menu);
        assert_eq!(menu.chosen, [11, 22]);
        assert_eq!(menu.cursor, 1);
        menu.reset();
        assert!(menu.chosen.is_empty());
    }

    #[test]
    fn unfinished_name_preserves_spaces_and_counts_characters() {
        use crate::play::name_chars;
        assert_eq!(name_chars(" É\tloïse \n", 0).collect::<String>(), " Éloïse ");
        assert_eq!(name_chars(&"É".repeat(26), 0).count(), 24);
        assert_eq!(name_chars("éa", 23).collect::<String>(), "é");
        assert_eq!(name_chars("b", 25).count(), 0);
        assert_eq!(name_chars("", 0).count(), 0);
    }

    #[test]
    fn pending_question_keeps_its_owner_without_copying_the_text() {
        let mut esm = EsmContents::default();
        let mut entry = crate::formats::esm::MessageBox {
            title: "Question".into(), buttons: vec!["Non".into(), "Oui".into()],
        };
        esm.message_boxes.insert(7, entry.clone());
        esm.messages.insert(7, "Texte initial".into());
        let mut view = MessageView::from_message(&esm, 7).unwrap();
        view.selected = 1;
        view.page = 2;
        let json = serde_json::to_string(&QuestionSave::capture(&(42, view))).unwrap();
        assert!(!json.contains("Texte initial") && !json.contains("Oui"));
        let saved = || serde_json::from_str::<QuestionSave>(&json).unwrap();
        esm.messages.insert(7, "Autre langue".into());
        let (owner, view) = saved().resume(&esm).unwrap();
        assert_eq!((owner, view.form, view.selected, view.page), (42, 7, 1, 2));
        assert_eq!(view.text, "Autre langue");
        entry.buttons.clear();
        esm.message_boxes.insert(7, entry);
        assert_eq!(saved().resume(&esm).unwrap().1.selected, 0);
        esm.message_boxes.clear();
        assert!(saved().resume(&esm).is_none());
    }

    fn example_save(esm: &EsmContents) -> State {
        let mut machine = script::MachineSave::default();
        machine.player.inventory.insert(0xf, 42);
        machine.player.notes.push(123);
        machine.quests.entry(80).or_default().stages_done.insert(3);
        machine.globals.insert("timescale".into(), 15.);
        let mut state = State {
            character: Character::from_stats(esm, "André".into(), 3, [5; 7]),
            machine,
            dialogue: None,
            speaker_seat: None,
            elapsed: 3661,
            notices: Default::default(),
            location: "Abri".into(),
            cell: 0x123,
            creation: None,
            feet: [-2., 4., 7.5],
            outdoor: Some([10., 11., 12.]),
            yaw: 123.,
            pitch: -40.,
            god: false,
            sneaking: true,
            greeted: HashMap::new(),
            day: 2,
            hour: 13.75,
            resident_seats: HashMap::from([(14, 802)]),
            hidden: HashSet::from([777]),
            seat: Some(101),
            markers: Some(HashSet::from([445])),
            visited: Some(HashSet::from([445])),
            radio: Some(112),
            vertical: -1.,
            grounded: false,
            question: Some(QuestionSave { owner: 3, message: 9, selected: 1, page: 0 }),
            in_bed: true,
            bed_pose: (4, 5, 1.5),
            name_entry: Some(String::new()),
            center: Some((-1, 5)),
            world: "WastelandNV".into(),
            esm: "FalloutNV.esm".into(),
            choice: Some(ChoiceSave {
                chooser: Chooser::TagSkills,
                chosen: vec![3, 6],
                focus: Some(4),
                quest: true,
            }),
        };
        state.character.health = 12.;
        state
    }

    #[test]
    fn a_crouched_player_is_visible_in_daylight_before_the_first_tick() {
        let mut app = App::new(crate::Options::default());
        let mut state = example_save(&app.scene.contents);
        state.cell = 0;
        state.seat = None;
        state.in_bed = false;
        state.question = None;
        state.choice = None;
        state.name_entry = None;
        state.machine = app.scene.machine.snapshot();
        let clock = app.scene.machine.clock();
        app.saves.pending = Some(Loaded { state, base: None });
        app.begin_restore();
        assert!(app.restore_save());
        assert!(app.stealth.on);
        assert!(app.gives_away(80., true, true), "de face au soleil");
        assert!(!app.gives_away(80., false, true), "immobile dans son dos");
        assert_eq!(app.scene.machine.clock(), clock);
        assert!(app.scene.machine.fighters().is_empty());
    }

    #[test]
    fn native_roundtrip_without_installed_game() {
        let esm = EsmContents::default();
        let mut state = example_save(&esm);
        let empty = serde_json::to_value(&state).unwrap();
        assert!(empty.get("notices").is_none());
        assert!(serde_json::from_value::<State>(empty).unwrap().notices.is_empty());
        state.notices.push("Lire".into());
        state.notices.advance(3.25);
        let shot = RgbImage::new(THUMB.0, THUMB.1);
        let mut data = native(&state, &shot, None).unwrap();
        let loaded = decode(data.clone(), &esm).unwrap();
        assert!(loaded.base.is_none());
        assert!(loaded.state.sneaking);
        assert_eq!(loaded.state.time(), "001.01.01");
        assert_eq!(loaded.state.notices.current().unwrap().alpha, 0.75);
        let mut legacy = serde_json::to_value(&state).unwrap();
        legacy.as_object_mut().unwrap().remove("sneaking");
        legacy.as_object_mut().unwrap().remove("choice");
        legacy.as_object_mut().unwrap().remove("markers");
        legacy.as_object_mut().unwrap().remove("question");
        legacy.as_object_mut().unwrap().remove("in_bed");
        legacy.as_object_mut().unwrap().remove("name_entry");
        legacy.as_object_mut().unwrap().remove("radio");
        legacy.as_object_mut().unwrap().remove("seat");
        let old = serde_json::from_value::<State>(legacy).unwrap();
        assert!(old.markers.is_none() && old.radio.is_none() && old.seat.is_none());
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            serde_json::to_value(&loaded.state).unwrap()
        );
        assert!(old.choice.is_none());
        assert!(!old.sneaking);
        data.pop();
        assert!(old.question.is_none());
        assert!(!old.in_bed && old.name_entry.is_none());
        assert!(decode(data, &esm).is_err());
        state.greeted.insert(11, 70);
        let again = decode(native(&state, &shot, None).unwrap(), &esm).unwrap();
        assert_eq!(again.state.greeted, state.greeted);
        state.feet[0] = f32::NAN;
        assert!(native(&state, &shot, None).is_err());
    }

    #[test]
    #[ignore = "nécessite les sauvegardes locales de New Vegas"]
    fn installed_fos_roundtrips() {
        let mut count = 0;
        let esm = EsmContents::default();
        for entry in fs::read_dir(Options::default().dir()).unwrap().flatten() {
            let p = entry.path();
            if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("fos")) {
                continue;
            }
            let b = bytes(&p).unwrap();
            assert!(fos::read(&b[..b.len() - 1], &esm).is_err());
            let mut s = fos::read(&b, &esm).unwrap_or_else(|e| panic!("{} : {e}", p.display()));
            println!(
                "{} : {:08x} {:?}, {} objets, {} quêtes",
                p.display(),
                s.cell,
                s.feet,
                s.machine.player.inventory.len(),
                s.machine.quests.len()
            );
            assert!(!s.machine.player.inventory.is_empty());
            let shot = RgbImage::new(THUMB.0, THUMB.1);
            let restored = decode(native(&s, &shot, Some(&b)).unwrap(), &esm).unwrap();
            assert_eq!(restored.base.as_ref(), Some(&b));
            assert_eq!(
                restored.state.machine.player.inventory,
                s.machine.player.inventory
            );
            s.character.name = "André REngine".into();
            s.feet[0] += 10.0;
            s.hour = 13.25;
            *s.machine.player.inventory.entry(0xf).or_default() += 42;
            let out = fos::export(&b, &s, &shot, false).unwrap();
            let after = fos::read(&out, &esm).unwrap();
            assert_eq!(after.feet, s.feet);
            assert_eq!(after.character.name, s.character.name);
            assert_eq!(after.machine.player.inventory, s.machine.player.inventory);
            assert_eq!(after.hour, s.hour);
            assert_eq!(after.machine.quests.len(), s.machine.quests.len());
            count += 1;
        }
        assert!(count > 0);
    }
    #[test]
    fn loading_discards_an_unconfirmed_selection() {
        use crate::game::chargen::{Choice, Chooser};
        let mut app = App::new(crate::Options::default());
        let before = app.character.traits.clone();
        app.choice = Some(Choice::new(Chooser::Traits, vec![12], vec![12], vec![], true));
        assert!(app.talk_menu_open());
        app.begin_restore();
        assert!(!app.talk_menu_open());
        assert_eq!(app.character.traits, before);
        assert!(app.scene.machine.drain_effects().is_empty());
    }
    #[test]
    fn rejects_truncated_data() {
        for magic in [MAGIC.as_slice(), fos::MAGIC] {
            let mut data = magic.to_vec();
            for _ in 0..200 {
                assert!(decode(data.clone(), &EsmContents::default()).is_err());
                data.push(0xff);
            }
        }
    }
    #[test]
    fn a_saved_seat_must_still_be_here_and_visible() {
        let mut app = App::new(crate::Options::default());
        let player = app.scene.machine.player_form();
        let pos = [8., 9., 10.];
        app.player.mode = Mode::FirstPerson;
        app.player.feet = pos;
        for (form, kind) in [(42, *b"FURN"), (43, *b"CONT")] {
            app.scene.reachables.add(crate::game::activate::Activatable {
                centre: None,
                leaf: None,
                form, kind, position: pos, name: String::new(), open_sound: 0, close_sound: 0, verb: None,
                teleport: None, item: 0, count: 1,
            });
        }
        app.restore_seat(None);
        app.restore_seat(Some(41));
        app.restore_seat(Some(43));
        app.hidden.insert(42);
        app.restore_seat(Some(42));
        app.hidden.clear();
        app.player.feet[0] += 1.;
        app.restore_seat(Some(42));
        assert!(app.seated.is_none());
        assert_eq!(app.scene.machine.furniture_of(player), 0);
        app.player.feet = pos;
        app.restore_seat(Some(42));
        assert_eq!(app.seated, Some((42, pos)));
        assert_eq!(app.scene.machine.furniture_of(player), 42);
        app.stand_up();
        app.player.mode = Mode::God;
        app.restore_seat(Some(42));
        app.player.mode = Mode::FirstPerson;
        app.scene.machine.register_object(42, false);
        app.restore_seat(Some(42));
        assert!(app.seated.is_none());
        assert_eq!(app.scene.machine.furniture_of(player), 0);
    }

    #[test]
    fn new_files_never_replace_originals() {
        let path = std::env::temp_dir().join(format!("rengine-{}.fos", stamp()));
        publish(&path, b"first", false).unwrap();
        assert!(publish(&path, b"second", false).is_err());
        assert_eq!(bytes(&path).unwrap(), b"first");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_resident_only_resumes_a_visible_seat() {
        let mut app = App::new(crate::Options::default());
        let actor = 200;
        for (form, kind) in [(48, *b"FURN"), (49, *b"CONT")] {
            app.scene.reachables.add(crate::game::activate::Activatable {
                centre: None,
                leaf: None,
                form, kind, position: [0.; 3], name: String::new(), open_sound: 0, close_sound: 0, verb: None,
                teleport: None, item: 0, count: 1,
            });
        }
        app.restore_resident_seat(actor, 47);
        app.restore_resident_seat(actor, 49);
        app.hidden.insert(48);
        app.restore_resident_seat(actor, 48);
        app.hidden.clear();
        assert_eq!(app.scene.machine.furniture_of(actor), 0);
        app.restore_resident_seat(actor, 48);
        assert_eq!(app.scene.machine.furniture_of(actor), 48);
        app.scene.machine.register_object(48, false);
        app.restore_resident_seat(201, 48);
        assert_eq!(app.scene.machine.furniture_of(201), 0);
    }
}

impl App {
    pub(crate) fn save_notice(&mut self, text: String) {
        println!("[Sauvegarde] {text}");
        self.console.print(&text);
        self.saves.message = Some((text, Instant::now()));
    }
    pub(crate) fn can_save_here(&self) -> bool {
        // Au réveil, n'interrompre ni le fondu ni une réplique en cours.
        // Seuls les écrans qui suspendent la quête et savent rouvrir sont sûrs.
        let choosing = self.creation_view().is_some() || self.name_entry.is_some() || self.message_box.is_some();
        self.world_loaded
            && self.menu.vats.is_none()
            && self.playback.is_none()
            && (self.wake.is_none() || choosing)
            && matches!(self.opts.command, Command::Map)
            && matches!(self.menu.screen, Screen::Playing | Screen::Pause)
    }

    fn capture_state(&mut self) -> Result<(State, RgbImage)> {
        let view = self.creation_view();
        if !self.can_save_here() {
            return Err("sauvegarde indisponible sur cet écran".into());
        }
        let resident_seats = self.residents().into_iter().filter_map(|(actor, _)| {
            let seat = self.scene.machine.furniture_of(actor);
            (seat != 0).then_some((actor, seat))
        }).collect();
        let renderer = self.renderer.as_mut().ok_or("rendu indisponible")?;
        let camera = renderer.camera();
        let (eye, yaw, pitch) = view.unwrap_or((
            camera.position,
            camera.yaw.to_degrees(),
            camera.pitch.to_degrees(),
        ));
        let god = self.player.mode == Mode::God;
        let mut feet = self.player.feet;
        if god {
            feet = eye;
            feet[2] -= self.scene.movement.eye_height;
        }
        let location = self
            .scene
            .interiors
            .get(&self.scene.here)
            .map(|m| m.name.clone())
            .or_else(|| {
                let contents = &self.scene.contents;
                let world = contents.worldspace_by_editor_id(&self.opts.world.worldspace)?;
                contents.names.get(&world.form_id).cloned()
            })
            .unwrap_or_else(|| self.opts.world.worldspace.clone());
        let state = State {
            feet,
            god,
            sneaking: self.stealth.on,
            greeted: self.greeted.clone(),
            cell: self.scene.here,
            yaw,
            pitch,
            vertical: self.player.vertical_speed,
            grounded: self.player.on_ground,
            question: self.message_box.as_ref().map(QuestionSave::capture),
            in_bed: self.wake.is_some(),
            bed_pose: self.wake.as_ref().map_or((0, 0, 0.0), |wake| wake.pose()),
            name_entry: self.name_entry.clone(),
            day: self.scene.sky.days().floor() as u32,
            hour: self.scene.sky.hour(),
            resident_seats,
            character: self.character.clone(),
            machine: self.scene.machine.snapshot(),
            dialogue: self.dialogue.as_ref().and_then(|d| d.snapshot()),
            speaker_seat: self.dialogue.as_ref().and_then(|d| d.current.as_ref())
                .map(|c| self.scene.machine.furniture_of(c.speaker)).filter(|&form| form != 0),
            hidden: self.hidden.clone(),
            seat: self.seated.filter(|&(_, pos)| !god && pos == feet).map(|(form, _)| form),
            markers: Some(self.discoveries.known.clone()),
            visited: Some(self.discoveries.visited.clone()),
            radio: Some(self.menu.radio.tuned.unwrap_or(0)),
            outdoor: Some(self.outdoor_feet),
            creation: crate::play::CreationSave::capture(
                self.vigor.as_ref(), self.mirror.as_ref(), &self.scene.contents,
            ),
            location,
            elapsed: self.saves.elapsed as u64,
            notices: self.script_notices.clone(),
            center: Some(self.opts.world.center_cell),
            world: self.opts.world.worldspace.clone(),
            esm: self.opts.esm.clone(),
            choice: self.choice.as_ref().map(ChoiceSave::capture),
        };
        state.validate()?;
        renderer.set_interface(&ui::DrawList::default());
        let pixels = renderer.render_to_image(THUMB.0, THUMB.1)?;
        let rgba =
            image::RgbaImage::from_raw(THUMB.0, THUMB.1, pixels).ok_or("capture impossible")?;
        Ok((state, image::DynamicImage::ImageRgba8(rgba).into_rgb8()))
    }
    fn write_game(&mut self, path: &Path, replace: bool) -> Result<()> {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("reng"))
        {
            return Err("extension .reng requise".into());
        }
        let (s, shot) = self.capture_state()?;
        let data = native(&s, &shot, self.saves.base.as_deref())?;
        publish(path, &data, replace)?;
        self.menu.has_saves = true;
        println!("[Sauvegarde] {} octets dans {}", data.len(), path.display());
        Ok(())
    }
    fn write_export(&mut self, path: &Path, template: Option<&Path>) -> Result<()> {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("fos"))
        {
            return Err("extension .fos requise".into());
        }
        let (s, shot) = self.capture_state()?;
        let source = template.map(bytes).transpose()?;
        let base = source
            .as_deref()
            .or(self.saves.base.as_deref())
            .ok_or("choisir une sauvegarde modèle avec --fos-template")?;
        let data = fos::export(base, &s, &shot, source.is_some())?;
        publish(path, &data, false)?;
        self.menu.has_saves = true;
        println!("[FOS] Nouvelle copie : {}", path.display());
        Ok(())
    }
    fn slot_save(&mut self, file: &str, replace: bool) {
        let path = self.opts.saves.local().join(file);
        match self.write_game(&path, replace) {
            Ok(()) => self.save_notice(format!("Partie sauvegardée • {file}")),
            Err(e) => self.save_notice(format!("Échec de sauvegarde : {e}")),
        }
    }
    pub(crate) fn manual_save(&mut self) {
        self.slot_save(&format!("Partie {}.reng", stamp()), false)
    }
    pub(crate) fn quick_save(&mut self) {
        self.slot_save(QUICK, true)
    }
    pub(crate) fn auto_save(&mut self) {
        // Une capture ou une mesure qui franchit une porte n'est pas une partie : elle écraserait la
        // vraie sauvegarde automatique du joueur.
        if self.opts.screenshot.is_some() || self.opts.bench.is_some() {
            return;
        }
        self.slot_save(AUTO, true)
    }
    pub(crate) fn quick_load(&mut self) {
        self.request_load(&self.opts.saves.local().join(QUICK))
    }
    fn prepare_load(&mut self, path: &Path) -> Result<()> {
        let loaded = decode(bytes(path)?, &self.game_data)?;
        let s = &loaded.state;
        if !self.opts.esm.eq_ignore_ascii_case(&s.esm)
            || !self.opts.world.worldspace.eq_ignore_ascii_case(&s.world)
        {
            return Err("plugin ou monde différent".into());
        }
        if s.cell != 0 {
            // Vérifier la cellule avant de quitter la partie courante.
            if self.world_loaded {
                if !self.scene.contents.interiors.contains_key(&s.cell) {
                    return Err("cellule intérieure absente".into());
                }
            } else {
                // Un petit monde comme Freeside, ou une pièce, du jeu ou d'un DLC.
                if !self.opts.load_order().declares_place(s.cell).map_err(err)? {
                    return Err("cellule intérieure absente".into());
                }
            }
        }
        self.saves.pending = Some(loaded);
        self.new_game = false;
        self.pressed.clear();
        Ok(())
    }
    pub(crate) fn request_load(&mut self, path: &Path) {
        if let Err(e) = self.prepare_load(path) {
            self.save_notice(format!("Chargement impossible : {e}"));
            return;
        }
        self.saves.message = None;
        self.set_mouse_capture(false);
        self.menu.radio.tune(&mut self.audio, None);
        self.audio.silence();
        self.menu.pick_load_screen(&self.game_data);
        self.menu.go_to(Screen::Loading);
        self.load_pending = true;
    }
    pub(crate) fn startup_load(&mut self) -> Result<()> {
        if let Some(path) = self.opts.saves.load.take() {
            self.prepare_load(&path)?;
            self.opts.skip_menu = true;
        }
        Ok(())
    }
    pub(crate) fn begin_restore(&mut self) {
        // La même tenue peut maintenant désigner d'autres maillages ou textures.
        // Libérer les pièces de l'ancienne scène, y compris celles de l'arme.
        self.avatar = Default::default();
        (self.avatar_built, self.viewmodel_built) = (None, None);
        // Ni la détente tenue, ni la cadence, ni un rechargement en cours ne
        // doivent agir sur l'arme de la partie qui va commencer.
        self.trigger = crate::arms::Trigger::default();
        self.drop_guard();
        // Un relâchement pendant la roulette ne sera pas transmis à la partie.
        self.mouse_fire = false;
        self.drop_sights();
        self.suspend_pad();
        // Le sac et les blessures viennent de la sauvegarde. Une attaque en vol,
        // un chargeur vide ou une poursuite de l'ancienne scène n'y ont pas leur place.
        self.charges.clear();
        self.hostiles = Default::default();
        self.gore = Default::default();
        // Oublier aussi le geste des bras, même si on reprend avec la même arme.
        self.viewmodel = crate::render::viewmodel::Viewmodel::new();
        // Les gestes et les compagnons qui attendent de passer une porte sont
        // ceux de la scène quittée, même si les références portent les mêmes numéros.
        self.company = Default::default();
        self.acting = Default::default();
        // Le son de la plongée est arrêté. Oublier aussi le souffle et l'arme rangée.
        self.swim = Default::default();
        self.opts.world.center_cell = *self
            .saves
            .initial_center
            .get_or_insert(self.opts.world.center_cell);
        // Un ennemi de la partie reprise ne cherche pas le joueur au dernier
        // endroit où il l'avait aperçu dans une autre scène.
        self.stealth = Default::default();
        self.cancel_creation();
        if let Some(load) = &self.saves.pending {
            let s = &load.state;
            if s.cell == 0 {
                self.opts.world.center_cell = (
                    (s.feet[0] / 4096.).floor() as i32,
                    (s.feet[1] / 4096.).floor() as i32,
                );
            } else if let Some(c) = s.center {
                self.opts.world.center_cell = c;
            }
        }
        if let Some(r) = &mut self.renderer {
            // La première pose prendra le teint de la santé restaurée.
            r.player_skin = crate::render::skin::Complexion::healthy();
            r.enter(0, true);
            r.refresh_sun_shadows();
        }
    }

    fn restore_seat(&mut self, seat: Option<u32>) {
        // La référence doit encore désigner le même meuble dans cette pièce.
        // Un changement de plugin ne doit pas déplacer le joueur à la reprise.
        if let Some(form) = seat
            && self.player.mode == Mode::FirstPerson
            && !self.hidden.contains(&form)
            && self.scene.machine.is_present(form)
            && let Some(item) = self.scene.reachables().get(form)
            && &item.kind == b"FURN" && item.position == self.player.feet
        {
            self.sit_on(form, item.position);
        }
    }

    pub(crate) fn restore_save(&mut self) -> bool {
        let Some(Loaded { state: s, base }) = self.saves.pending.take() else {
            return false;
        };
        self.saves.base = base;
        self.wake = None;
        self.saves.elapsed = s.elapsed as f64;
        self.script_notices = s.notices.restored();
        self.hidden = s.hidden;
        self.greeted = s.greeted;
        if s.radio.is_none() {
            self.hidden.extend(self.scene.contents.stations.iter().filter(|s| s.disabled).map(|s| s.form));
        }
        match s.markers {
            // Avant le voyage rapide, tout lieu connu l'était pour y être passé.
            Some(known) => {
                self.discoveries.visited = s.visited.unwrap_or_else(|| known.clone());
                self.discoveries.known = known;
            }
            None => self.discoveries.start(&self.scene.contents, &mut self.hidden),
        }
        self.menu.chart = None;
        self.aimed = None;
        self.notice = None;
        self.console.open = false;
        self.controls_allowed = !s.machine.player.controls_disabled;
        self.character = s.character;
        self.scene.sky.set_day(s.day);
        self.scene.sky.set_hour(s.hour);
        self.audio.set_hour(s.hour);
        if let Some(r) = &mut self.renderer {
            r.set_atmosphere(self.scene.sky.atmosphere())
        }
        self.outdoor_feet = s.outdoor.unwrap_or(self.player.feet);
        self.hide_collected();
        if !self.go_to(s.cell) {
            self.save_notice("Cellule indisponible, retour à l'extérieur.".into());
            return true;
        }
        self.scene.machine.restore(s.machine);
        self.settle_weather();
        if let Some(renderer) = self.renderer.as_mut() {
            self.scene.settle_all_fixtures(renderer);
        }
        self.settle_stage(None);
        let places: Vec<u32> = std::iter::once(0).chain(self.scene.interiors.keys().copied()).collect();
        for place in places {
            self.settle_posts(place);
            self.settle_pictures(place);
        }
        self.scene.refresh_packages = true;
        self.commutes.arriving = true;
        // On retrouve la station, pas le curseur du décodeur. La portée est
        // vérifiée à la première image avant de diffuser le moindre son.
        if let Some(form) = s.radio.filter(|&id| id != 0 && !self.hidden.contains(&id))
            && self.scene.contents.stations.iter().any(|s| s.form == form)
        {
            self.menu.radio.tune(&mut self.audio, Some(form));
        }
        // Même sans dialogue, un menu peut immobiliser la scène avant que
        // les habitants aient eu le temps de rejoindre leur place.
        if !s.resident_seats.is_empty() {
            for (actor, _) in self.residents() {
                if let Some(&seat) = s.resident_seats.get(&actor) {
                    self.restore_resident_seat(actor, seat);
                }
            }
        }
        self.sync_player_values();
        if let (Some(saved), Some(dialogue), Some(vfs)) = (s.dialogue, &mut self.dialogue, &self.vfs) {
            dialogue.restore(saved, &self.scene.contents, &mut self.scene.machine, vfs);
            // Le menu suspend les déplacements. Sans son siège, le locuteur
            // resterait à son point de départ jusqu'à la fin du dialogue.
            if let (Some(turn), Some(form)) = (&dialogue.current, s.speaker_seat)
                && turn.speaker != self.scene.machine.player_form()
                && !self.hidden.contains(&form) && self.scene.machine.is_present(form)
                && self.scene.reachables().get(form).is_some_and(|item| &item.kind == b"FURN")
            {
                self.scene.machine.sit(turn.speaker, form);
            }
            if dialogue.menu_open() {
                self.set_mouse_capture(false);
            }
        }
        self.player.mode = if s.god { Mode::God } else { Mode::FirstPerson };
        self.message_box = s.question.and_then(|q| q.resume(&self.scene.contents));
        self.name_entry = s.name_entry.map(|draft| crate::play::name_chars(&draft, 0).collect());
        if self.message_box.is_some() || self.name_entry.is_some() {
            self.set_mouse_capture(false);
        }
        self.player.feet = s.feet;
        self.player.vertical_speed = s.vertical;
        self.player.on_ground = s.grounded;
        self.last_feet = s.feet;
        self.resume_sneaking(s.sneaking && s.seat.is_none() && !s.in_bed);
        let eye = self.arrival_eye();
        if let Some(r) = &mut self.renderer {
            r.set_camera_pose(eye, s.yaw, s.pitch);
            // Les commandes peuvent viser avant la première image. Un acteur que la
            // sauvegarde a réactivé doit déjà figurer parmi les habitants de la scène.
            self.scene.sync_cast(r, self.dialogue.as_ref());
            if let Some(cast) = self.scene.cast_here() {
                cast.lay_the_dead();
            }
        }
        // La reprise efface les témoins. Avant le premier tir, ceux qui voient
        // déjà le joueur accroupi doivent pouvoir lui refuser le bonus de surprise.
        if self.stealth.on {
            self.refresh_watchers();
        }
        self.restore_seat(s.seat);
        self.last_frame = Instant::now();
        // Reprendre la caméra du lit avant de cadrer le miroir, sans réinitialiser
        // la quête. Elle rendra elle-même les commandes en fin d'examen.
        if s.in_bed && !self.controls_allowed
            && let Some(stage) = crate::game::wake::Staging::find(&self.scene.contents)
            && stage.cell == s.cell
            && let Some(vfs) = self.vfs.clone()
        {
            self.wake = Some(crate::game::wake::Wake::resume(stage, s.bed_pose, &self.scene.contents, &vfs));
            self.advance_wake(0.0);
        }
        if let Some(menu) = s.creation {
            menu.resume(self);
        }
        println!(
            "[Sauvegarde] {} niv. {} • {} ({:08X}) • {:?} • {:.3} h • {} objets • {} quêtes",
            self.character.name,
            self.character.level,
            s.location,
            s.cell,
            s.feet,
            s.hour,
            self.scene.machine.player().inventory.len(),
            self.scene.machine.quests().len()
        );
        self.restore_choice(s.choice);
        true
    }

    fn restore_choice(&mut self, saved: Option<ChoiceSave>) {
        self.choice = None;
        if let Some(saved) = saved {
            self.open_choice(saved.chooser, saved.quest);
            if let Some(choice) = &mut self.choice {
                saved.resume(choice);
            }
        }
    }

    pub(crate) fn hide_collected(&mut self) {
        self.hide_collected_in(self.scene.here);
    }

    /// Retire d'un lieu monté ce que le joueur y a déjà pris.
    pub(crate) fn hide_collected_in(&mut self, cell: u32) {
        let Some(r) = self.renderer.as_mut() else {
            return;
        };
        let mounted = self.scene.interiors.get(&cell);
        let location = mounted.map_or(0, |m| m.location);
        let reachables = mounted.map_or(&self.scene.reachables, |m| &m.reachables);
        let mut gone = Vec::new();
        for id in &self.hidden {
            let Some(item) = reachables.get(*id).filter(|i| i.is_portable()) else {
                continue;
            };
            let pos = item.position;
            r.hide_at(pos, location);
            gone.push(pos);
        }
        let physics = match self.scene.interiors.get_mut(&cell) {
            Some(mounted) => &mut mounted.physics,
            None => &mut self.scene.physics,
        };
        for pos in gone {
            if let Some(body) = physics.retire_at(pos) {
                r.hide_body(physics.handle(body));
            }
        }
    }
    fn restore_resident_seat(&mut self, actor: u32, seat: u32) {
        let machine = &self.scene.machine;
        if actor != 0 && actor != machine.player_form() && !machine.is_dead(actor)
            && !self.hidden.contains(&actor) && machine.is_present(actor)
            && !self.hidden.contains(&seat) && machine.is_present(seat)
            && self.scene.reachables().get(seat).is_some_and(|item| &item.kind == b"FURN")
        {
            self.scene.machine.sit(actor, seat);
        }
    }

    pub(crate) fn cli_save(&mut self) -> Result<()> {
        if let Some(p) = self.opts.saves.save.take() {
            self.write_game(&p, false)?;
        }
        if let Some(p) = self.opts.saves.export.take() {
            let template = self.opts.saves.template.take();
            self.write_export(&p, template.as_deref())?;
        }
        Ok(())
    }
}
impl Session {
    pub(crate) fn tick(&mut self, dt: f32) {
        self.elapsed += dt as f64;
    }
}
