//! Les gestes des habitants : ce qu'un script leur commande, ce qu'ils font en parlant, et ce
//! qu'ils font quand ils n'ont rien à faire.
//!
//! Un geste se pose par-dessus la pose du moment, debout comme assis : l'animation ne pilote que
//! les os qu'elle cite, et le fondu d'entrée évite qu'une main saute. Certains gestes montrent un
//! objet (`ANIO`) : quand Doc tend le Reflectron, le modèle est accroché à sa main droite, mais
//! c'est la séquence elle-même qui le déplace dans cette main, par une piste au nom d'un nœud du
//! modèle (`##Dummy01_Reflectron01`) que le squelette ne connaît pas.

use super::*;
use crate::game::animator::Clip;
use crate::game::animator::Held;
use crate::game::gesture::Gesture;

/// L'objet qu'un geste met dans la main.
pub(super) struct Prop {
    pub(super) parts: Vec<usize>,
    /// L'os qui le porte, et les nœuds du modèle, que la séquence déplace.
    bone: usize,
    nodes: nif::Skeleton,
}

/// Un geste lu pour un squelette.
#[derive(Clone)]
pub(super) struct Act {
    clip: Arc<Clip>,
    prop: Option<Arc<Prop>>,
}

/// Ce que les habitants savent jouer, et ce qu'ils jouent.
#[derive(Default)]
pub(super) struct Repertoire {
    /// Par rang de squelette et par geste. `None` : sa séquence manque ou ne se lit pas.
    acts: HashMap<(usize, u32), Option<Act>>,
    /// L'objet en main de chacun, par numéro d'habitant.
    pub(super) props: HashMap<usize, Arc<Prop>>,
    /// Les bruits que les séquences viennent de commander, et d'où ils viennent.
    noises: Vec<([f32; 3], String)>,
    /// Ceux qu'un script fait regarder quelque chose, par référence.
    pub(super) gazes: HashMap<u32, u32>,
    /// L'état où l'on a mis le corps de chacun, et depuis combien de temps il est en scène.
    postures: HashMap<usize, (Option<Limp>, f32)>,
    /// Les séquences pour s'éteindre et se relever, par squelette et par chemin.
    poses: HashMap<(usize, String), Option<Arc<Clip>>>,
    /// Ceux qui basculent d'un bloc, faute de séquence, et où en est leur chute.
    pub(super) toppled: HashMap<usize, f32>,
}

/// Ce qu'on découvre dans cet état l'était déjà : les scripts éteignent leur robot à son `OnLoad`, une
/// image après que la pièce s'est montée, et le joueur n'a pas à voir la salle entière s'éteindre.
const ARRIVAL: f32 = 1.0;

/// Les séquences pour se relever, dans le dossier de chaque squelette. Leur première image est le corps
/// à terre. Le jeu les nomme de treize façons, jusqu'au centaure dont le nom porte une espace de trop. Les
/// 22 squelettes qui n'en ont pas — cazadors, rôdeurs, tourelles, hologrammes — basculent d'un bloc.
const GET_UP: [&str; 13] = [
    "mt_knockdownfaceup",
    "mtspecialidle_knockdownfaceup",
    "specialidle_knockdownfaceup",
    "specialidle_getupfaceup",
    "mtspecialidle_knockdownfaceright",
    "mtspecialidle_getupright",
    "specialidle_getupright",
    "specialidle_getup",
    "getupright",
    "getup",
    "mtspecialidle_getup",
    "specialidle_knockdowngetup",
    "specialidle_ getupright",
];

/// Quelqu'un qui n'a rien à faire, et la place où il est assis.
#[derive(Debug, Clone, Copy)]
pub struct Idler {
    pub reference: u32,
    pub seat: Option<people::SeatKind>,
    /// Le repère (`IDLM`) où il se tient.
    pub post: Option<u32>,
}

/// La séquence est dans le dossier de ce squelette.
fn plays(rig: &Rig, path: &str) -> bool {
    path.get(..rig.folder.len()).is_some_and(|head| head.eq_ignore_ascii_case(&rig.folder)) && path[rig.folder.len()..].starts_with('\\')
}

/// Un geste fait avec une arme en main : `2hrLoiter`, `3rdP_1HP_Search`. Le nom du fichier le dit, comme
/// pour tous les groupes d'animation du jeu.
///
/// Les gens d'ici gardent leur arme au râtelier tant qu'ils ne se battent pas, et ces gestes-là se
/// feraient avec un fusil invisible. On les passe : c'est une approximation.
fn needs_weapon(path: &str) -> bool {
    let name = path.rsplit('\\').next().unwrap_or(path).to_ascii_lowercase();
    ["1hp", "1hm", "1md", "1gt", "2hr", "2ha", "2hh", "2hl", "2hm"].iter().any(|stance| name.contains(stance))
}

