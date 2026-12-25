//! Les dialogues du plugin : les sujets (`DIAL`), leurs répliques (`INFO`) et les conditions
//! (`CTDA`) qui décident laquelle se dit.
//!
//! Le jeu ne range pas une conversation comme un arbre. Un sujet est une **liste ordonnée** de
//! répliques candidates, et le moteur dit la première dont toutes les conditions tiennent. C'est
//! cet ordre qui fait tout : les quinze répliques de `VCG01Intro` ne portent qu'une condition,
//! « le locuteur est Doc Mitchell », et c'est le drapeau « une seule fois » qui les fait défiler —
//! chaque `SayTo` tombe sur la première pas encore dite.
//!
//! Les conditions sont les mêmes que celles des paquets d'IA : un numéro de fonction du moteur,
//! deux paramètres et une comparaison. Mesuré sur les 59 664 conditions des répliques, une
//! poignée de fonctions en couvre l'essentiel — `GetIsID` (31 %), `GetIsVoiceType` (28 %),
//! `GetQuestVariable` (13 %) —, et c'est ce qui rend leur évaluation abordable bien avant que tout
//! le jeu soit simulé.

use std::collections::HashMap;

use super::{decode_string, f32_at, subrecords, u32_at};

/// Une comparaison de condition, telle que les trois bits hauts de `CTDA` la codent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compare {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Compare {
    pub fn holds(self, left: f32, right: f32) -> bool {
        match self {
            Compare::Equal => left == right,
            Compare::NotEqual => left != right,
            Compare::Greater => left > right,
            Compare::GreaterOrEqual => left >= right,
            Compare::Less => left < right,
            Compare::LessOrEqual => left <= right,
        }
    }
}

/// Ce à quoi la valeur de la fonction se compare.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Operand {
    Number(f32),
    /// Une variable globale, par FormID : 2 % des conditions comparent à un réglage du plugin
    /// plutôt qu'à une constante.
    Global(u32),
}

/// Sur qui la fonction s'évalue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOn {
    /// Le locuteur, pour une réplique ; le personnage, pour un paquet. 94 % des cas.
    Subject,
    /// Celui à qui l'on parle — presque toujours le joueur.
    Target,
    /// Une référence nommée par la condition.
    Reference(u32),
    CombatTarget,
    LinkedReference,
}

/// Une condition (`CTDA`, 28 octets ; 20 pour les 123 plus anciennes, qui ne disent pas sur qui elles
/// portent).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Condition {
    pub compare: Compare,
    /// Le drapeau « OU » : cette condition s'unit à la suivante au lieu de s'y ajouter.
    pub or: bool,
    pub operand: Operand,
    /// Le numéro de la fonction, sans le décalage de 0x1000 que portent les opcodes de script.
    pub function: u16,
    pub params: [u32; 2],
    pub run_on: RunOn,
}

/// Bits de l'octet de tête de `CTDA`.
const CTDA_OR: u8 = 0x01;
const CTDA_GLOBAL: u8 = 0x04;

/// Décode une condition, ou rien si le bloc est trop court.
///
/// Les vieilles conditions de vingt octets comptent autant que les autres : ce sont elles qui réservent
/// au joueur les gestes de `1stPersonHitReactions`. Écartées, elles les ouvraient à tout le monde, et un
/// ennemi touché à la jambe jouait la séquence d'une caméra, le bassin au ras du sol.
pub fn parse_condition(data: &[u8]) -> Option<Condition> {
    if data.len() < 20 {
        return None;
    }
    let head = data[0];
    let compare = match head >> 5 {
        0 => Compare::Equal,
        1 => Compare::NotEqual,
        2 => Compare::Greater,
        3 => Compare::GreaterOrEqual,
        4 => Compare::Less,
        _ => Compare::LessOrEqual,
    };
    let operand = match head & CTDA_GLOBAL != 0 {
        true => Operand::Global(u32_at(data, 4)),
        false => Operand::Number(f32_at(data, 4)),
    };
    let reference = data.get(24..28).map_or(0, |_| u32_at(data, 24));
    let run_on = match data.get(20..24).map_or(0, |_| u32_at(data, 20)) {
        1 => RunOn::Target,
        2 => RunOn::Reference(reference),
        3 => RunOn::CombatTarget,
        4 => RunOn::LinkedReference,
        _ => RunOn::Subject,
    };
    Some(Condition {
        compare,
        or: head & CTDA_OR != 0,
        operand,
        function: (u32_at(data, 8) & 0xFFFF) as u16,
        params: [u32_at(data, 12), u32_at(data, 16)],
        run_on,
    })
}

