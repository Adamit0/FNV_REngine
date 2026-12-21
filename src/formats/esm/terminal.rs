//! La partie consultable d'un terminal (`TERM`). Un sous-menu est lui-même un
//! terminal, parfois sans modèle ni référence posée. On garde donc les liens
//! par FormID, comme ceux des notes, jusqu'à l'ouverture du répertoire.

use super::dialogue::{parse_condition, Condition};
use super::{decode_string, subrecords, u32_at};

#[derive(Debug, Default)]
pub struct Directory {
    pub welcome: String,
    pub server: u8,
    /// Difficulté du piratage, de 0 (très facile) à 4 (très difficile), 5 quand seul un mot de
    /// passe ouvre ; `None` si l'accès est libre.
    pub lock: Option<u8>,
    /// La note (`PNAM`) qui donne le mot de passe : la posséder ouvre le terminal. 0 sinon.
    pub password: u32,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Default)]
pub struct Entry {
    pub label: String,
    pub reply: String,
    pub target: Target,
    /// Ce que choisir l'entrée exécute : déverrouiller un coffre, couper des tourelles.
    pub script: String,
    /// La note du lien rejoint celles du joueur au lieu de n'être que lue.
    pub gives: bool,
    /// Ce qui doit tenir pour qu'elle s'affiche.
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Target {
    Note(u32),
    Menu(u32),
    #[default]
    Reply,
}

type Field<'a> = (&'a [u8], &'a [u8]);

/// Le niveau qui n'admet que le mot de passe.
const PASSWORD_ONLY: u8 = 5;

pub(super) fn parse(body: &[u8]) -> Option<Directory> {
    let mut iter = subrecords(body);
    let fields: Vec<_> = iter.by_ref().collect();
    if !iter.complete() {
        return None;
    }
    let mut blocks = fields.chunk_by(|_, (sig, _)| *sig != b"ITXT");
    let mut dir = Directory::default();
    let mut described = false;
    for &(sig, data) in blocks.next()? {
        match sig {
            b"DESC" => dir.welcome = decode_string(data).replace("\r\n", "\n").replace('\r', "\n"),
            // Le bit 1 dit que l'accès est libre, quel que soit le niveau écrit à côté.
            b"DNAM" if !described && data.len() == 4 => {
                described = true;
                dir.lock = (data[1] & 2 == 0).then_some(data[0].min(PASSWORD_ONLY));
                dir.server = data[2];
            }
            b"PNAM" if data.len() == 4 => dir.password = u32_at(data, 0),
            b"EDID" | b"OBND" | b"FULL" | b"MODL" | b"MODT" | b"MODS" | b"SNAM" | b"SCRI" => {}
            _ => return None, // en-tête inconnu
        }
    }
    if !described {
        return None;
    }
    dir.entries = blocks.filter_map(entry).collect();
    Some(dir)
}

fn entry(fields: &[Field<'_>]) -> Option<Entry> {
    // Les 895 entrées du jeu ont toutes un en-tête de script, même sans code.
    let field = |name: &[u8; 4]| fields.iter().find(|(sig, _)| *sig == name).map(|&(_, data)| data);
    let header = field(b"SCHR").filter(|h| h.len() == 20)?;
    let flags = *field(b"ANAM")?.first()?;
    let script = field(b"SCTX").map(decode_string).unwrap_or_default();
    // Du code compilé sans sa source ne se rejoue pas : on ne propose pas un choix sans effet.
    let compiled = header[4..16] != [0; 12] || field(b"SCDA").is_some();
    if compiled && script.trim().is_empty() {
        return None;
    }
    // Une condition qu'on ne sait pas lire ne doit pas rendre l'entrée libre.
    let raw = fields.iter().filter(|(sig, _)| *sig == b"CTDA");
    let conditions = raw.map(|(_, data)| parse_condition(data)).collect::<Option<Vec<_>>>()?;
    // Le bit 0 donne la note au joueur ; le bit 1 redessine le menu, ce qu'on fait toujours.
    if flags & !3 != 0 {
        return None;
    }
    let label = decode_string(field(b"ITXT")?);
    let reply = field(b"RNAM").map(decode_string).unwrap_or_default();
    let link = |name| field(name).filter(|id| id.len() == 4).map(|id| u32_at(id, 0));
    let target = match (link(b"INAM"), link(b"TNAM")) {
        (Some(note), _) => Target::Note(note),
        (None, Some(menu)) => Target::Menu(menu),
        (None, None) if !reply.trim().is_empty() || compiled => Target::Reply,
        _ => return None,
    };
    (!label.trim().is_empty()).then_some(Entry { label, reply, target, script, gives: flags & 1 != 0, conditions })
}
