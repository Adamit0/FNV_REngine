//! L'ordre de chargement : quels plugins se lisent, dans quel ordre, et comment leurs records se
//! fondent en un seul monde.
//!
//! # Un FormID ne veut rien dire hors de son fichier
//!
//! L'octet haut d'un FormID est un rang dans la liste des maîtres **du fichier qui l'écrit**
//! (`TES4.MAST`), et le rang suivant désigne le fichier lui-même. Les neuf DLC n'ont tous que
//! `FalloutNV.esm` pour maître : `00` y désigne donc le jeu de base, et `01` chacun d'eux. Sans
//! traduction, le premier objet du Sierra Madre et le premier de Zion porteraient le même numéro.
//!
//! La traduction se fait sur les **octets du record**, avant que quiconque les décode : le reste
//! du lecteur ne voit que des FormID globaux et n'a pas à savoir d'où ils viennent. L'autre
//! solution, traduire chaque champ des structures après coup, demandait de n'oublier aucun des
//! quelque cent champs qui en portent, aujourd'hui et à chaque champ ajouté. Ici, un seul tableau
//! le dit ([`places`]), et `every_known_form_is_translated` le confronte aux fichiers : il cherche
//! dans tous les sous-records, à tous les décalages, les nombres qui désignent un record du plugin.
//!
//! # Le dernier qui parle a raison
//!
//! Un plugin remplace un record en le réécrivant sous le même FormID : 1 504 records du jeu de
//! base le sont par les DLC, dont 177 par plusieurs d'entre eux. On relève donc d'abord qui
//! réécrit quoi, en ne lisant que les en-têtes, puis chaque record n'est décodé **que dans sa
//! dernière version**. Effacer après coup les traces de l'ancienne aurait demandé de les connaître
//! toutes : un script retiré, une serrure ôtée, une réplique changée de sujet.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use memmap2::Mmap;

use super::{EsmContents, GRUP_TOP, GRUP_WORLD_CHILDREN, HEADER_SIZE, decode_string, subrecords, u32_at};

/// Les DLC, dans l'ordre où le jeu les a publiés. Leur rang est leur octet haut.
///
/// Il est **fixe**, qu'ils soient tous installés ou non : une partie sauvegardée retient des
/// FormID, et retirer un DLC ne doit pas faire désigner à une sauvegarde les objets d'un autre.
pub const DLC: [&str; 9] = [
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

/// Bit d'en-tête d'un record supprimé : il ne sert qu'à effacer celui d'un maître.
const DELETED: u32 = 0x20;

/// Le rang global d'un plugin officiel, d'après son nom de fichier.
pub fn official_rank(name: &str) -> Option<u8> {
    if name.eq_ignore_ascii_case(crate::DEFAULT_ESM) {
        return Some(0);
    }
    DLC.iter().position(|dlc| dlc.eq_ignore_ascii_case(name)).map(|i| i as u8 + 1)
}

/// Un plugin retenu, avec le rang que ses FormID portent partout dans le moteur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plugin {
    pub path: PathBuf,
    pub name: String,
    pub rank: u8,
}

/// Les plugins à lire, les maîtres d'abord.
#[derive(Debug, Clone, Default)]
pub struct LoadOrder {
    plugins: Vec<Plugin>,
}

impl LoadOrder {
    /// Le plugin demandé et ses maîtres, puis les DLC installés si `dlc` les veut.
    ///
    /// Un DLC absent ne se signale pas : c'est une installation normale. Un maître absent, si : ce
    /// que le plugin en attend manquera.
    pub fn find(data: &Path, main: &str, dlc: bool) -> Self {
        let mut order = Self::default();
        let mut seen = HashSet::new();
        order.add(data, main, 0, &mut seen);
        if dlc {
            for name in DLC {
                if crate::vfs::is_disk_file(&data.join(name)) {
                    order.add(data, name, 0, &mut seen);
                }
            }
        }
        order
    }