/// Toutes les conditions d'un record, dans l'ordre : l'ordre compte, à cause des « OU ».
pub fn parse_conditions(body: &[u8]) -> Vec<Condition> {
    subrecords(body)
        .filter(|&(sig, _)| sig == b"CTDA")
        .filter_map(|(_, data)| parse_condition(data))
        .collect()
}

/// Les conditions qu'une quête pose sur toutes ses répliques. Celles qui suivent une étape ou un
/// objectif n'appartiennent qu'à eux.
///
/// 92 des 436 quêtes en ont, et 6 957 des 23 247 répliques en dépendent. Les répliques d'ED-E n'en
/// portent aucune elles-mêmes : c'est leur quête qui dit que lui seul les dit.
pub fn quest_conditions(body: &[u8]) -> Vec<Condition> {
    subrecords(body)
        .take_while(|&(sig, _)| !matches!(sig, b"INDX" | b"QOBJ"))
        .filter(|&(sig, _)| sig == b"CTDA")
        .filter_map(|(_, data)| parse_condition(data))
        .collect()
}

/// Combine des résultats de conditions comme le moteur le fait.
///
/// Les « OU » se lisent par grappes : une condition marquée s'unit à la suivante, et la grappe
/// entière compte pour un seul terme du « ET » général. `A ou B, C` veut dire `(A ∨ B) ∧ C`.
pub fn combine(results: impl IntoIterator<Item = (bool, bool)>) -> bool {
    let mut group = false;
    let mut open = false;
    for (held, or) in results {
        if or {
            group |= held;
            open = true;
            continue;
        }
        if !(group || held) {
            return false;
        }
        group = false;
        open = false;
    }
    !open || group
}

/// Sortes de sujet (`DIAL.DATA`, premier octet). Toutes sont nommées, même celles que le
/// moteur ne joue pas encore : c'est la table du format.
#[allow(dead_code)]
pub mod topic_kind {
    /// Un sujet que le joueur choisit dans la liste.
    pub const TOPIC: u8 = 0;
    /// Une réplique lancée par script, par `SayTo`.
    pub const CONVERSATION: u8 = 1;
    pub const COMBAT: u8 = 2;
    pub const PERSUASION: u8 = 3;
    pub const DETECTION: u8 = 4;
    pub const SERVICE: u8 = 5;
    pub const MISCELLANEOUS: u8 = 6;
    pub const RADIO: u8 = 7;
}

/// Un sujet de dialogue (`DIAL`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Topic {
    pub editor_id: String,
    /// Ce que le joueur lit dans la liste : « Nourrir », « Bouclier humain. ».
    pub text: String,
    pub kind: u8,
    /// Bit 0x02 de `DATA` : le sujet s'affiche de lui-même, sans qu'une réplique l'ait ajouté.
    pub top_level: bool,
    /// Priorité (`PNAM`) : entre deux sujets d'un même personnage, le plus prioritaire passe.
    pub priority: f32,
    /// Les répliques candidates, dans l'ordre du fichier — l'ordre d'essai.
    pub infos: Vec<u32>,
}

const DIAL_TOP_LEVEL: u8 = 0x02;

pub fn parse_topic(body: &[u8]) -> Topic {
    let mut topic = Topic::default();
    for (sig, data) in subrecords(body) {
        match sig {
            b"EDID" => topic.editor_id = decode_string(data),
            b"FULL" => topic.text = decode_string(data),
            b"PNAM" if data.len() >= 4 => topic.priority = f32_at(data, 0),
            b"DATA" if !data.is_empty() => {
                topic.kind = data[0];
                topic.top_level = data.get(1).is_some_and(|f| f & DIAL_TOP_LEVEL != 0);
            }
            _ => {}
        }
    }
    topic
}

