//! Le testeur de VIGUEUR : ce que le joueur règle de ses S.P.E.C.I.A.L. chez Doc Mitchell.
//!
//! Ce module tient l'état du menu — la page affichée, les sept valeurs, les points à placer —
//! et dit au rendu quelle séquence jouer et quelles textures poser. Il ne dessine rien : la
//! machine elle-même est dans `render::machine`.
//!
//! **Les pages.** Neuf, dans l'ordre du jeu : la page d'accueil (« Évaluez votre… »), les sept
//! attributs, puis la revue (« Examinons ça »), qui les récapitule avec un bouton `+` et un
//! bouton `-` chacun. Le modèle relie chaque page à sa voisine par une séquence nommée, et les
//! noms ne disent rien de ce qu'elles font : ce sont les seize noms d'animation génériques du
//! moteur (`Forward`, `Holster`, `JumpLand`…), recyclés. La table [`FORWARD`] / [`BACKWARD`]
//! vient de la lecture des pistes : chaque séquence ne fait pivoter que les cartes des deux
//! pages qu'elle relie (`Att_`, `S_`… `L_`, `PB-Review_`).
//!
//! **Les valeurs.** Le jeu part de 5 partout et laisse 5 points à placer : 40 en tout, chaque
//! attribut entre 1 et 10. C'est la règle du `SPECIALBOOKMENU` d'origine, que la machine
//! applique en refusant le `+` quand il ne reste rien et le `-` à 1.

/// Nombre de pages : accueil, sept attributs, revue.
pub const PAGES: usize = 9;
/// La page de revue.
pub const REVIEW: usize = 8;
/// Total des sept attributs à la création.
pub const TOTAL: u8 = 40;

/// Séquence qui passe de la page `p` à `p + 1`.
pub const FORWARD: [&str; 8] =
    ["Forward", "Backward", "Left", "Right", "FastForward", "FastBackward", "FastLeft", "FastRight"];
/// Séquence qui passe de la page `p + 1` à `p`.
pub const BACKWARD: [&str; 8] =
    ["AimUp", "Aim", "Holster", "JumpLand", "JumpLoop", "JumpStart", "TurnRight", "TurnLeft"];

/// Le nom anglais de chaque attribut tel que le modèle l'écrit dans ses nœuds
/// (`Index_StrengthPointVal`, `PB-Strength_01`…).
pub const NODE_NAMES: [&str; 7] =
    ["Strength", "Perception", "Endurance", "Charisma", "Intelligence", "Agility", "Luck"];

/// Un geste du joueur sur la machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Next,
    Previous,
    Increase,
    Decrease,
    /// Sur la revue : l'attribut au-dessus, ou en dessous.
    IndexUp,
    IndexDown,
    /// Valider et refermer.
    Done,
}

/// Ce qu'un geste a produit, pour le son et pour l'appelant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    /// Une page tourne.
    Turned,
    /// Une valeur a changé.
    Changed,
    /// Le geste était refusé : plus de points, valeur au plancher, première page…
    Refused,
    /// Le joueur valide : l'appelant referme le menu et recopie les valeurs.
    Done,
}

/// Une page en train de tourner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    /// Nom de la séquence, à chercher dans le modèle.
    pub sequence: &'static str,
    /// Temps écoulé depuis le début de la séquence, en secondes.
    pub time: f32,
    /// La page où l'on arrive.
    pub to: usize,
}

/// L'état du menu.
#[derive(Clone, Debug)]
pub struct Vigor {
    /// La page affichée, ou celle d'où l'on part si une page tourne.
    pub page: usize,
    pub values: [u8; 7],
    /// L'attribut choisi sur la revue.
    pub index: usize,
    pub turning: Option<Turn>,
    /// Gestes reçus pendant qu'une page tournait, joués ensuite : taper trois fois « page
    /// suivante » avance de trois pages, comme sur la vraie machine.
    queued: Vec<Input>,
}

/// Revenir sur une page stable, sans rejouer l'animation ni les touches
/// en attente : la dernière pourrait à elle seule refermer le testeur.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Edit {
    values: [u8; 7],
    page: usize,
    index: usize,
}

impl Vigor {
    pub(crate) fn edit(&self) -> Edit {
        Edit {
            values: self.values,
            page: self.turning.map_or(self.page, |turn| turn.to),
            index: self.index,
        }
    }

