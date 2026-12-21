//! Pirater un terminal : retrouver le mot de passe dans une page de mémoire (`hacking_menu.xml`).
//!
//! Les mots viennent du dictionnaire que le jeu livre, `menus\falloutdict.txt` : 4 710 mots tirés
//! de ses documents de conception, de une à dix-sept lettres. Quatre essais, et à chaque mot refusé
//! le terminal dit combien de lettres sont à leur place. Une paire de crochets refermée sur sa ligne
//! cache un cadeau : une mauvaise réponse en moins, ou les essais rendus.
//!
//! Le nombre de mots et leur longueur par difficulté sont câblés dans l'exécutable
//! (`iHackingMinWords`…) ; ceux d'ici s'appuient sur ce que le dictionnaire permet — il n'a plus que
//! 46 mots de treize lettres, et 12 de quatorze.

use super::tile::{Placement, SystemColors, TileId, Tiles};
use crate::formats::esm::{EsmContents, Lock};
use crate::render::ui::{DrawList, Rect};

const ROWS: usize = 17;
/// Caractères de mémoire par ligne, après l'adresse et une espace.
const WIDTH: usize = 12;
const PREFIX: usize = 7;
const CELLS: usize = ROWS * WIDTH * 2;
pub const ATTEMPTS: u8 = 4;
/// Les longueurs admises, par difficulté.
const LENGTHS: [std::ops::RangeInclusive<usize>; 5] = [4..=5, 6..=8, 9..=10, 11..=12, 13..=13];
const NOISE: &[u8] = b"!\"#$%&'*+,-./:;=?@\\^_`|()[]{}<>";
const PAIRS: [(u8, u8); 4] = [(b'(', b')'), (b'[', b']'), (b'{', b'}'), (b'<', b'>')];

/// Un tirage reproductible (xorshift).
struct Dice(u32);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % n.max(1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Nothing,
    /// Un caractère quelconque : le terminal ne comprend pas.
    Noise,
    Refused,
    /// Une paire de crochets a rendu service.
    Gift,
    Granted,
    LockedOut,
}

pub struct Hack {
    pub form: u32,
    pub lock: Lock,
    cells: Vec<u8>,
    /// Adresse de la première ligne.
    address: u16,
    /// Début de chaque mot encore en lice.
    words: Vec<(usize, String)>,
    password: String,
    pub attempts: u8,
    /// Crochets déjà utilisés.
    spent: Vec<usize>,
    cursor: usize,
    /// Les réponses du terminal, la plus récente à la fin.
    log: Vec<String>,
    pub locked_out: bool,
    dice: Dice,
}

impl Hack {
    /// `None` si le dictionnaire n'a pas de quoi remplir une page.
    pub fn new(form: u32, lock: Lock, skill: u8, dictionary: &str, seed: u32) -> Option<Self> {
        let mut dice = Dice(seed | 1);
        let range = LENGTHS[lock.rank().min(4)].clone();
        let length = range.start() + dice.below(range.end() - range.start() + 1);
        let mut pool: Vec<&str> = dictionary
            .split_ascii_whitespace()
            .filter(|w| w.len() == length && w.bytes().all(|b| b.is_ascii_uppercase()))
            .collect();
        pool.sort_unstable();
        pool.dedup();
        // De seize mots au plus juste à huit pour un expert.
        let margin = usize::from(skill.saturating_sub(lock.level));
        let wanted = (16 - margin.min(100) * 8 / 100).min(CELLS / (length + 2));
        if pool.len() < 2 {
            return None;
        }
        let mut words = Vec::new();
        while words.len() < wanted && !pool.is_empty() {
            words.push(pool.swap_remove(dice.below(pool.len())).to_string());
        }
        let mut cells: Vec<u8> = (0..CELLS).map(|_| NOISE[dice.below(NOISE.len())]).collect();
        // Une tranche par mot : ils ne se touchent jamais, et couvrent les deux colonnes.
        let stride = CELLS / words.len();
        let password = words[dice.below(words.len())].clone();
        let words: Vec<(usize, String)> = words
            .into_iter()
            .enumerate()
            .map(|(i, word)| (i * stride + dice.below(stride - length), word))
            .collect();
        for (at, word) in &words {
            cells[*at..at + length].copy_from_slice(word.as_bytes());
        }
        Some(Self {
            form,
            lock,
            cells,
            address: 0xF000 + (dice.below(0xC0) * 12) as u16,
            words,
            password,
            attempts: ATTEMPTS,
            spent: Vec::new(),
            cursor: 0,
            log: Vec::new(),
            locked_out: false,
            dice,
        })
    }