impl Prop {
    /// Le repère où poser l'objet, le corps étant posé dans `world`.
    fn frame(&self, clip: &Clip, time: f32, world: &[nif::NifTransform]) -> nif::NifTransform {
        let hand = world[self.bone];
        let animation = &clip.animation;
        let mut pose: Vec<_> = self.nodes.bones.iter().map(|bone| bone.rest).collect();
        let Some(led) = animation.tracks.iter().find_map(|track| self.nodes.find(&track.bone)) else {
            return hand;
        };
        animation::overlay(&mut pose, &self.nodes, animation, animation.start + time);
        // La géométrie est rangée à sa place de repos : on défait celle-ci avant de poser l'autre.
        let moved = nif::NifTransform::combine(&self.nodes.to_world(&pose)[led], &self.nodes.rest_pose()[led].inverse());
        nif::NifTransform::combine(&hand, &moved)
    }
}

impl Cast {
    /// Fait jouer un geste à cet habitant. `ordered` : un script ou la réplique le demandent, et il
    /// ne cède pas la place à un geste que le moteur choisit de lui-même. Rend `false` s'il n'est
    /// pas en scène, si le jeu n'a pas ce geste, ou s'il en joue un qui passe avant.
    pub fn gesture(
        &mut self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        contents: &esm::EsmContents,
        reference: u32,
        idle: u32,
        ordered: bool,
    ) -> bool {
        let Some(person) = self.resident(reference) else { return false };
        let who = &self.crowd.people()[person];
        if who.presence != people::Presence::Here || who.limp.is_some() || who.rising || self.outfits[who.body].parts.is_empty() {
            return false;
        }
        if !ordered && self.animators.get(person).is_none_or(|(animator, _)| animator.obeying() || animator.out()) {
            return false;
        }
        let Some(record) = contents.gestures.idles.get(&idle) else { return false };
        let rank = self.outfits[who.body].rig;
        let act = match self.repertoire.acts.get(&(rank, idle)) {
            Some(act) => act.clone(),
            None => {
                let act = self.read_act(renderer, vfs, contents, rank, idle, &record.path);
                self.repertoire.acts.insert((rank, idle), act.clone());
                act
            }
        };
        let Some(act) = act else { return false };
        if let Some((animator, _)) = self.animators.get_mut(person) {
            animator.gesture(Gesture::new(act.clip, record.loops.1), ordered);
        }
        let before = self.repertoire.props.remove(&person).is_some();
        self.dirty |= before || act.prop.is_some();
        if let Some(prop) = act.prop {
            self.repertoire.props.insert(person, prop);
        }
        true
    }

    /// Ceux en scène que les scripts viennent de faire tomber, d'éteindre ou de ranimer : leur
    /// référence, leur état et le dossier de leurs séquences.
    pub fn changed_postures(&self) -> Vec<(u32, Option<Limp>, String)> {
        self.crowd
            .on_stage()
            .iter()
            .filter_map(|person| {
                let who = &self.crowd.people()[*person];
                let shown = self.repertoire.postures.get(person).and_then(|p| p.0);
                (who.presence == people::Presence::Here && who.limp != shown)
                    .then(|| (who.reference, who.limp, self.rig_of(*person).folder.clone()))
            })
            .collect()
    }

    /// Met le corps dans l'état voulu. `idle` : la séquence que le jeu a pour s'éteindre.
    pub fn set_posture(&mut self, vfs: &VirtualFileSystem, reference: u32, limp: Option<Limp>, idle: Option<&str>) {
        let Some(person) = self.resident(reference) else { return };
        let rank = self.outfits[self.crowd.people()[person].body].rig;
        let posture = self.repertoire.postures.entry(person).or_insert((None, 0.0));
        let at_once = posture.1 < ARRIVAL;
        posture.0 = limp;
        let held = match limp {
            None => None,
            Some(Limp::Still) => idle.and_then(|path| Some((self.read_pose(vfs, rank, path)?, Held::End))),
            Some(Limp::Down) => {
                let folder = self.rigs.list[rank].folder.clone();
                GET_UP
                    .iter()
                    .find_map(|name| self.read_pose(vfs, rank, &format!(r"{folder}\idleanims\{name}.kf")))
                    .map(|clip| (clip, Held::Start))
            }
        };
        if let Some((animator, _)) = self.animators.get_mut(person) {
            animator.release();
            if let Some((clip, held)) = held {
                animator.hold(Gesture::new(clip, 0), held, at_once);
            } else if limp == Some(Limp::Down) {
                self.repertoire.toppled.insert(person, if at_once { 1.0 } else { 0.0 });
            }
        }
    }

