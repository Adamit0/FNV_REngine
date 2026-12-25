//! Le Reflectron ouvert : l'appareil que Doc a tendu au joueur, la tête dans son miroir, et le menu
//! sur son écran.
//!
//! Tout se passe sous la cellule, loin du décor, devant une caméra au téléobjectif. De l'avant vers
//! l'arrière : l'appareil, dont le miroir est un trou dans la façade ; un panneau qui montre, floue,
//! la pièce où l'on était, percé derrière ce trou ; la tête, assez loin pour tenir dans l'ovale ; et
//! du noir. Le jeu dessine la tête dans une texture qu'il plaque sur le verre : le résultat est le
//! même, sans seconde passe de rendu.

use std::sync::Arc;

use winit::keyboard::KeyCode;

use crate::App;
use crate::game::reflectron::controls::Controls;
use crate::game::reflectron::{self, Appearance, Frame, Hot, Outcome, Page, Reflectron, ReflectronView};
use crate::game::script::Menu as ScriptMenu;
use crate::render::Renderer;
use crate::render::bust::Bust;
use crate::render::camera::SceneLight;
use crate::render::machine::Machine;
use crate::render::ui;
use crate::render::world::Rig;

/// L'appareil, tel que le jeu le montre pour ce menu : la façade, et ses quatre boutons à part.
const DEVICE: &str = r"meshes\terminals\nv_reflectron_ui.nif";
/// Le nom de l'écran, que [`glass`] compose.
const GLASS: &str = "reflectron\\écran";
/// Le visage est un peu au-dessus et en avant de l'os de la tête, qui est à la nuque.
const FACE: [f32; 3] = [0.0, 3.0, 4.0];
/// Distance de la caméra au visage. Du sommet du crâne au menton, la tête mesure 16,5 unités, et
/// l'ovale autant : à cette distance elle en occupe les deux tiers, le col en bas du verre.
const FACE_DISTANCE: f32 = 121.0;
/// La molette en rapproche ou en éloigne le visage d'autant.
const FACE_ZOOM: f32 = 30.0;
/// De combien la tête est au-dessus du milieu de l'ovale.
const FACE_LIFT: f32 = -0.3;
/// Et de combien elle est à gauche : tournée, elle avance le nez à droite.
const FACE_SIDE: f32 = -2.4;
/// La tête est de trois quarts quand on ouvre, tournée vers l'écran, en degrés.
const TURN: f32 = -30.0;
/// Le panneau de fond, derrière l'appareil, qui est épais de sept unités.
const ROOM_BEHIND: f32 = 7.0;
/// Profondeur sous le joueur : 300 m, sous le sol de toute cellule du jeu.
const DEPTH: f32 = 20_000.0;
/// La taille de l'image de la pièce, et le flou qu'on lui passe : le jeu brouille ce qui est
/// derrière ses menus.
const ROOM_SIZE: u32 = 540;
const ROOM_BLUR: f32 = 3.0;

/// Ce que la souris tient.
#[derive(Clone, Copy)]
enum Grip {
    Head,
    /// Le repère d'un curseur : sa ligne, et sa valeur avant l'arrondi au pas.
    Slider(usize, f32),
}

pub(crate) struct Mirror {
    pub(crate) state: Reflectron,
    pub(crate) parts: Parts,
    rig: Rig,
    /// L'apparence que la tête montre : quand elle diffère de celle de l'écran, la tête est à
    /// refaire.
    built: Option<Appearance>,
    /// L'image de la pièce d'où l'on vient, et ses proportions.
    room: Option<(Arc<wgpu::BindGroup>, f32)>,
    /// Sous quel numéro le visage montré est rangé.
    owner: u32,
    origin: [f32; 3],
    /// Le regard d'avant : position, lacet, tangage, champ.
    pub(crate) camera: ([f32; 3], f32, f32, f32),
    /// D'où la caméra regardait quand le panneau du fond a été posé.
    framed: Option<[f32; 3]>,
    turn: f32,
    zoom: f32,
    grip: Option<Grip>,
    cursor: [f32; 2],
    /// Depuis quand une flèche du clavier est tenue sur un curseur.
    held: f32,
}