    fn add(&mut self, data: &Path, name: &str, depth: usize, seen: &mut HashSet<String>) {
        const DEPTH: usize = 8;
        let path = data.join(name);
        // « --esm ./HonestHearts.esm » désigne le même plugin que son nom seul.
        // Garder le chemin pour l'ouverture et le nom pour le rang, les voix et les visages.
        let name = if depth == 0 && path.parent() == Some(data) {
            path.file_name().and_then(|n| n.to_str()).unwrap_or(name)
        } else {
            name
        };
        // Marquer le plugin dès la descente. Si deux maîtres se citent en
        // rond, aucun des deux ne figure encore dans la liste à cet instant.
        if depth > DEPTH || !seen.insert(name.to_ascii_lowercase()) {
            return;
        }
        // Le plugin demandé reste dans la liste même illisible : c'est à la lecture d'en faire une
        // erreur, avec son vrai motif.
        let masters = masters_of(&path).unwrap_or_default();
        for master in &masters {
            if !crate::vfs::is_disk_file(&data.join(master)) {
                eprintln!("[Plugins] '{name}' demande '{master}', qui est absent.");
                continue;
            }
            self.add(data, master, depth + 1, seen);
        }
        // Seul, un plugin inconnu garde le rang 0 : ses FormID restent ceux de son fichier.
        let rank = match official_rank(name) {
            Some(rank) => rank,
            None if self.plugins.is_empty() => 0,
            None => {
                // Le rang FF est réservé aux formes créées en partie.
                let last = self.plugins.iter().map(|p| p.rank).max().unwrap_or(0);
                if last >= 0xFE {
                    eprintln!("[Plugins] Plus de rang disponible pour '{name}', ignoré.");
                    return;
                }
                last.max(DLC.len() as u8) + 1
            }
        };
        self.plugins.push(Plugin { name: name.to_string(), path, rank });
    }

    /// Un seul fichier, sans maître ni DLC : ses FormID restent ceux qu'il écrit.
    #[cfg(test)]
    pub fn single(path: &Path) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Self { plugins: vec![Plugin { path: path.to_path_buf(), name, rank: 0 }] }
    }

    #[cfg(test)]
    pub fn plugins(&self) -> &[Plugin] {
        &self.plugins
    }

    /// Lit les plugins et les fond en un seul contenu. `groups` restreint la lecture à certains
    /// groupes, comme [`super::load_groups`].
    ///
    /// Un DLC illisible est signalé et laissé de côté : le jeu de base se joue sans lui. Le premier
    /// plugin, lui, est indispensable.
    pub fn load(&self, groups: Option<&[&[u8; 4]]>) -> io::Result<EsmContents> {
        self.read(groups, None)
    }

    /// Monte tous les plugins, en limitant uniquement le relief à ce que l'on peut visiter.
    pub fn load_region(&self, region: super::TerrainRegion<'_>) -> io::Result<EsmContents> {
        self.read(None, Some(region))
    }

    fn read(&self, groups: Option<&[&[u8; 4]]>, region: Option<super::TerrainRegion<'_>>) -> io::Result<EsmContents> {
        let files = self.open()?;
        let sources: Vec<Source> = files.iter().map(|(plugin, map)| Source::new(map, plugin.rank, &self.plugins)).collect();
        let mut contents = super::parse_sources(&sources, groups, region);
        contents.plugins = files.iter().map(|(plugin, _)| (plugin.rank, plugin.name.to_lowercase())).collect();
        Ok(contents)
    }

    /// Cette cellule, ou ce monde, existe-t-il dans l'un des plugins ? Répond sans lire la partie.
    pub fn declares_place(&self, form: u32) -> io::Result<bool> {
        for (plugin, data) in self.open()? {
            let source = Source::new(&data, plugin.rank, &self.plugins);
            let mut found = false;
            scan(&data, None, |sig, id, _| {
                found |= matches!(sig, b"CELL" | b"WRLD") && source.global(id) == Some(form);
            });
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn open(&self) -> io::Result<Vec<(&Plugin, Mmap)>> {
        let mut files = Vec::new();
        for (i, plugin) in self.plugins.iter().enumerate() {
            match open(&plugin.path).and_then(|map| if i == 0 { Ok(map) } else { signed(map) }) {
                Ok(map) => files.push((plugin, map)),
                Err(e) if i == 0 => return Err(e),
                Err(e) => eprintln!("[Plugins] '{}' est illisible ({e}) : il est ignoré.", plugin.name),
            }
        }
        Ok(files)
    }
}

fn open(path: &Path) -> io::Result<Mmap> {
    let file = crate::vfs::open_disk_file(path)?;
    // SÛRETÉ : comme pour les .bsa, on mappe en lecture seule un fichier d'installation que rien
    // ne modifie pendant l'exécution.
    unsafe { Mmap::map(&file) }
}

/// Vérifie que ces octets sont ceux d'un plugin.
fn signed(map: Mmap) -> io::Result<Mmap> {
    match map.get(..4) {
        Some(b"TES4") => Ok(map),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "ce n'est pas un plugin")),
    }
}