    pub(crate) fn resume(initial: [u8; 7], edit: Edit) -> Self {
        let mut state = Self::new(initial);
        let total = |values: [u8; 7]| values.into_iter().map(u16::from).sum::<u16>();
        if edit.values.iter().all(|v| (1..=10).contains(v))
            && total(edit.values) <= total(state.values).max(u16::from(TOTAL))
        {
            state.values = edit.values;
        }
        state.page = edit.page.min(REVIEW);
        state.index = edit.index.min(6);
        state
    }

    /// Ouvre le menu sur les valeurs actuelles du personnage.
    pub fn new(values: [u8; 7]) -> Self {
        Self {
            page: 0,
            values: values.map(|v| v.clamp(1, 10)),
            index: 0,
            turning: None,
            queued: Vec::new(),
        }
    }

    /// Points encore à placer.
    pub fn remaining(&self) -> u8 {
        let spent: u16 = self.values.iter().map(|&v| u16::from(v)).sum();
        u16::from(TOTAL).saturating_sub(spent) as u8
    }

    /// L'attribut que les touches `+` / `-` règlent : celui de la page, ou celui choisi sur la
    /// revue. Aucun sur la page d'accueil.
    pub fn attribute(&self) -> Option<usize> {
        match self.page {
            1..=7 => Some(self.page - 1),
            REVIEW => Some(self.index),
            _ => None,
        }
    }

    /// Les boutons des autres pages restent dans le modèle, retournés ou derrière la page
    /// visible. Un clic sur eux ou pendant une transition ne commande pas la page suivante.
    pub fn click(&mut self, button: &str) -> Outcome {
        if self.turning.is_some() {
            return Outcome::Nothing;
        }
        let input = match button {
            "LookInside_Btn" if self.page == 0 => Input::Next,
            "P1_LT_Btn" if self.page > 0 => Input::Previous,
            "P1_RT_Btn" if self.page > 0 => Input::Next,
            "P1_Increase_Btn" if self.page > 0 => Input::Increase,
            "P1_Decrease_Btn" if self.page > 0 => Input::Decrease,
            "AllDone_Btn" if self.page == REVIEW => Input::Done,
            _ if self.page == REVIEW => {
                let Some(name) = button.strip_prefix("Index_") else { return Outcome::Nothing };
                let (attribute, input) = if let Some(a) = name.strip_suffix("Increase_Btn") {
                    (a, Input::Increase)
                } else if let Some(a) = name.strip_suffix("Decrease_Btn") {
                    (a, Input::Decrease)
                } else {
                    return Outcome::Nothing;
                };
                let Some(index) = NODE_NAMES.iter().position(|&n| n == attribute) else { return Outcome::Nothing };
                self.index = index;
                input
            }
            _ => return Outcome::Nothing,
        };
        self.input(input)
    }

    /// Applique un geste.
    pub fn input(&mut self, input: Input) -> Outcome {
        if self.turning.is_some() {
            if matches!(input, Input::Next | Input::Previous) && self.queued.len() < PAGES {
                self.queued.push(input);
            }
            return Outcome::Nothing;
        }
        match input {
            Input::Next if self.page + 1 < PAGES => self.turn(self.page + 1),
            Input::Previous if self.page > 0 => self.turn(self.page - 1),
            // Au bout de la revue, « suivant » valide : c'est le bouton « C'est tout ».
            Input::Next if self.page == REVIEW => Outcome::Done,
            Input::Next | Input::Previous => Outcome::Refused,
            Input::Increase | Input::Decrease => {
                let Some(attribute) = self.attribute() else { return Outcome::Refused };
                let value = &mut self.values[attribute];
                let up = input == Input::Increase;
                let allowed = match up {
                    true => *value < 10 && self.remaining() > 0,
                    false => *value > 1,
                };
                if !allowed {
                    return Outcome::Refused;
                }
                let value = &mut self.values[attribute];
                *value = if up { *value + 1 } else { *value - 1 };
                Outcome::Changed
            }
            Input::IndexUp | Input::IndexDown if self.page == REVIEW => {
                self.index = match input {
                    Input::IndexUp => (self.index + 6) % 7,
                    _ => (self.index + 1) % 7,
                };
                Outcome::Changed
            }
            Input::IndexUp | Input::IndexDown => Outcome::Refused,
            Input::Done => Outcome::Done,
        }
    }