/// Ce qui se dessine, gardé d'une ouverture à l'autre avec ses emplacements.
pub(crate) struct Parts {
    bust: Bust,
    device: Option<Machine>,
}

impl Parts {
    pub(crate) fn hide(&mut self, renderer: &mut Renderer) {
        self.bust.hide(renderer);
        if let Some(device) = &mut self.device {
            device.hide(renderer);
        }
    }
}

/// L'écran allumé : une lueur sombre de la teinte de ses lettres, ses lignes de balayage, et le
/// reflet que le jeu y ajoute (`TerminalScreenGlare.dds`).
fn glass(vfs: &crate::vfs::VirtualFileSystem, renderer: &mut Renderer) {
    const SIZE: [u32; 2] = [256, 512];
    if renderer.textures.get(GLASS).is_some() {
        return;
    }
    let glare = vfs.read_texture(r"textures\terminals\terminalscreenglare.dds").ok();
    let glare = glare.and_then(|bytes| image::load_from_memory(&bytes).ok());
    let glare = glare.map(|image| image::imageops::resize(&image.to_rgb8(), SIZE[0], SIZE[1], image::imageops::FilterType::Triangle));
    let picture = image::RgbaImage::from_fn(SIZE[0], SIZE[1], |x, y| {
        let [u, v] = [x as f32 / SIZE[0] as f32 * 2.0 - 1.0, y as f32 / SIZE[1] as f32 * 2.0 - 1.0];
        let light = (1.0 - 0.3 * u * u - 0.35 * v.powi(4)) * if y % 6 < 3 { 1.0 } else { 0.93 };
        let shine = glare.as_ref().map_or([0; 3], |glare| glare.get_pixel(x, y).0);
        let [r, g, b] = std::array::from_fn(|c| ([48.0, 45.0, 36.0][c] * light + f32::from(shine[c]) * 0.42).min(255.0) as u8);
        image::Rgba([r, g, b, 255])
    });
    let picture = renderer.picture("Écran du Reflectron", SIZE[0], SIZE[1], &picture);
    renderer.textures.keep(GLASS, picture);
}

/// Prépare l'appareil : sans son verre de miroir, et éclairé.
///
/// Le modèle porte trois lampes que le moteur allume pour ce menu. Ici, il est dessiné sans
/// éclairage, comme les autres machines — celui de la cellule n'arrive pas là —, et ces lampes sont
/// cuites dans les couleurs de ses sommets.
fn furnish(device: &mut Machine) {
    /// La direction des lampes, leur force et leur couleur : une claire en haut à gauche, une
    /// chaude à droite.
    const LAMPS: [([f32; 3], [f32; 3]); 2] = [([-0.45, -0.62, 0.64], [0.42, 0.42, 0.38]), ([0.75, -0.6, -0.1], [0.2, 0.15, 0.1])];
    const AMBIENT: f32 = 0.07;
    device.prepare(|path, indices, vertices| {
        let texture = path.to_ascii_lowercase();
        if texture.contains("glare") {
            // Le reflet du verre s'ajoute à l'écran qu'il couvre : on dessine les deux d'un coup.
            *path = GLASS.to_string();
            vertices.iter_mut().for_each(|v| v.color = [255; 4]);
        } else if texture.contains("screen") {
            // L'écran, donc, et le verre du miroir.
            indices.clear();
        } else if texture.contains("nv_reflectron") {
            // Une plaque ferme l'anneau, à 2,3 unités devant, et le dos de l'appareil à 3,6
            // derrière. Elle passe sous l'anneau et s'arrête à son bord extérieur, où la façade
            // commence : on la reconnaît à ce qu'elle est plate et n'en sort pas.
            let (center, half) = Frame::MIRROR;
            let inside = |[x, _, z]: [f32; 3]| ((x - center[0]) / half[0]).powi(2) + ((z - center[1]) / half[1]).powi(2);
            let behind = |t: &&[u32; 3]| {
                let corners = t.map(|i| vertices[i as usize]);
                let flat = corners.iter().all(|v| v.normal[1].abs() > 0.9 && v.position[1] > -2.6);
                let middle = std::array::from_fn(|axis| corners.iter().map(|v| v.position[axis]).sum::<f32>() / 3.0);
                middle[1] > 0.0 && inside(middle) < 3.0
                    || flat && corners.iter().all(|v| inside(v.position) < 1.2)
            };
            let kept = indices.as_chunks::<3>().0.iter().filter(|t| !behind(t));
            let kept: Vec<u32> = kept.flatten().copied().collect();
            *indices = kept;
            for vertex in vertices {
                let n = vertex.normal;
                let length = n.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
                for channel in 0..3 {
                    let light: f32 = LAMPS.iter()
                        .map(|(to, color)| color[channel] * (0..3).map(|a| to[a] * n[a]).sum::<f32>().max(0.0) / length)
                        .sum();
                    vertex.color[channel] = (f32::from(vertex.color[channel]) * (AMBIENT + light).min(1.0)) as u8;
                }
            }
        }
    });
}