    fn read_pose(&mut self, vfs: &VirtualFileSystem, rank: usize, path: &str) -> Option<Arc<Clip>> {
        let key = (rank, path.to_ascii_lowercase());
        if let Some(clip) = self.repertoire.poses.get(&key) {
            return clip.clone();
        }
        let clip = animator::read_clip(vfs, &self.rigs.list[rank].skeleton, path).map(Arc::new);
        self.repertoire.poses.insert(key, clip.clone());
        clip
    }

    fn read_act(
        &mut self,
        renderer: &mut Renderer,
        vfs: &VirtualFileSystem,
        contents: &esm::EsmContents,
        rank: usize,
        idle: u32,
        path: &str,
    ) -> Option<Act> {
        let rig = &self.rigs.list[rank];
        let clip = Arc::new(animator::read_clip(vfs, &rig.skeleton, path)?);
        let prop = contents.gestures.props.get(&idle).and_then(|path| {
            let bytes = vfs.read(path).ok()?;
            let nodes = nif::parse_skeleton(&bytes).ok()?;
            let carrier = nif::parse(&bytes).ok()?.carrier?;
            let bone = rig.skeleton.find(&carrier)?;
            let mut pieces = arsenal::weapon_parts(renderer, vfs, contents, rig, rank, path);
            pieces.truncate(arsenal::WEAPON_SLOTS);
            for piece in &mut pieces {
                // Le rang d'après le dernier os : le repère de l'objet, ajouté à la pose.
                piece.hold = Hold::Rigid(rig.skeleton.bones.len());
            }
            println!("[Geste] {path} : {} pièce(s) dans {carrier}.", pieces.len());
            let first = self.parts.len();
            self.faces.parts.extend(pieces.iter().map(|_| None));
            self.parts.extend(pieces);
            Some(Arc::new(Prop { parts: (first..self.parts.len()).collect(), bone, nodes }))
        });
        Some(Act { clip, prop })
    }

    /// Celui-ci a fini de parler : son geste va vers sa fin au lieu de boucler.
    pub fn hush(&mut self, reference: u32) {
        if let Some(person) = self.resident(reference)
            && let Some((animator, _)) = self.animators.get_mut(person)
        {
            animator.hush();
        }
    }

    /// Joue-t-il un geste ?
    pub fn gesturing(&self, reference: u32) -> bool {
        self.resident(reference).is_some_and(|p| self.animators.get(p).is_some_and(|(a, _)| a.gesturing()))
    }

    /// Fait garder les yeux sur une référence, ou les rend à eux-mêmes si `at` vaut 0.
    pub fn look_at(&mut self, reference: u32, at: u32) {
        match at {
            0 => self.repertoire.gazes.remove(&reference),
            _ => self.repertoire.gazes.insert(reference, at),
        };
    }

    /// Un script lui fait-il regarder quelque chose ?
    pub fn gazing(&self, reference: u32) -> bool {
        self.repertoire.gazes.contains_key(&reference)
    }

    /// Sur quelle place cet habitant est assis, s'il l'est pour de bon.
    pub fn seat_of(&self, reference: u32) -> Option<people::SeatKind> {
        self.seat_kind(self.resident(reference)?)
    }

    fn seat_kind(&self, person: usize) -> Option<people::SeatKind> {
        let sitting = self.crowd.people()[person].sitting?;
        (sitting.stage == people::SitStage::Seated).then_some(())?;
        Some(self.crowd.seats().get(sitting.seat)?.kind)
    }