/// Les répliques qu'un sujet emprunte à un autre (`INFC`), et leur rang dans sa liste (`INFX`).
///
/// 1 737 sujets n'en ont pas d'autres : « Tenez. <Remettre le Jeton de platine à M. House.> » mène à la
/// salutation où il le prend. Sans ce lien, 3 046 répliques proposaient des réponses que personne ne voyait.
pub fn borrowed_lines(body: &[u8]) -> Vec<(u32, u32)> {
    let mut lines: Vec<(u32, u32)> = Vec::new();
    for (sig, data) in subrecords(body) {
        match sig {
            b"INFC" if data.len() >= 4 => lines.push((u32_at(data, 0), u32::MAX)),
            b"INFX" if data.len() >= 4 => {
                if let Some(last) = lines.last_mut() {
                    last.1 = u32_at(data, 0);
                }
            }
            _ => {}
        }
    }
    lines
}

/// Glisse dans chaque sujet les répliques qu'il emprunte. `borrowed` : le sujet, la réplique, son rang.
///
/// Le rang se compte parmi les répliques du même plugin : celles qu'un DLC a ajoutées depuis ne le décalent pas.
pub fn lend_lines(topics: &mut HashMap<u32, Topic>, infos: &HashMap<u32, Info>, mut borrowed: Vec<(u32, u32, u32)>) {
    borrowed.sort_by_key(|&(topic, _, rank)| (topic, rank));
    for (topic, line, rank) in borrowed {
        let Some(topic) = topics.get_mut(&topic).filter(|t| infos.contains_key(&line) && !t.infos.contains(&line)) else { continue };
        let mut kin = topic.infos.iter().enumerate().filter(|(_, form)| *form >> 24 == line >> 24).map(|(i, _)| i);
        let place = kin.clone().nth(rank as usize).or_else(|| kin.next_back().map(|i| i + 1)).unwrap_or(topic.infos.len());
        topic.infos.insert(place, line);
    }
}

/// Une phrase d'une réplique (`TRDT` suivi de `NAM1`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Response {
    /// Rang de la phrase dans la réplique, à partir de 1 : c'est le dernier chiffre du nom du
    /// fichier de voix.
    pub number: u8,
    /// Un SOUN remplace la voix enregistrée, par exemple pour une chanson de radio.
    pub sound: u32,
    /// L'émotion jouée sur le visage : 0 neutre, 1 colère, 2 dégoût, 3 peur, 4 tristesse,
    /// 5 joie, 6 surprise, 7 douleur.
    pub emotion: u32,
    /// Intensité de l'émotion, en pourcentage (TRDT, deuxième mot).
    pub intensity: i32,
    pub text: String,
    /// Le geste que le locuteur fait en la disant (`SNAM`), et celui de qui l'écoute (`LNAM`).
    pub gesture: u32,
    pub listener: u32,
}

/// Drapeaux d'une réplique (`INFO.DATA`, octets 2 et 3).
#[allow(dead_code)]
pub mod info_flags {
    /// La conversation s'arrête après cette réplique.
    pub const GOODBYE: u16 = 0x0001;
    pub const RANDOM: u16 = 0x0002;
    /// Une seule fois par partie.
    pub const SAY_ONCE: u16 = 0x0004;
    pub const RUN_IMMEDIATELY: u16 = 0x0008;
    pub const INFO_REFUSAL: u16 = 0x0010;
    pub const RANDOM_END: u16 = 0x0020;
}

/// Une réplique (`INFO`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    /// Le sujet qui la porte.
    pub topic: u32,
    /// La quête dont elle dépend : elle ne se dit que si cette quête tourne.
    pub quest: u32,
    pub flags: u16,
    /// Acteur dont la voix remplace celle de l'émetteur, ou 0.
    pub speaker: u32,
    pub responses: Vec<Response>,
    pub conditions: Vec<Condition>,
    /// Les sujets offerts en réponse (`TCLT`), dans l'ordre de la liste.
    pub choices: Vec<u32>,
    /// Les sujets que la réplique fait connaître au joueur (`NAME`).
    pub adds: Vec<u32>,
    /// Les répliques de relance (`TCFU`) : le locuteur enchaîne sur la première qui tient,
    /// sans rendre la main. C'est ainsi que Doc Mitchell donne, d'une traite, le Pip-Boy, la
    /// combinaison d'Abri et ses conseils.
    pub follow_ups: Vec<u32>,
    /// Ce que le joueur dit pour l'amener (`RNAM`), quand ce n'est pas le titre du sujet.
    pub prompt: String,
    /// Le code lancé au début de la réplique.
    pub begin: String,
    /// Le code lancé quand elle est dite.
    pub end: String,
}