    /// Ce que le curseur désigne d'un bloc : un mot, une paire de crochets, ou un caractère.
    fn span(&self) -> std::ops::Range<usize> {
        let at = self.cursor;
        if let Some((start, word)) = self.words.iter().find(|(s, w)| (*s..s + w.len()).contains(&at)) {
            return *start..start + word.len();
        }
        match self.pair(at) {
            Some(end) => at..end + 1,
            None => at..at + 1,
        }
    }

    /// Le crochet fermant qui répond à celui de cette case, sur la même ligne et sans lettre entre
    /// les deux.
    fn pair(&self, at: usize) -> Option<usize> {
        let close = PAIRS.iter().find(|p| p.0 == self.cells[at])?.1;
        if self.spent.contains(&at) {
            return None;
        }
        let end = (at / WIDTH + 1) * WIDTH;
        let rest = &self.cells[at + 1..end];
        let found = rest.iter().position(|&c| c == close)?;
        (!rest[..found].iter().any(u8::is_ascii_uppercase)).then_some(at + 1 + found)
    }

    /// Déplace le curseur. De côté, il saute d'un bloc à l'autre et passe d'une colonne à l'autre.
    pub fn steer(&mut self, dx: i32, dy: i32) {
        let half = ROWS * WIDTH;
        let (column, row, x) = (self.cursor / half, self.cursor % half / WIDTH, self.cursor % WIDTH);
        if dy != 0 {
            let row = (row as i32 + dy).rem_euclid(ROWS as i32) as usize;
            self.cursor = column * half + row * WIDTH + x;
            return;
        }
        let span = self.span();
        let line = column * half + row * WIDTH;
        let next = if dx > 0 { span.end as i32 } else { span.start as i32 - 1 };
        self.cursor = if next >= line as i32 && next < (line + WIDTH) as i32 {
            next as usize
        } else {
            let entry = if dx > 0 { 0 } else { WIDTH - 1 };
            (1 - column) * half + row * WIDTH + entry
        };
    }

    pub fn point(&mut self, cell: usize) {
        if cell < CELLS {
            self.cursor = cell;
        }
    }

    pub fn selection(&self) -> String {
        String::from_utf8_lossy(&self.cells[self.span()]).into_owned()
    }

    /// Combien de lettres du mot sont à leur place.
    fn likeness(&self, word: &str) -> usize {
        word.bytes().zip(self.password.bytes()).filter(|(a, b)| a == b).count()
    }

    fn say(&mut self, line: impl Into<String>) {
        self.log.push(format!(">{}", line.into()));
    }

    pub fn confirm(&mut self, esm: &EsmContents) -> Outcome {
        if self.locked_out {
            return Outcome::Nothing;
        }
        let (at, chosen) = (self.cursor, self.selection());
        self.say(chosen.clone());
        let is_word = self.words.iter().any(|(s, w)| (*s..s + w.len()).contains(&at));
        if is_word {
            if chosen == self.password {
                self.say(esm.text("sHackingGranted", "Correct !"));
                return Outcome::Granted;
            }
            let likeness = self.likeness(&chosen);
            self.say(esm.text("sHackingDenied", "Entrée refusée"));
            self.say(format!("{likeness}/{} {}", chosen.len(), esm.text("sHackingCorrect", "correct")));
            self.attempts -= 1;
            self.locked_out = self.attempts == 0;
            return if self.locked_out { Outcome::LockedOut } else { Outcome::Refused };
        }
        if self.pair(at).is_none() {
            self.say(esm.text("sHackingDenied", "Entrée refusée"));
            return Outcome::Noise;
        }
        self.spent.push(at);
        // Un cadeau sur cinq rend les essais ; les autres écartent une mauvaise réponse.
        let duds: Vec<usize> = (0..self.words.len()).filter(|&i| self.words[i].1 != self.password).collect();
        if duds.is_empty() || (self.attempts < ATTEMPTS && self.dice.below(5) == 0) {
            self.attempts = ATTEMPTS;
            self.say(esm.text("sHackingToleranceReset1", "Tentatives"));
            self.say(esm.text("sHackingToleranceReset2", "récupérées."));
        } else {
            let (start, word) = self.words.swap_remove(duds[self.dice.below(duds.len())]);
            self.cells[start..start + word.len()].fill(b'.');
            self.say(esm.text("sHackingDudRemoved", "Erreur ôtée"));
        }
        Outcome::Gift
    }