fn masters_of(path: &Path) -> io::Result<Vec<String>> {
    Ok(masters(&open(path)?))
}

/// La liste des maîtres (`MAST`), dans l'ordre du fichier.
fn masters(data: &[u8]) -> Vec<String> {
    if data.len() < HEADER_SIZE || &data[..4] != b"TES4" {
        return Vec::new();
    }
    let end = HEADER_SIZE.saturating_add(u32_at(data, 4) as usize).min(data.len());
    subrecords(&data[HEADER_SIZE..end]).filter(|(sig, _)| *sig == b"MAST").map(|(_, name)| decode_string(name)).collect()
}

/// Les octets d'un plugin, et de quoi traduire ses FormID.
pub(super) struct Source<'a> {
    data: &'a [u8],
    /// Le rang global de chaque octet haut du fichier : ses maîtres, puis lui-même. `None` pour un
    /// maître qui manque.
    ranks: Vec<Option<u8>>,
}

impl<'a> Source<'a> {
    fn new(data: &'a [u8], rank: u8, order: &[Plugin]) -> Self {
        let known = |name: String| order.iter().find(|p| p.name.eq_ignore_ascii_case(&name)).map(|p| p.rank);
        let mut ranks: Vec<_> = masters(data).into_iter().map(known).collect();
        ranks.push(Some(rank));
        Self { data, ranks }
    }

    /// Des octets lus seuls, dont les FormID se gardent tels quels.
    #[cfg(test)]
    pub(super) fn alone(data: &'a [u8]) -> Self {
        Self { data, ranks: Vec::new() }
    }

    /// Ses FormID sont-ils déjà globaux ? C'est le cas du jeu de base, dont on ne recopie rien.
    pub(super) fn is_global(&self) -> bool {
        self.ranks.iter().enumerate().all(|(byte, rank)| *rank == Some(byte as u8))
    }

    /// Le FormID global. `None` si l'octet haut ne désigne aucun fichier : un seul record des dix
    /// plugins est dans ce cas, `02000801` de `GunRunnersArsenal.esm`, un reste d'éditeur qui
    /// recouvrirait `01000801` si on le rangeait de force dans le fichier.
    fn global(&self, form: u32) -> Option<u32> {
        if self.ranks.is_empty() {
            return Some(form);
        }
        let rank = (*self.ranks.get((form >> 24) as usize)?)?;
        Some(u32::from(rank) << 24 | form & 0x00FF_FFFF)
    }

    /// Traduit sur place tous les FormID d'un record.
    pub(super) fn translate(&self, record: &[u8], body: &mut [u8]) {
        each_form(record, body, |raw| {
            let form = u32::from_le_bytes(*raw);
            if let Some(global) = self.global(form) {
                *raw = global.to_le_bytes();
            }
        });
    }
}

/// Ce qu'il faut faire d'un record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    Read,
    /// Un plugin plus tardif le réécrit : seule sa place compte encore.
    Replaced,
    Dropped,
}

/// Une réplique d'un plugin tardif, à insérer parmi celles de son sujet.
struct Line {
    form: u32,
    topic: u32,
    /// Celle qu'elle suit (`PNAM`), ou 0.
    after: u32,
    quest: u32,
}

/// Le parcours de plusieurs plugins comme d'un seul.
pub(super) struct Merge<'a> {
    sources: &'a [Source<'a>],
    /// Le prochain à ouvrir. Celui qu'on lit est donc le précédent.
    next: usize,
    /// Le dernier plugin à réécrire chaque record qui n'est pas de lui.
    winners: HashMap<u32, usize>,
    lines: Vec<Line>,
}