impl App {
    /// Ouvre le Reflectron. Rend `false` si le squelette ou le record du joueur manque : la
    /// quête reprend alors comme avant.
    pub(crate) fn open_reflectron(&mut self, quest: bool) -> bool {
        self.show_reflectron(quest, None)
    }

    pub(crate) fn show_reflectron(&mut self, quest: bool, edit: Option<reflectron::Edit>) -> bool {
        if self.mirror.is_some() {
            return true;
        }
        let Some(vfs) = self.vfs.clone() else { return false };
        let contents = self.scene.contents.clone();
        let appearance = self.character.appearance.clone().or_else(|| {
            let mut appearance = Appearance::of_player(&contents)?;
            // `SexChange` a pu passer avant : le réveil le décide.
            appearance.female |= self.scene.machine.player().female;
            Some(appearance)
        });
        let Some(appearance) = appearance else {
            eprintln!("[Reflectron] Le plugin ne déclare pas le joueur.");
            return false;
        };
        let Some(rig) = Rig::load(&vfs) else {
            eprintln!("[Reflectron] Squelette illisible.");
            return false;
        };
        let controls = vfs.read(r"facegen\si.ctl").ok().and_then(|bytes| Controls::read(&bytes)).unwrap_or_else(|| {
            eprintln!("[Reflectron] facegen\\si.ctl illisible : pas de curseurs.");
            Controls::default()
        });
        let Some(renderer) = self.renderer.as_mut() else { return false };
        let mut parts = self.mirror_parts.take().unwrap_or_else(|| {
            let settings = crate::render::world::game_settings(&vfs);
            let device = Machine::load(&vfs, DEVICE, settings.get("General", "sLanguage"));
            if let Err(e) = &device {
                eprintln!("[Reflectron] Appareil illisible, le menu se passe de lui : {e}");
            }
            let mut device = device.ok();
            if let Some(device) = &mut device {
                furnish(device);
            }
            Parts { bust: Bust::new(), device }
        });
        glass(&vfs, renderer);
        let camera = renderer.camera();
        let saved = (camera.position, camera.yaw.to_degrees(), camera.pitch.to_degrees(), camera.fovy.to_degrees());

        // La pièce d'où l'on vient, sans le HUD, floue.
        renderer.set_interface(&ui::DrawList::default());
        let [width, height] = ui::canvas_size(renderer.size.width, renderer.size.height);
        let aspect = width / height.max(1.0);
        let size = ((ROOM_SIZE as f32 * aspect) as u32, ROOM_SIZE);
        let sharp = renderer.render_to_image(size.0, size.1)
            .inspect_err(|e| eprintln!("[Reflectron] Arrière-plan indisponible : {e}"));
        let mut origin = self.player.feet;
        // Sous le sol, et à côté du testeur de VIGUEUR : les deux ne s'ouvrent jamais ensemble,
        // mais rien ne doit dépasser de l'un dans l'autre.
        origin[2] -= DEPTH;
        origin[0] += 1_000.0;
        let mut room = None;
        if parts.device.is_some()
            && let Ok(sharp) = sharp
            && let Some(sharp) = image::RgbaImage::from_raw(size.0, size.1, sharp)
        {
            let soft = image::imageops::blur(&sharp, ROOM_BLUR);
            let picture = renderer.picture("Pièce derrière le Reflectron", size.0, size.1, &soft);
            room = Some((picture, aspect));
        }
        println!("[Reflectron] Ouvert.");
        let mut state = Reflectron::new(appearance, controls, quest);
        if let Some(saved) = edit {
            state.resume(&contents, saved);
        }
        self.mirror = Some(Mirror {
            state,
            parts,
            rig,
            built: None,
            room,
            owner: 0,
            origin,
            camera: saved,
            framed: None,
            turn: TURN,
            zoom: 0.0,
            grip: None,
            cursor: self.cursor,
            held: 0.0,
        });
        self.audio.play_interface("uimenuok");
        self.set_mouse_capture(false);
        self.tick_reflectron(0.0);
        true
    }