    /// La ligne d'une colonne telle qu'elle s'affiche : adresse et douze caractères.
    fn row(&self, column: usize, row: usize) -> String {
        let line = column * ROWS + row;
        let text = String::from_utf8_lossy(&self.cells[line * WIDTH..(line + 1) * WIDTH]);
        format!("0x{:04X} {text}", self.address.wrapping_add((line * WIDTH) as u16))
    }
}

pub struct Panel {
    background: TileId,
    menu: TileId,
    frame: TileId,
    header: TileId,
    lines: Vec<TileId>,
    guesses: Vec<TileId>,
    file: TileId,
    rows: Vec<TileId>,
    log: TileId,
    replies: Vec<TileId>,
    entry: TileId,
    locked: TileId,
}

impl Panel {
    pub fn build(tiles: &mut Tiles) -> Option<Self> {
        let menu = tiles.load_menu("hacking_menu.xml")?;
        let find = |tiles: &Tiles, name: &str| tiles.find(menu, name);
        let frame = find(tiles, "hacking_depth_rect")?;
        let header = find(tiles, "hacking_header_rect")?;
        let file = find(tiles, "hacking_password_file_rect")?;
        let log = find(tiles, "hacking_password_log_rect")?;
        // L'écran d'accueil qui se tape lettre à lettre n'est pas joué.
        tiles.set(find(tiles, "hacking_intro_rect")?, "visible", false);
        tiles.set(find(tiles, "hacking_cursor")?, "visible", false);
        for tile in [frame, find(tiles, "hacking_locked_message_rect")?] {
            tiles.set(tile, "x", 0.0);
            tiles.set(tile, "y", 0.0);
            tiles.set(tile, "systemcolor", super::tile::draw::TERMINAL);
        }
        tiles.set(menu, "user0", ">");
        let mut many = |parent: TileId, template: &str, count: usize| -> Option<Vec<TileId>> {
            (0..count)
                .map(|i| {
                    let tile = tiles.instantiate(parent, template)?;
                    tiles.set(tile, "listindex", i % ROWS);
                    tiles.set(tile, "visible", true);
                    Some(tile)
                })
                .collect()
        };
        let lines = many(header, "hacking_intro_template", 4)?;
        let guesses = many(header, "hacking_guess_template", usize::from(ATTEMPTS))?;
        let rows = many(file, "hacking_password_file_template", ROWS * 2)?;
        let replies = many(log, "hacking_password_log_template", ROWS - 2)?;
        for (i, &row) in rows.iter().enumerate() {
            tiles.set(row, "user0", i / ROWS);
        }
        Some(Self {
            background: find(tiles, "hacking_background")?,
            locked: find(tiles, "hacking_locked_message_rect")?,
            entry: find(tiles, "hacking_password_entry")?,
            menu,
            frame,
            header,
            lines,
            guesses,
            file,
            rows,
            log,
            replies,
        })
    }