impl<'a> Merge<'a> {
    pub(super) fn new(sources: &'a [Source<'a>], groups: Option<&[&[u8; 4]]>) -> Self {
        let mut winners = HashMap::new();
        for (i, source) in sources.iter().enumerate().skip(1) {
            let own = source.ranks.len().saturating_sub(1) as u32;
            scan(source.data, groups, |sig, id, _| {
                if id >> 24 != own && sig != b"TES4" {
                    winners.extend(source.global(id).map(|form| (form, i)));
                }
            });
        }
        Self { sources, next: 0, winners, lines: Vec::new() }
    }

    /// Reste-t-il un record à lire ? À la fin d'un fichier, passe au suivant : `pos` revient à 0.
    pub(super) fn advance(&mut self, data: &mut &'a [u8], pos: &mut usize) -> bool {
        while *pos + HEADER_SIZE > data.len() {
            let Some(source) = self.sources.get(self.next) else { return false };
            self.next += 1;
            (*data, *pos) = (source.data, 0);
        }
        true
    }

    pub(super) fn source(&self) -> &'a Source<'a> {
        &self.sources[self.next - 1]
    }

    /// Le FormID global d'un en-tête, ou 0 s'il ne désigne rien.
    pub(super) fn form(&self, raw: u32) -> u32 {
        self.source().global(raw).unwrap_or(0)
    }

    /// Le label d'un GRUP, qui n'est un FormID que pour certains : les autres portent une signature
    /// ou des coordonnées.
    pub(super) fn label(&self, kind: i32, raw: u32) -> u32 {
        const GRUP_CELL_CHILDREN: i32 = 6;
        const GRUP_CELL_DISTANT: i32 = 10;
        match kind {
            GRUP_WORLD_CHILDREN | GRUP_CELL_CHILDREN..=GRUP_CELL_DISTANT => self.form(raw),
            _ => raw,
        }
    }

    pub(super) fn is_translated(&self) -> bool {
        !self.source().is_global()
    }

    pub(super) fn translate(&self, record: &[u8], body: &mut [u8]) {
        self.source().translate(record, body);
    }

    pub(super) fn fate(&self, form: u32, flags: u32) -> Fate {
        match self.winners.get(&form) {
            Some(&winner) if winner + 1 != self.next => Fate::Replaced,
            _ if flags & DELETED != 0 || form == 0 && self.is_translated() => Fate::Dropped,
            _ => Fate::Read,
        }
    }

    /// Met de côté une réplique d'un plugin tardif, le temps de connaître toutes les autres. Rend
    /// `false` pour le premier plugin, dont l'ordre du fichier fait foi.
    pub(super) fn defer_line(&mut self, form: u32, topic: u32, quest: u32, body: &[u8]) -> bool {
        if self.next > 1 {
            let after = super::u32_subrecord(body, b"PNAM").unwrap_or(0);
            self.lines.push(Line { form, topic, after, quest });
        }
        self.next > 1
    }

    /// Range les répliques mises de côté, et oublie celles qu'un plugin a supprimées.
    ///
    /// L'ordre d'un sujet est l'ordre d'essai : la première réplique dont les conditions tiennent se
    /// dit. Une réplique qui en désigne une autre (`PNAM`) la suit. Mais 509 des 1 590 répliques que
    /// les DLC ajoutent à un sujet du jeu n'en désignent aucune : ce sont les têtes de liste de
    /// leur quête. Le jeu trie les siennes par priorité de quête, décroissante (55 des 67 sujets que
    /// plusieurs quêtes se partagent) ; les nouvelles se rangent donc après la dernière dont la
    /// quête est au moins aussi prioritaire. Les poser à la fin, sous les salutations de
    /// remplissage à la priorité 0, aurait laissé un figurant voler sa réplique à Dean Domino.
    pub(super) fn place_lines(self, out: &mut EsmContents) {
        if self.next < 2 {
            return;
        }
        // Un sujet que son propre plugin est seul à remplir garde l'ordre de son fichier.
        let shared: HashMap<u32, bool> = self
            .lines
            .iter()
            .map(|line| (line.topic, out.topics.get(&line.topic).is_some_and(|topic| !topic.infos.is_empty())))
            .collect();
        let priority = |form: u32, out: &EsmContents| {
            out.infos.get(&form).and_then(|info| out.quests.get(&info.quest)).map_or(0, |quest| quest.priority)
        };
        for line in &self.lines {
            let infos = std::mem::take(&mut out.topics.entry(line.topic).or_default().infos);
            let place = |infos: &[u32]| infos.iter().position(|&form| form == line.after).filter(|_| line.after != 0);
            let mut infos = infos;
            let held = infos.iter().position(|&form| form == line.form);
            match (held, place(&infos)) {
                (Some(_), None) => {}
                (Some(from), Some(_)) => {
                    infos.remove(from);
                    let to = place(&infos).map_or(from, |i| i + 1);
                    infos.insert(to, line.form);
                }
                (None, Some(before)) => infos.insert(before + 1, line.form),
                (None, None) if shared[&line.topic] => {
                    let mine = out.quests.get(&line.quest).map_or(0, |quest| quest.priority);
                    let to = infos.iter().rposition(|&form| priority(form, out) >= mine).map_or(0, |i| i + 1);
                    infos.insert(to, line.form);
                }
                (None, None) => infos.push(line.form),
            }
            out.topics.entry(line.topic).or_default().infos = infos;
        }
        for topic in out.topics.values_mut() {
            topic.infos.retain(|form| out.infos.contains_key(form));
        }
    }
}