    fn turn(&mut self, to: usize) -> Outcome {
        let sequence = match to > self.page {
            true => FORWARD[self.page],
            false => BACKWARD[to],
        };
        self.turning = Some(Turn { sequence, time: 0.0, to });
        Outcome::Turned
    }

    /// Fait avancer la page qui tourne. `length` donne la durée d'une séquence par son nom.
    /// Rend la séquence achevée pendant ce pas, que l'appelant pose pour de bon.
    pub fn advance(&mut self, dt: f32, length: impl Fn(&str) -> f32) -> Option<&'static str> {
        let turn = self.turning.as_mut()?;
        turn.time += dt;
        if turn.time < length(turn.sequence) {
            return None;
        }
        let done = turn.sequence;
        self.page = turn.to;
        self.turning = None;
        if !self.queued.is_empty() {
            let next = self.queued.remove(0);
            self.input(next);
        }
        Some(done)
    }

    /// La texture d'un chiffre du testeur : `bbnumber0.dds` à `bbnumber10.dds`.
    pub fn digit(value: u8) -> String {
        format!("textures\\terminals\\BBNumber{}.dds", value.min(10))
    }

    /// Les textures que le moteur pose sur les pièces du modèle, nœud par nœud : les valeurs de
    /// la revue, les deux chiffres des points restants, et les boutons allumés.
    pub fn textures(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (number, name) in NODE_NAMES.iter().enumerate() {
            out.push((format!("Index_{name}PointVal"), Self::digit(self.values[number])));
            let selected = self.page == REVIEW && self.index == number;
            let state = if selected { "On" } else { "Off" };
            out.push((format!("Index_{name}Increase_Btn"), format!("textures\\terminals\\BBIncrease{state}.dds")));
            out.push((format!("Index_{name}Decrease_Btn"), format!("textures\\terminals\\BBDecrease{state}.dds")));
        }
        let remaining = self.remaining();
        // `Digit1` est le chiffre de gauche : les dizaines (mesuré sur une capture, où l'ordre
        // inverse affichait « 50 » pour cinq points).
        out.push(("P1_PointsRemainDigit1".into(), Self::digit(remaining / 10)));
        out.push(("P1_PointsRemainDigit2".into(), Self::digit(remaining % 10)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spending_points_respects_the_bounds() {
        let mut vigor = Vigor::new([5; 7]);
        assert_eq!(vigor.remaining(), 5);
        assert_eq!(vigor.input(Input::Increase), Outcome::Refused, "rien à régler sur l'accueil");
        vigor.page = 1;
        for _ in 0..5 {
            assert_eq!(vigor.input(Input::Increase), Outcome::Changed);
        }
        assert_eq!(vigor.values[0], 10);
        assert_eq!(vigor.input(Input::Increase), Outcome::Refused, "plafond à 10");
        vigor.page = 2;
        assert_eq!(vigor.input(Input::Increase), Outcome::Refused, "plus de points");
        for _ in 0..4 {
            vigor.input(Input::Decrease);
        }
        assert_eq!(vigor.values[1], 1);
        assert_eq!(vigor.input(Input::Decrease), Outcome::Refused, "plancher à 1");
        assert_eq!(vigor.remaining(), 4);
    }

    #[test]
    fn resume_after_a_turn_does_not_replay_the_next_key() {
        let mut before = Vigor::new([5; 7]);
        before.page = 1;
        before.input(Input::Increase);
        before.input(Input::Next);
        before.input(Input::Next);
        let bytes = serde_json::to_vec(&before.edit()).unwrap();
        let mut after = Vigor::resume([5; 7], serde_json::from_slice(&bytes).unwrap());
        assert_eq!(after.page, 2);
        assert_eq!(after.values[0], 6);
        assert_eq!(after.remaining(), 4);
        assert!(after.advance(10., |_| 0.).is_none());
        assert_eq!(after.input(Input::Decrease), Outcome::Changed);
        assert_eq!(after.values[1], 4);
    }

    #[test]
    fn resume_respects_the_point_budget_and_the_review_bounds() {
        let edit = Edit { values: [10; 7], page: usize::MAX, index: usize::MAX };
        let after = Vigor::resume([5; 7], edit);
        assert_eq!(after.values, [5; 7]);
        assert_eq!(after.attribute(), Some(6));
    }

    #[test]
    fn pages_turn_through_the_model_sequences() {
        let mut vigor = Vigor::new([5; 7]);
        assert_eq!(vigor.input(Input::Previous), Outcome::Refused);
        assert_eq!(vigor.input(Input::Next), Outcome::Turned);
        assert_eq!(vigor.turning.map(|t| t.sequence), Some("Forward"));
        // Deux gestes pendant que la page tourne : joués l'un après l'autre.
        vigor.input(Input::Next);
        vigor.input(Input::Next);
        assert_eq!(vigor.advance(2.0, |_| 1.3), Some("Forward"));
        assert_eq!(vigor.page, 1);
        assert_eq!(vigor.turning.map(|t| t.sequence), Some("Backward"));
        assert_eq!(vigor.advance(2.0, |_| 1.3), Some("Backward"));
        assert_eq!(vigor.advance(2.0, |_| 1.3), Some("Left"));
        assert_eq!(vigor.page, 3);
        vigor.input(Input::Previous);
        assert_eq!(vigor.turning.map(|t| t.sequence), Some("Holster"));
        vigor.advance(2.0, |_| 1.3);
        assert_eq!(vigor.page, 2);
    }

    #[test]
    fn clicks_only_act_on_the_page_in_view() {
        let mut v = Vigor::new([5; 7]);
        assert_eq!(v.click("P1_Increase_Btn"), Outcome::Nothing);
        assert_eq!(v.click("LookInside_Btn"), Outcome::Turned);
        assert_eq!(v.click("P1_RT_Btn"), Outcome::Nothing);
        v.advance(1.0, |_| 0.5);
        assert_eq!(v.page, 1);
        assert!(v.turning.is_none());
        assert_eq!(v.click("Index_LuckIncrease_Btn"), Outcome::Nothing);
        assert_eq!(v.click("AllDone_Btn"), Outcome::Nothing);
        assert_eq!(v.click("P1_Increase_Btn"), Outcome::Changed);
        assert_eq!(v.values, [6, 5, 5, 5, 5, 5, 5]);
        assert_eq!(v.click("P1_LT_Btn"), Outcome::Turned);
        assert_eq!(v.turning.unwrap().to, 0);
    }

    #[test]
    fn review_buttons_select_the_right_attribute_and_share_the_budget() {
        let mut v = Vigor::new([5; 7]);
        v.page = REVIEW;
        for (i, name) in NODE_NAMES.iter().enumerate() {
            assert_eq!(v.click(&format!("Index_{name}Decrease_Btn")), Outcome::Changed);
            assert_eq!((v.index, v.values[i]), (i, 4));
            assert_eq!(v.click(&format!("Index_{name}Increase_Btn")), Outcome::Changed);
        }
        for _ in 0..5 {
            v.input(Input::Increase);
        }
        assert_eq!(v.click("Index_StrengthIncrease_Btn"), Outcome::Refused);
        assert_eq!(v.values, [5, 5, 5, 5, 5, 5, 10]);
        assert_eq!(v.click("P1_Decrease_Btn"), Outcome::Changed);
        assert_eq!(v.values[0], 4);
        assert_eq!(v.click("Index_XIncrease_Btn"), Outcome::Nothing);
        assert_eq!(v.click("P1_RT_Btn"), Outcome::Done);
    }

    #[test]
    fn review_selects_then_validates() {
        let mut vigor = Vigor::new([5; 7]);
        vigor.page = REVIEW;
        vigor.input(Input::IndexUp);
        assert_eq!(vigor.attribute(), Some(6), "remonter depuis la Force mène à la Chance");
        vigor.input(Input::Increase);
        assert_eq!(vigor.values[6], 6);
        assert_eq!(vigor.input(Input::Next), Outcome::Done);
        let textures = vigor.textures();
        assert!(textures.contains(&("Index_LuckPointVal".into(), "textures\\terminals\\BBNumber6.dds".into())));
        assert!(textures.contains(&("P1_PointsRemainDigit1".into(), "textures\\terminals\\BBNumber0.dds".into())));
        assert!(textures.contains(&("P1_PointsRemainDigit2".into(), "textures\\terminals\\BBNumber4.dds".into())));
    }
}
