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
}

/// Quelqu'un qui n'a rien à faire, et la place où il est assis.
#[derive(Debug, Clone, Copy)]
pub struct Idler {
    pub reference: u32,
    pub seat: Option<people::SeatKind>,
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
        if who.presence != people::Presence::Here || self.outfits[who.body].parts.is_empty() {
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

    /// Sur quelle place cet habitant est assis, s'il l'est pour de bon.
    pub fn seat_of(&self, reference: u32) -> Option<people::SeatKind> {
        self.seat_kind(self.resident(reference)?)
    }

    fn seat_kind(&self, person: usize) -> Option<people::SeatKind> {
        let sitting = self.crowd.people()[person].sitting?;
        (sitting.stage == people::SitStage::Seated).then_some(())?;
        Some(self.crowd.seats().get(sitting.seat)?.kind)
    }

    /// Les humains en scène, immobiles et les mains libres, qui ne jouent aucun geste.
    pub fn idlers(&self) -> Vec<Idler> {
        self.crowd
            .on_stage()
            .iter()
            .filter(|&&person| {
                let who = &self.crowd.people()[person];
                let settled = who.sitting.is_none_or(|s| s.stage == people::SitStage::Seated);
                who.presence == people::Presence::Here && who.speed < 1.0 && settled && self.rig_of(person).human
                    && self.animators.get(person).is_some_and(|(a, _)| !a.gesturing() && !a.holding())
            })
            .map(|&person| Idler { reference: self.crowd.people()[person].reference, seat: self.seat_kind(person) })
            .collect()
    }

    /// Les bruits que les gestes ont commandés depuis le dernier appel.
    pub fn take_noises(&mut self) -> Vec<([f32; 3], String)> {
        std::mem::take(&mut self.repertoire.noises)
    }

    /// Avance les gestes de cet habitant. Un objet quitte la main avec le geste qui l'y a mis.
    pub(super) fn step_gestures(&mut self, person: usize, dt: f32) {
        let Some((animator, _)) = self.animators.get_mut(person) else { return };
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