/// Passe en revue les en-têtes d'un plugin, sans lire un seul record : (signature, FormID,
/// drapeaux). Sauter les groupes qu'on ne veut pas évite d'aller chercher leurs octets sur le
/// disque, ce qui compte pour le menu principal.
fn scan(data: &[u8], groups: Option<&[&[u8; 4]]>, mut found: impl FnMut(&[u8], u32, u32)) {
    let mut pos = 0usize;
    while pos + HEADER_SIZE <= data.len() {
        let sig = &data[pos..pos + 4];
        let size = u32_at(data, pos + 4) as usize;
        if sig == b"GRUP" {
            let top = u32_at(data, pos + 12) as i32 == GRUP_TOP;
            let label = &data[pos + 8..pos + 12];
            let skipped = top && groups.is_some_and(|wanted| !wanted.iter().any(|g| g.as_slice() == label));
            pos = pos.saturating_add(if skipped { size.max(HEADER_SIZE) } else { HEADER_SIZE });
            continue;
        }
        found(sig, u32_at(data, pos + 12), u32_at(data, pos + 8));
        pos = pos.saturating_add(HEADER_SIZE + size);
    }
}

/// Où un sous-record porte des FormID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Places {
    None,
    At(&'static [usize]),
    /// À partir de ce décalage, tous les tant d'octets.
    Every(usize, usize),
    /// Des textures de rechange : un nombre, puis pour chacune un nom précédé de sa longueur, le
    /// FormID de son `TXST` et le rang de la forme qu'elle habille.
    Swaps,
}

