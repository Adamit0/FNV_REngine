//! La partie consultable d'un terminal (`TERM`). Un sous-menu est lui-même un
//! terminal, parfois sans modèle ni référence posée. On garde donc les liens
//! par FormID, comme ceux des notes, jusqu'à l'ouverture du répertoire.

use super::{decode_string, subrecords, u32_at};

#[derive(Debug, Default)]
pub struct Directory {
    pub welcome: String,
    pub server: u8,
    pub entries: Vec<Entry>,
}

#[derive(Debug)]
pub struct Entry {
    pub label: String,
    pub reply: String,
    pub target: Target,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Note(u32),
    Menu(u32),
    Reply,
}

type Field<'a> = (&'a [u8], &'a [u8]);

pub(super) fn parse(body: &[u8]) -> Option<Directory> {
    let mut iter = subrecords(body);
    let fields: Vec<_> = iter.by_ref().collect();
    if !iter.complete() {
        return None;
    }
    let mut blocks = fields.chunk_by(|_, (sig, _)| *sig != b"ITXT");
    let mut dir = Directory::default();
    let mut unlocked = false;
    for &(sig, data) in blocks.next()? {
        match sig {
            b"DESC" => dir.welcome = decode_string(data).replace("\r\n", "\n").replace('\r', "\n"),
            // Le niveau de difficulté seul ne dit pas si l'accès est libre.
            b"DNAM" if !unlocked && data.len() == 4 && data[0] < 5 && data[1] & 2 != 0 => {
                unlocked = true;
                dir.server = data[2];
            }
            b"EDID" | b"OBND" | b"FULL" | b"MODL" | b"MODT" | b"MODS" | b"SNAM" => {}
            _ => return None, // verrou, mot de passe, script ou en-tête inconnu
        }
    }
    if !unlocked {
        return None;
    }
    dir.entries = blocks.filter_map(entry).collect();
    Some(dir)
}

fn entry(fields: &[Field<'_>]) -> Option<Entry> {
    // Les 895 entrées du jeu ont un en-tête de script, même sans code.
    // Exiger qu'il termine l'entrée, sans référence, code ni variable :
    // une condition CTDA, du code ou même une source seule excluent la ligne.
    let [(b"ITXT", label), (b"RNAM", reply), (b"ANAM", flags), links @ .., (b"SCHR", script)] = fields else {
        return None;
    };
    // Le bit 1 redessine le menu. Le bit 0 donnerait la note au joueur.
    if !matches!(*flags, [0 | 2]) || script.len() != 20 || script[4..16] != [0; 12] {
        return None;
    }
    let label = decode_string(label);
    let reply = decode_string(reply);
    let target = match links {
        [(b"INAM", id)] if id.len() == 4 => Target::Note(u32_at(id, 0)),
        [(b"TNAM", id)] if id.len() == 4 => Target::Menu(u32_at(id, 0)),
        [] if !reply.trim().is_empty() => Target::Reply,
        _ => return None,
    };
    (!label.trim().is_empty()).then_some(Entry { label, reply, target })
}