    /// Une image du Reflectron : la tête refaite si l'apparence a changé, l'appareil, la caméra.
    pub(crate) fn tick_reflectron(&mut self, dt: f32) {
        self.repeat_reflectron_key(dt);
        let Some(mirror) = self.mirror.as_mut() else { return };
        let Some(renderer) = self.renderer.as_mut() else { return };
        let Some(vfs) = self.vfs.clone() else { return };
        let contents = self.scene.contents.clone();
        if mirror.built.as_ref() != Some(&mirror.state.appearance) {
            // La cellule n'éclaire pas jusqu'ici : la tête a ses lampes, une claire du côté de
            // l'écran et une plus chaude de l'autre.
            renderer.set_lights(lamps(mirror.origin, &mirror.parts.bust));
            if let Some(actor) = mirror.state.appearance.actor(&contents) {
                let owner = crate::render::face::register_player(actor.clone());
                mirror.parts.bust.rebuild(&vfs, &contents, &mirror.rig, &actor, owner);
                // Un curseur qu'on fait glisser compose une peau par image : l'ancienne s'en va.
                let old = std::mem::replace(&mut mirror.owner, owner);
                renderer.textures.forget(|path| crate::render::face::is_skin_of(old, path));
            }
            mirror.framed = None;
            mirror.built = Some(mirror.state.appearance.clone());
        }
        let Parts { bust, device } = &mut mirror.parts;
        let local = eye_of(bust, mirror.zoom);
        let [width, height] = ui::canvas_size(renderer.size.width, renderer.size.height);
        let frame = Frame::new(width, height);
        // La tête vient d'être lue, ou la molette l'a rapprochée : le panneau suit la caméra.
        if let Some((picture, aspect)) = &mirror.room
            && mirror.framed != Some(local)
        {
            let depth = Frame::DISTANCE + ROOM_BEHIND;
            let tall = (frame.field() / 2.0).to_radians().tan() * depth;
            // Le trou : l'ovale agrandi d'autant que le panneau est plus loin, et un bord.
            let (center, half) = Frame::MIRROR;
            let side = |axis: usize, way: f32| {
                (center[axis] + way * (half[axis] + 1.0) - Frame::CENTER[axis]) * depth / Frame::DISTANCE
            };
            let hole = [side(0, -1.0), side(0, 1.0), side(1, -1.0), side(1, 1.0)];
            bust.set_room(picture.clone(), local, depth, [tall * aspect * 1.02, tall * 1.02], hole);
            mirror.framed = Some(local);
        }
        bust.show(renderer, &vfs, &contents, mirror.origin, mirror.turn);
        let eye: [f32; 3] = std::array::from_fn(|a| mirror.origin[a] + local[a]);
        if let Some(device) = device {
            // La façade regarde −Y dans son fichier : on la retourne vers la caméra, qui regarde
            // elle-même vers −Y. La molette avance la caméra vers la tête : l'appareil la suit.
            let at = [eye[0] + Frame::CENTER[0], eye[1] - Frame::DISTANCE, eye[2] - Frame::CENTER[1]];
            let (lamps, radius) = Frame::LAMPS;
            // Le halo du bouton de la page ouverte ; les autres sont éteints.
            let lamp = lamps[mirror.state.page.tab()];
            device.conceal(|texture, middle| {
                let lit = (middle[0] - lamp[0]).abs() < radius && (middle[2] - lamp[1]).abs() < radius;
                texture.to_ascii_lowercase().contains("glow").then_some(!lit)
            });
            let pose = device.rest();
            let shown = device.shown(&|_| false);
            device.show(renderer, &vfs, &pose, &shown, at, std::f32::consts::PI);
        }
        renderer.set_field_of_view(frame.field());
        renderer.set_camera_pose(eye, -90.0, 0.0);
    }