    /// Donne à la scène les repères posés dans sa zone, que son plan de marche relie aux chaises.
    pub(in crate::render) fn set_posts<'a>(&mut self, contents: &esm::EsmContents, references: impl IntoIterator<Item = &'a esm::Reference>) {
        let gestures = &contents.gestures;
        let rigs = &self.rigs.list;
        // L'éditeur pose parfois le repère un peu au-dessus du plancher.
        let floor = |at: [f32; 3]| {
            let height = self.navigation.locate(at).and_then(|triangle| self.navigation.step(triangle, at)).map(|(_, height)| height);
            [at[0], at[1], height.filter(|height| (height - at[2]).abs() < 64.0).unwrap_or(at[2])]
        };
        let posts: Vec<people::Post> = references
            .into_iter()
            .filter(|r| !r.initially_disabled)
            .filter_map(|r| {
                let pastime = gestures.markers.get(&r.base_id)?;
                let paths: Vec<&str> = pastime.idles.iter().filter_map(|id| Some(gestures.idles.get(id)?.path.as_str())).collect();
                Some(people::Post {
                    marker: r.base_id,
                    entry: floor(r.position),
                    yaw: r.rotation[2],
                    pause: gestures.halts.get(&r.form_id).copied(),
                    rigs: (0..rigs.len()).filter(|&rig| paths.iter().any(|path| plays(&rigs[rig], path))).collect(),
                    taken: false,
                })
            })
            // Les 13 repères sans geste, et ceux dont nul ici n'a le corps.
            .filter(|post| !post.rigs.is_empty())
            .collect();
        if !posts.is_empty() {
            println!("[World] {} repère(s) où s'occuper.", posts.len());
        }
        let bodies = self.outfits.iter().map(|outfit| outfit.rig).collect();
        self.crowd.set_posts(posts, bodies);
        self.crowd.set_bulks(self.outfits.iter().map(|outfit| self.rigs.list[outfit.rig].bulk).collect());
    }

    /// Ceux qui se tiennent à un repère : leur référence, le repère, et où ils sont.
    /// Et s'ils sont en plein geste.
    pub fn posted(&self) -> impl Iterator<Item = (u32, u32, [f32; 3], bool)> + '_ {
        let people = self.crowd.people();
        (0..people.len()).filter_map(|n| Some((people[n].reference, self.crowd.post_of(n)?, people[n].position, people[n].gesturing)))
    }

    /// Ce geste est-il fait pour ce corps, et pour des mains vides ?
    pub fn can_play(&self, reference: u32, path: &str) -> bool {
        self.resident(reference).is_some_and(|person| plays(self.rig_of(person), path)) && !needs_weapon(path)
    }

    /// Le dossier des séquences d'une créature en scène. Rien pour un humain.
    pub fn den_of(&self, reference: u32) -> Option<&str> {
        let rig = self.rig_of(self.resident(reference)?);
        (!rig.human).then_some(rig.folder.as_str())
    }

    /// Ceux en scène, immobiles et les mains libres, qui ne jouent aucun geste.
    pub fn idlers(&self) -> Vec<Idler> {
        self.crowd
            .on_stage()
            .iter()
            .filter(|&&person| {
                let who = &self.crowd.people()[person];
                let settled = who.sitting.is_none_or(|s| s.stage == people::SitStage::Seated);
                who.presence == people::Presence::Here && who.limp.is_none() && who.speed < 1.0 && settled
                    && !who.is_leaving_post()
                    && self.animators.get(person).is_some_and(|(a, _)| !a.gesturing() && !a.holding())
            })
            .map(|&person| Idler {
                reference: self.crowd.people()[person].reference,
                seat: self.seat_kind(person),
                post: self.crowd.post_of(person),
            })
            .collect()
    }

    /// Les bruits que les gestes ont commandés depuis le dernier appel.
    pub fn take_noises(&mut self) -> Vec<([f32; 3], String)> {
        std::mem::take(&mut self.repertoire.noises)
    }

    /// Avance les gestes de cet habitant. Un objet quitte la main avec le geste qui l'y a mis.
    pub(super) fn step_gestures(&mut self, person: usize, dt: f32) {
        let Some((animator, _)) = self.animators.get_mut(person) else { return };
        self.repertoire.postures.entry(person).or_insert((None, 0.0)).1 += dt;
        self.crowd.set_rising(person, animator.rising());
        // On ne part pas à genoux : le geste sans fin d'un repère s'achève avant le premier pas.
        let who = &self.crowd.people()[person];
        if who.is_leaving_post() || who.speed > 1.0 && !animator.obeying() {
            animator.hush();
        }
        self.crowd.set_gesturing(person, animator.gesturing());
        // Sans séquence pour se relever, le corps bascule d'un bloc, et se redresse de même.
        if let Some(progress) = self.repertoire.toppled.get_mut(&person) {
            let down = self.crowd.people()[person].limp == Some(Limp::Down);
            *progress = (*progress + if down { dt } else { -dt } / FALL).min(1.0);
            if *progress <= 0.0 {
                self.repertoire.toppled.remove(&person);
            }
        }
        let position = self.crowd.people()[person].position;
        for name in animator.step_gestures(dt) {
            self.repertoire.noises.push((position, name));
        }
        if !animator.gesturing() && self.repertoire.props.remove(&person).is_some() {
            self.dirty = true;
        }
    }

    /// Le repère de l'objet en main, la pose étant résolue dans `world`. L'identité sans objet.
    pub(super) fn prop_frame(&self, person: usize, world: &[nif::NifTransform]) -> nif::NifTransform {
        let playing = self.animators.get(person).and_then(|(animator, _)| animator.playing());
        match self.repertoire.props.get(&person).zip(playing) {
            Some((prop, gesture)) => prop.frame(&gesture.clip, gesture.time, world),
            None => nif::NifTransform::identity(),
        }
    }
}