impl Info {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }
}

/// Décode une réplique.
///
/// Les deux scripts se distinguent par leur place : ce qui précède le marqueur `NEXT` est le
/// code de début, ce qui le suit celui de fin. 23 247 répliques, et seul cet ordre le dit.
pub fn parse_info(body: &[u8], topic: u32) -> Info {
    let mut info = Info { topic, ..Default::default() };
    let mut after_next = false;
    let mut pending: Option<Response> = None;
    for (sig, data) in subrecords(body) {
        match sig {
            b"DATA" if data.len() >= 4 => info.flags = u16::from(data[2]) | (u16::from(data[3]) << 8),
            b"QSTI" if data.len() >= 4 => info.quest = u32_at(data, 0),
            b"TRDT" if data.len() >= 13 => {
                info.responses.extend(pending.take());
                let sound = if data.len() >= 20 { u32_at(data, 16) } else { 0 };
                pending = Some(Response {
                    number: data[12], sound, emotion: u32_at(data, 0),
                    intensity: u32_at(data, 4) as i32, ..Default::default()
                });
            }
            b"NAM1" => {
                if let Some(response) = pending.as_mut() {
                    response.text = decode_string(data);
                }
            }
            b"SNAM" | b"LNAM" if data.len() >= 4 => {
                if let Some(response) = pending.as_mut() {
                    match sig {
                        b"SNAM" => response.gesture = u32_at(data, 0),
                        _ => response.listener = u32_at(data, 0),
                    }
                }
            }
            b"CTDA" => info.conditions.extend(parse_condition(data)),
            b"ANAM" if data.len() >= 4 => info.speaker = u32_at(data, 0),
            b"TCLT" if data.len() >= 4 => info.choices.push(u32_at(data, 0)),
            b"NAME" if data.len() >= 4 => info.adds.push(u32_at(data, 0)),
            b"TCFU" if data.len() >= 4 => info.follow_ups.push(u32_at(data, 0)),
            b"RNAM" => info.prompt = decode_string(data),
            b"NEXT" => after_next = true,
            b"SCTX" => {
                let text = decode_string(data);
                match after_next {
                    false => info.begin = text,
                    true => info.end = text,
                }
            }
            _ => {}
        }
    }
    info.responses.extend(pending);
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(out: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }

    fn ctda(head: u8, value: f32, function: u32, param: u32) -> Vec<u8> {
        let mut d = vec![head, 0, 0, 0];
        d.extend_from_slice(&value.to_le_bytes());
        d.extend_from_slice(&function.to_le_bytes());
        d.extend_from_slice(&param.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d
    }

    #[test]
    fn a_topic_borrows_lines_from_another() {
        let mut topics = HashMap::from([
            (1, Topic { infos: vec![10, 11, 0x0100_0001], ..Default::default() }),
            (2, Topic::default()),
        ]);
        let infos: HashMap<u32, Info> = [10, 11, 20, 21, 0x0100_0001].map(|form| (form, Info::default())).into();
        // Deux rangs de suite, un sujet qui n'a rien à lui, une réplique absente et une déjà là.
        lend_lines(&mut topics, &infos, vec![(1, 21, 3), (1, 20, 1), (2, 20, 0), (2, 99, 1), (1, 10, 2)]);
        assert_eq!(topics[&1].infos, [10, 20, 11, 21, 0x0100_0001]);
        assert_eq!(topics[&2].infos, [20]);
    }

    #[test]
    fn a_radio_sound_belongs_to_one_response_not_the_whole_info() {
        let mut body = Vec::new();
        let mut line = [0; 24];
        line[16..20].copy_from_slice(&0xABCDEFu32.to_le_bytes());
        sub(&mut body, b"ANAM", &42u32.to_le_bytes());
        sub(&mut body, b"TRDT", &line);
        sub(&mut body, b"TRDT", &line[..19]);
        let info = parse_info(&body, 0);
        assert_eq!(info.speaker, 42);
        assert_eq!(info.responses[0].sound, 0xABCDEF);
        assert_eq!(info.responses[1].sound, 0);
    }

    #[test]
    fn a_quest_only_lends_its_lines_the_conditions_before_its_stages() {
        let mut body = Vec::new();
        for (sig, data) in [
            (b"EDID", b"vDialogueEDE\0".to_vec()),
            (b"CTDA", ctda(1, 1.0, 72, 0x10c769)),
            (b"CTDA", ctda(0, 1.0, 72, 0x1694e0)),
            (b"INDX", vec![10, 0]),
            (b"CTDA", ctda(0, 5.0, 58, 9)),
        ] {
            body.extend(sig);
            body.extend((data.len() as u16).to_le_bytes());
            body.extend(data);
        }
        let held = quest_conditions(&body);
        assert_eq!(held.iter().map(|c| (c.params[0], c.or)).collect::<Vec<_>>(), [(0x10c769, true), (0x1694e0, false)]);
    }

    #[test]
    fn a_condition_reads_its_comparison_and_target() {
        // `GetStage VCG01 < 115`, évaluée sur la cible.
        let c = parse_condition(&ctda(4 << 5, 115.0, 58, 0x104c1c)).unwrap();
        assert_eq!(c.compare, Compare::Less);
        assert_eq!(c.function, 58);
        assert_eq!(c.params[0], 0x104c1c);
        assert_eq!(c.run_on, RunOn::Target);
        assert_eq!(c.operand, Operand::Number(115.0));
        assert!(!c.or);
        // La même, comme les écrivaient les premières versions de l'éditeur.
        let old = parse_condition(&ctda(4 << 5, 115.0, 58, 0x104c1c)[..20]).unwrap();
        assert_eq!(old, Condition { run_on: RunOn::Subject, ..c });
        assert_eq!(parse_condition(&[0; 19]), None);
    }

    #[test]
    fn or_groups_bind_to_the_next_condition() {
        // (faux ∨ vrai) ∧ vrai
        assert!(combine([(false, true), (true, false), (true, false)]));
        // (faux ∨ faux) ∧ vrai
        assert!(!combine([(false, true), (false, false), (true, false)]));
        // vrai ∧ faux
        assert!(!combine([(true, false), (false, false)]));
        // Une grappe « OU » qui termine la liste compte quand même.
        assert!(combine([(true, false), (false, true), (true, true)]));
        assert!(combine(std::iter::empty()));
    }

    #[test]
    fn an_info_splits_its_two_scripts_at_next() {
        let mut body = Vec::new();
        sub(&mut body, b"DATA", &[1, 0, 0x05, 0]);
        sub(&mut body, b"QSTI", &0x104c1cu32.to_le_bytes());
        let mut trdt = vec![0u8; 24];
        trdt[0] = 6;
        trdt[4..8].copy_from_slice(&65i32.to_le_bytes());
        trdt[12] = 1;
        sub(&mut body, b"TRDT", &trdt);
        sub(&mut body, b"NAM1", b"Wouah, du calme.\0");
        sub(&mut body, b"CTDA", &ctda(0, 1.0, 72, 0x104c0c));
        sub(&mut body, b"TCLT", &0x105583u32.to_le_bytes());
        sub(&mut body, b"SCTX", b"set VCG01.bBeganTest to 1\0");
        sub(&mut body, b"NEXT", &[]);
        sub(&mut body, b"SCTX", b"SetStage VCG01 5\0");
        let info = parse_info(&body, 0x104bdd);
        assert_eq!(info.topic, 0x104bdd);
        assert!(info.has(info_flags::GOODBYE) && info.has(info_flags::SAY_ONCE));
        assert_eq!(info.responses.len(), 1);
        assert_eq!(info.responses[0].text, "Wouah, du calme.");
        assert_eq!(info.responses[0].emotion, 6);
        assert_eq!(info.responses[0].intensity, 65);
        assert_eq!(info.choices, vec![0x105583]);
        assert_eq!(info.begin, "set VCG01.bBeganTest to 1");
        assert_eq!(info.end, "SetStage VCG01 5");
    }
}