    pub(crate) fn reflectron_view(&self) -> Option<ReflectronView> {
        Some(self.mirror.as_ref()?.state.view(&self.scene.contents))
    }

    /// Une touche, tant que le Reflectron est ouvert. Rend `true` s'il l'est.
    ///
    /// Les flèches haut et bas changent de ligne, gauche et droite poussent un curseur, Entrée
    /// choisit, Retour arrière ou Échap reviennent, et `A` (le Q d'un clavier AZERTY) ou Tab passent
    /// à la suite.
    pub(crate) fn reflectron_key(&mut self, code: KeyCode) -> bool {
        let Some(mirror) = self.mirror.as_mut() else { return false };
        let contents = self.scene.contents.clone();
        let row = mirror.state.cursor;
        mirror.held = 0.0;
        let outcome = match code {
            KeyCode::ArrowUp | KeyCode::KeyW => mirror.state.move_cursor(&contents, -1),
            KeyCode::ArrowDown | KeyCode::KeyS => mirror.state.move_cursor(&contents, 1),
            KeyCode::ArrowLeft => mirror.state.nudge(&contents, row, -1.0),
            KeyCode::ArrowRight => mirror.state.nudge(&contents, row, 1.0),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space | KeyCode::KeyE => mirror.state.press(&contents, row),
            KeyCode::Backspace | KeyCode::Escape => mirror.state.back(&contents),
            KeyCode::KeyA | KeyCode::Tab => mirror.state.next(&contents),
            KeyCode::F2 => {
                self.screenshot();
                return true;
            }
            _ => Outcome::Nothing,
        };
        self.reflectron_outcome(outcome);
        true
    }

    /// Une flèche tenue sur un curseur le fait courir, après un temps d'arrêt.
    fn repeat_reflectron_key(&mut self, dt: f32) {
        const DELAY: f32 = 0.35;
        const PERIOD: f32 = 0.05;
        let way = f32::from(self.pressed.contains(&KeyCode::ArrowRight)) - f32::from(self.pressed.contains(&KeyCode::ArrowLeft));
        let Some(mirror) = self.mirror.as_mut() else { return };
        if way == 0.0 {
            mirror.held = 0.0;
            return;
        }
        mirror.held += dt;
        if mirror.held > DELAY {
            mirror.held -= PERIOD;
            let row = mirror.state.cursor;
            _ = mirror.state.nudge(&self.scene.contents, row, way);
        }
    }