    pub fn draw(
        &self,
        tiles: &mut Tiles,
        list: &mut DrawList,
        colors: &SystemColors,
        esm: &EsmContents,
        hack: &Hack,
    ) -> Vec<(Rect, usize)> {
        tiles.draw(self.background, list, colors, Placement::default());
        let screen = tiles.screen();
        let (width, height) = (tiles.num(self.frame, "width"), tiles.num(self.frame, "height"));
        let scale = (screen.width / width).min(screen.height / height) * 0.92;
        let origin = [(screen.width - width * scale) * 0.5, (screen.height - height * scale) * 0.5];
        let placement = Placement { origin, scale, alpha: 1.0 };
        if hack.locked_out {
            tiles.set(self.locked, "visible", true);
            tiles.draw(self.locked, list, colors, placement);
            return Vec::new();
        }

        let left = format!("{} {}", hack.attempts, esm.text("sHackingHeader3", "ESSAI(S) RESTANT(S) :"));
        let prompt = if hack.attempts == 1 {
            esm.text("sHackingWarning", "!!! ATTENTION : BLOCAGE IMMINENT !!!")
        } else {
            esm.text("sHackingHeader2", "SAISIR MOT DE PASSE MAINTENANT")
        };
        let title = esm.text("sHackingHeader", "ROBCO INDUSTRIES (TM) PROTOCOLE TERMILIAISON");
        for (i, (&tile, text)) in self.lines.iter().zip([title, prompt, "", &left]).enumerate() {
            tiles.set(tile, "string", text);
            tiles.set(tile, "x", 0.0);
            tiles.set(tile, "y", i as f32 * 30.0);
        }
        tiles.set(self.header, "user0", true);
        tiles.set(self.header, "user1", tiles.num(self.lines[3], "width"));
        tiles.set(self.header, "user2", 90.0 + tiles.num(self.lines[3], "height") * 0.5 - 8.0);
        for (i, &block) in self.guesses.iter().enumerate() {
            tiles.set(block, "visible", i < usize::from(hack.attempts));
        }

        for (i, &tile) in self.rows.iter().enumerate() {
            tiles.set(tile, "string", hack.row(i / ROWS, i % ROWS));
        }
        // La sélection en négatif, en deux morceaux quand un mot passe à la ligne.
        let advance = tiles.num(self.rows[0], "width") / (PREFIX + WIDTH) as f32;
        let row_height = tiles.num(self.rows[0], "height").max(1.0);
        let second = tiles.num(self.file, "_start_col2");
        let place = |cell: usize| {
            let line = cell / WIDTH;
            let x = (line / ROWS) as f32 * second + (PREFIX + cell % WIDTH) as f32 * advance;
            (x, (line % ROWS) as f32 * row_height)
        };
        let span = hack.span();
        let split = ((span.start / WIDTH + 1) * WIDTH).min(span.end);
        for (names, part) in [(["user0", "user1", "user2"], span.start..split), (["user3", "user4", "user5"], split..span.end)] {
            let (x, y) = if part.is_empty() { (-1.0, 0.0) } else { place(part.start) };
            tiles.set(self.file, names[0], String::from_utf8_lossy(&hack.cells[part]).into_owned());
            tiles.set(self.file, names[1], x);
            tiles.set(self.file, names[2], y);
        }

        for (i, &tile) in self.replies.iter().enumerate() {
            let line = hack.log.len().checked_sub(i + 1).map_or("", |n| hack.log[n].as_str());
            tiles.set(tile, "string", line);
        }
        tiles.set(self.entry, "string", hack.selection());
        tiles.set(self.log, "visible", true);
        tiles.set(self.menu, "user2", false);

        let hot = tiles.draw(self.frame, list, colors, placement);
        let mut hits = Vec::new();
        for spot in hot {
            let Some(line) = self.rows.iter().position(|&row| row == spot.tile) else { continue };
            let step = spot.rect.width / (PREFIX + WIDTH) as f32;
            hits.extend((0..WIDTH).map(|c| {
                let x = spot.rect.x + (PREFIX + c) as f32 * step;
                (Rect::new(x, spot.rect.y, step, spot.rect.height), line * WIDTH + c)
            }));
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &str = "STORY PLAYER\r\nABCD ABCE ABFF XYZW KLMN 1234 aBCD PLOTS THEMS WASTE POWER RULER GAMES WHOSE";

    fn hack(skill: u8) -> Hack {
        Hack::new(1, Lock { level: 0, key: 0 }, skill, WORDS, 77).unwrap()
    }

    #[test]
    fn a_page_holds_whole_words_of_one_length_and_the_password_among_them() {
        for seed in 1..200 {
            let h = Hack::new(1, Lock { level: 0, key: 0 }, 0, WORDS, seed * 7919).unwrap();
            assert!(h.words.iter().any(|(_, w)| *w == h.password));
            assert!(h.words.iter().all(|(at, w)| {
                &h.cells[*at..at + w.len()] == w.as_bytes() && w.len() == h.password.len()
            }));
            let letters = h.cells.iter().filter(|c| c.is_ascii_uppercase()).count();
            assert_eq!(letters, h.words.len() * h.password.len(), "aucun mot n'en recouvre un autre");
        }
        assert!(Hack::new(1, Lock { level: 100, key: 0 }, 100, WORDS, 1).is_none(), "pas de mots assez longs");
    }

    #[test]
    fn four_wrong_words_lock_the_terminal_and_the_right_one_opens_it() {
        let esm = EsmContents::default();
        let mut h = hack(0);
        let wrong: Vec<usize> = h.words.iter().filter(|(_, w)| *w != h.password).map(|(s, _)| *s).collect();
        for (i, &at) in wrong.iter().take(4).enumerate() {
            h.point(at + 1);
            let word = h.selection();
            let expected = if i == 3 { Outcome::LockedOut } else { Outcome::Refused };
            assert_eq!(h.confirm(&esm), expected);
            assert!(h.log.last().unwrap().starts_with(&format!(">{}/", h.likeness(&word))));
        }
        assert_eq!(h.confirm(&esm), Outcome::Nothing);

        let mut h = hack(0);
        h.point(h.words.iter().find(|(_, w)| *w == h.password).unwrap().0);
        assert_eq!(h.confirm(&esm), Outcome::Granted);
    }

    #[test]
    fn a_closed_pair_of_brackets_removes_a_wrong_answer_once() {
        let esm = EsmContents::default();
        let mut h = hack(0);
        h.cells.fill(b'.');
        h.words.retain(|(s, _)| *s > 40);
        let before = h.words.len();
        h.cells[2..6].copy_from_slice(b"(..)");
        h.cells[14] = b'[';
        h.cells[26] = b']';
        h.point(2);
        assert_eq!(h.selection(), "(..)");
        assert_eq!(h.confirm(&esm), Outcome::Gift);
        assert_eq!(h.words.len(), before - 1);
        assert_eq!(h.confirm(&esm), Outcome::Noise, "chaque paire ne sert qu'une fois");
        h.point(14);
        assert_eq!(h.selection(), "[", "la paire doit tenir sur sa ligne");
    }

    #[test]
    fn the_cursor_jumps_over_words_and_between_columns() {
        let mut h = hack(0);
        h.cells.fill(b'.');
        h.words = vec![(3, "ABCD".into())];
        h.cells[3..7].copy_from_slice(b"ABCD");
        h.point(2);
        h.steer(1, 0);
        assert_eq!(h.selection(), "ABCD");
        h.steer(1, 0);
        assert_eq!(h.cursor, 7);
        h.point(WIDTH - 1);
        h.steer(1, 0);
        assert_eq!(h.cursor, ROWS * WIDTH);
        h.steer(-1, 0);
        assert_eq!(h.cursor, WIDTH - 1);
        h.steer(0, -1);
        assert_eq!(h.cursor, ROWS * WIDTH - 1);
    }

    /// Le dictionnaire du jeu remplit une page à chaque difficulté.
    #[test]
    #[ignore]
    fn the_games_dictionary_serves_every_difficulty() {
        let vfs = crate::vfs::VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap();
        let words = String::from_utf8_lossy(&vfs.read(DICTIONARY).unwrap()).into_owned();
        for level in [0, 25, 50, 75, 100] {
            for seed in 1..50 {
                let h = Hack::new(1, Lock { level, key: 0 }, level, &words, seed * 104_729).unwrap();
                assert!(h.words.len() >= 12, "niveau {level} : {} mots", h.words.len());
            }
        }
    }
}

/// Le dictionnaire du jeu.
pub const DICTIONARY: &str = r"menus\falloutdict.txt";