/// Où trouver les FormID de ce sous-record.
///
/// Relevé sur les cinq DLC à histoire, puis complété d'après les définitions de xEdit
/// (`wbDefinitionsFNV`) pour les champs qu'ils laissent vides. Un sous-record de quatre octets est
/// presque toujours un FormID, et le prendre pour tel est sans danger quand il n'en est pas un :
/// il faudrait un entier au-delà de seize millions ou un flottant sous 10⁻³⁸ pour que son octet
/// haut désigne un plugin. Les deux seules signatures où cela arrive (`INFO.DATA`, 89 fois, et
/// `NAVM.NVCA`, 2 fois) sont écartées, avec le bytecode.
fn places(record: &[u8], sub: &[u8], len: usize) -> Places {
    use Places::*;
    match (record, sub) {
        (_, b"SCDA") | (b"INFO", b"DATA") | (b"NAVM", b"NVCA") => None,
        // Comparaison à une globale (décalage 4) : voir `each_form`, le drapeau la décide.
        (_, b"CTDA") => At(&[12, 16, 24]),
        _ if len == 4 => At(&[0]),
        (_, b"CNTO" | b"XESP" | b"XTEL" | b"XNDP" | b"XPWR" | b"XAPR") => At(&[0]),
        (_, b"COED" | b"XPOD") => At(&[0, 4]),
        (_, b"LVLO" | b"XLOC") => At(&[4]),
        (_, b"DSTD") => At(&[8, 12]),
        (_, b"XCLR" | b"XORD" | b"IDLA") => Every(0, 4),
        (_, b"XRDO") => At(&[12]),
        (_, b"MODS" | b"MO2S" | b"MO3S" | b"MO4S" | b"DMDS") => Swaps,
        (b"NPC_" | b"CREA" | b"WTHR", b"SNAM") => At(&[0]),
        (b"FACT" | b"RACE", b"XNAM") => At(&[0]),
        (b"RACE", b"HNAM" | b"ENAM" | b"VTCK" | b"DNAM") => Every(0, 4),
        (b"AMMO", b"DAT2") => At(&[4, 12]),
        (b"ALCH", b"ENIT") => At(&[8, 16]),
        (b"BPTD", b"BPND") => At(&[12, 16, 32, 36, 68, 72]),
        (b"CLMT", b"WLST") | (b"REGN", b"RDWT") => Every(0, 4),
        (b"CSNO", b"DATA") => Every(0, 4),
        (b"ECZN", b"DATA") | (b"LAND", b"ATXT" | b"BTXT") | (b"QUST", b"QSTA") => At(&[0]),
        (b"EXPL", b"DATA") => At(&[12, 16, 28, 32]),
        (b"EXPL", b"MNAM" | b"INAM") => At(&[0]),
        (b"IDLE" | b"CPTH", b"ANAM") | (b"LSCR", b"LNAM") => At(&[0, 4]),
        (b"INFO", b"TRDT") => At(&[16]),
        (b"IPDS", b"DATA") => Every(0, 4),
        (b"MGEF", b"DATA") => At(&[8, 24, 32, 36, 40, 44, 48, 52]),
        (b"NAVM", b"DATA") => At(&[0]),
        (b"NAVM", b"NVDP") => Every(0, 8),
        (b"NAVM", b"NVEX") => Every(4, 10),
        (b"PACK", b"PLDT" | b"PLD2" | b"PTDT" | b"PTD2" | b"PKDD") => At(&[4]),
        (b"PERK", b"DATA") if len == 8 => At(&[0]),
        (b"PROJ", b"DATA") => At(&[16, 20, 36, 40, 56, 60, 64]),
        (b"PWAT", b"DNAM") => At(&[4]),
        (b"RCPE", b"DATA") => At(&[8, 12]),
        (b"REGN", b"RDSD" | b"RDOT") => Every(0, if sub == b"RDSD" { 12 } else { 52 }),
        (b"REGN", b"RDID") | (b"WATR", b"GNAM") => Every(0, 4),
        (b"WEAP", b"CRDT") => At(&[12]),
        (b"WEAP", b"DNAM") => At(&[36]),
        (b"WEAP", b"VATS") => At(&[0]),
        _ => None,
    }
}

/// Appelle `act` sur chaque FormID d'un record.
fn each_form(record: &[u8], mut body: &mut [u8], mut act: impl FnMut(&mut [u8; 4])) {
    // Le lecteur consomme aussi l'éventuel `XXXX`. Détacher un champ à la fois
    // évite d'allouer un tableau de bornes à chaque record des extensions.
    loop {
        let mut fields = subrecords(body);
        let Some((sig, bytes)) = fields.next() else { break };
        let len = bytes.len();
        let forms = places(record, sig, len);
        let condition = sig == b"CTDA";
        let end = fields.pos;
        let (field, rest) = body.split_at_mut(end);
        body = rest;
        let data = &mut field[end - len..];
        let mut at = |data: &mut [u8], offset: usize| {
            if let Some(raw) = data.get_mut(offset..).and_then(|rest| rest.first_chunk_mut::<4>()) {
                act(raw);
            }
        };
        match forms {
            Places::None => {}
            Places::At(offsets) => {
                // Un `CTDA` se compare à une constante, ou à une globale si son bit 2 le dit.
                if condition && data.first().is_some_and(|head| head & 4 != 0) {
                    at(data, 4);
                }
                offsets.iter().for_each(|&offset| at(data, offset));
            }
            Places::Every(from, step) => (from..len).step_by(step).for_each(|offset| at(data, offset)),
            Places::Swaps => {
                let mut pos = 4usize;
                while pos + 4 <= len {
                    pos = pos.saturating_add(4).saturating_add(u32_at(data, pos) as usize);
                    at(data, pos);
                    pos = pos.saturating_add(8);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "load_order/tests.rs"]
mod tests;