    /// Un clic sur le Reflectron, à l'endroit que désigne `code` : voir [`Hot`].
    pub(crate) fn reflectron_press(&mut self, code: usize) -> bool {
        let cursor = self.cursor;
        let Some(mirror) = self.mirror.as_mut() else { return false };
        let contents = self.scene.contents.clone();
        let state = &mut mirror.state;
        mirror.cursor = cursor;
        // Un dixième de la course quand on clique la barre.
        let jump = |state: &Reflectron, row| state.slider_of(&contents, row).map_or(0.0, |s| (s.steps() / 10.0).ceil());
        let outcome = match Hot::from_code(code) {
            Hot::Row(row) => state.press(&contents, row),
            Hot::Less(row) => state.nudge(&contents, row, -1.0),
            Hot::More(row) => state.nudge(&contents, row, 1.0),
            Hot::Down(row) => state.nudge(&contents, row, -jump(state, row)),
            Hot::Up(row) => state.nudge(&contents, row, jump(state, row)),
            Hot::Grip(row) => {
                state.cursor = row;
                mirror.grip = state.slider_of(&contents, row).map(|slider| Grip::Slider(row, slider.value));
                Outcome::Nothing
            }
            Hot::Mirror => {
                mirror.grip = Some(Grip::Head);
                Outcome::Nothing
            }
            Hot::Tab(tab) => match Page::TABS.get(tab) {
                Some(&page) => state.open(&contents, page),
                None => Outcome::Nothing,
            },
            Hot::Back => state.back(&contents),
            Hot::Next => state.next(&contents),
        };
        self.reflectron_outcome(outcome);
        true
    }

    /// La souris a bougé : elle fait tourner la tête, glisser un curseur, ou survole une ligne.
    pub(crate) fn reflectron_hover(&mut self) {
        let hot = self.menu.talk_at(self.cursor).map(Hot::from_code);
        let Some(mirror) = self.mirror.as_mut() else { return };
        let dx = self.cursor[0] - std::mem::replace(&mut mirror.cursor, self.cursor)[0];
        match &mut mirror.grip {
            Some(Grip::Head) => mirror.turn = (mirror.turn - dx * 0.4).rem_euclid(360.0),
            Some(Grip::Slider(row, value)) => {
                let Some(renderer) = self.renderer.as_ref() else { return };
                let [width, height] = ui::canvas_size(renderer.size.width, renderer.size.height);
                let (_, scale) = Frame::new(width, height).panel();
                // La barre fait la moitié de la ligne, 160 unités du menu.
                if let Some(slider) = mirror.state.slider_of(&self.scene.contents, *row) {
                    *value = (*value + dx / (160.0 * scale) * (slider.high - slider.low)).clamp(slider.low, slider.high);
                    _ = mirror.state.slide(&self.scene.contents, *row, *value);
                }
            }
            None => match hot {
                Some(Hot::Row(row) | Hot::Less(row) | Hot::More(row) | Hot::Down(row) | Hot::Up(row) | Hot::Grip(row))
                    if row != mirror.state.cursor =>
                {
                    mirror.state.cursor = row;
                    self.audio.play_interface("uimenufocus");
                }
                _ => {}
            },
        }
    }

    pub(crate) fn reflectron_release(&mut self) {
        if let Some(mirror) = self.mirror.as_mut() {
            mirror.grip = None;
        }
    }

    /// La molette : sur le miroir, elle rapproche la tête ; ailleurs, elle parcourt la liste.
    pub(crate) fn reflectron_wheel(&mut self, amount: f32) -> bool {
        let over = self.menu.talk_at(self.cursor).map(Hot::from_code);
        let Some(mirror) = self.mirror.as_mut() else { return false };
        if over == Some(Hot::Mirror) {
            mirror.zoom = (mirror.zoom + amount * 0.15).clamp(-1.0, 1.0);
        } else if amount != 0.0 {
            _ = mirror.state.move_cursor(&self.scene.contents, -amount.signum() as i32);
        }
        true
    }

    fn reflectron_outcome(&mut self, outcome: Outcome) {
        let sound = match outcome {
            Outcome::Nothing => return,
            Outcome::Done => return self.close_reflectron(),
            Outcome::Moved => "uimenufocus",
            Outcome::Opened | Outcome::Changed => "uimenuok",
            Outcome::Closed => "uimenuprevnext",
        };
        self.audio.play_interface(sound);
    }

    /// Valide le Reflectron : le visage passe sur la fiche et dans la machine à scripts, le
    /// regard revient où il était, et la quête reprend.
    fn close_reflectron(&mut self) {
        let Some(mut mirror) = self.mirror.take() else { return };
        let appearance = mirror.state.appearance.clone();
        println!("[Reflectron] Visage retenu : ethnie 0x{:08X}, {}.", appearance.race, if appearance.female { "femme" } else { "homme" });
        self.scene.machine.set_appearance(appearance.female, appearance.race);
        self.character.appearance = Some(appearance);
        if let Some(renderer) = self.renderer.as_mut() {
            mirror.parts.hide(renderer);
            renderer.textures.forget(|path| crate::render::face::is_skin_of(mirror.owner, path));
            let (position, yaw, pitch, field) = mirror.camera;
            renderer.set_field_of_view(field);
            renderer.set_camera_pose(position, yaw, pitch);
            renderer.set_lights(self.scene.lights_of(self.scene.here));
        }
        self.mirror_parts = Some(mirror.parts);
        self.audio.play_interface("uimenuok");
        if mirror.state.quest {
            self.scene.machine.menu_closed(ScriptMenu::Race);
        }
        self.after_talk(true);
    }
}

/// Les lampes du miroir. Le buste regarde vers +Y ; sa droite à l'image est −X.
fn lamps(origin: [f32; 3], bust: &Bust) -> Vec<SceneLight> {
    let lamp = |offset: [f32; 3], color: [f32; 3]| SceneLight {
        position: std::array::from_fn(|a| origin[a] + bust.head[a] + offset[a]),
        radius: 105.0,
        color,
        falloff: 1.0,
        flicker: 0.0,
        flicker_speed: 0.0,
        phase: 0.0,
        form: 0,
    };
    vec![lamp([14.0, 50.0, 48.0], [0.5, 0.38, 0.3]), lamp([-60.0, 10.0, 20.0], [0.3, 0.14, 0.1])]
}

/// D'où l'on regarde, dans le repère du buste : le visage tombe un peu au-dessus du milieu de
/// l'ovale. Le buste regarde vers +Y ; la caméra se tient devant lui, sa droite est donc −X.
fn eye_of(bust: &Bust, zoom: f32) -> [f32; 3] {
    let distance = FACE_DISTANCE - zoom * FACE_ZOOM;
    let far = distance / Frame::DISTANCE;
    let right = (Frame::MIRROR.0[0] + FACE_SIDE - Frame::CENTER[0]) * far;
    let up = (Frame::MIRROR.0[1] + FACE_LIFT - Frame::CENTER[1]) * far;
    let face: [f32; 3] = std::array::from_fn(|a| bust.head[a] + FACE[a]);
    [face[0] + right, face[1] + distance, face[2] - up]
}

/// Rien de l'appareil ne passe devant la tête : aucun rayon de l'œil par l'ovale ne le touche.
#[test]
#[ignore = "demande les données du jeu"]
fn installed_reflectron_mirror_is_open() {
    let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
    let mut device = Machine::load(&vfs, DEVICE, None).unwrap();
    furnish(&mut device);
    let eye = [Frame::CENTER[0], -Frame::DISTANCE, Frame::CENTER[1]];
    let (center, half) = Frame::MIRROR;
    let mut hits = Vec::new();
    device.prepare(|name, indices, vertices| {
        for turn in 0..24 {
            for reach in [0.3f32, 0.6, 0.85, 0.95] {
                let (sin, cos) = (turn as f32 * std::f32::consts::TAU / 24.0).sin_cos();
                let to = [center[0] + cos * reach * half[0] - eye[0], -2.6 - eye[1], center[1] + sin * reach * half[1] - eye[2]];
                for t in indices.as_chunks::<3>().0 {
                    let [a, b, c] = t.map(|i| vertices[i as usize].position);
                    if let Some(far) = crate::game::collision::ray_triangle(eye, to, a, b, c) {
                        hits.push(format!("{turn} {reach} y {:.1} {name} {a:.1?} {b:.1?} {c:.1?}", eye[1] + far * to[1]));
                    }
                }
            }
        }
    });
    assert!(hits.is_empty(), "{} : {:#?}", hits.len(), &hits[..hits.len().min(40)]);
}
