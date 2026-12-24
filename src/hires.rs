//! Les textures haute résolution, à la demande : téléchargées, vérifiées et rangées parmi les packs.
//!
//! C'est « FNV PBR » de spooknik, l'agrandissement des textures du jeu lui-même : 5 395 images aux
//! mêmes chemins, avec les mêmes dessins et les mêmes teintes. Son auteur en permet l'usage et le
//! partage si on le cite. Le moteur ne l'embarque pas et ne le télécharge qu'après un « Oui ».
//!
//! Le transfert passe par `curl`, livré avec Windows et présent sur presque tous les Linux. Une
//! coupure ou une fermeture du jeu ne perd rien : il reprend où il en était. L'archive est ensuite
//! dépliée à l'écart, chaque fichier contrôlé par sa somme CRC, et le dossier n'arrive parmi les
//! packs qu'une fois complet.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use rayon::prelude::*;

/// La version relue avant d'être proposée. Une mise à jour en ligne ne change rien ici.
const SOURCE: &str = "https://huggingface.co/datasets/spooknik/fnv-pbr/resolve/7a8f7e4949da7c9fdefd11d68648c8ad972d226b/";
const CREDITS: &str = "FNV PBR, par spooknik\r\nhttps://huggingface.co/datasets/spooknik/fnv-pbr\r\n\r\n\
Textures agrandies à partir de celles de Fallout: New Vegas, installées par REngine.\r\n\
Utilisation et partage permis en citant l'auteur, vente interdite.\r\n\
Les textures d'origine appartiennent à Bethesda Softworks.\r\n";
/// Déplier occupe trois fils : la partie continue sur les autres.
const THREADS: usize = 3;

pub struct Pack {
    /// Le choix de textures qu'il sert, dans `display::TEXTURE_SIZES`.
    pub level: u32,
    /// Son dossier parmi les packs. Le zéro le met avant ceux du joueur, qui gardent donc le dernier mot.
    folder: &'static str,
    file: &'static str,
    size: u64,
    /// Ce qu'il occupe une fois déplié.
    unpacked: u64,
}

const PACKS: [Pack; 2] = [
    Pack { level: 2, folder: "0 - FNV PBR 2K", file: "light/FNV-Upscaled-Light.zip", size: 9_437_295_605, unpacked: 14_301_201_672 },
    Pack { level: 3, folder: "0 - FNV PBR 4K", file: "full/FNV-Upscaled.zip", size: 17_231_713_578, unpacked: 26_934_969_608 },
];

impl Pack {
    pub fn of(level: u32) -> Option<&'static Self> {
        PACKS.iter().find(|pack| pack.level == level)
    }

    /// Ce qu'il faut télécharger, puis ce que ça occupe, en gigaoctets.
    pub fn weight(&self) -> [f32; 2] {
        [self.size, self.unpacked].map(|bytes| bytes as f32 / 1e9)
    }

    fn part(&self, dir: &Path) -> PathBuf {
        dir.join("Downloads").join(self.file.rsplit('/').next().unwrap_or(self.file))
    }
}

/// Le plus haut choix déjà servi par un pack installé d'ici, ou zéro.
pub fn installed(dir: &Path) -> u32 {
    let found = PACKS.iter().filter(|pack| dir.join("Packs").join(pack.folder).is_dir());
    found.map(|pack| pack.level).max().unwrap_or(0)
}

/// Une installation interrompue, à reprendre.
pub fn pending(dir: &Path) -> Option<u32> {
    PACKS.iter().find(|pack| pack.part(dir).is_file()).map(|pack| pack.level)
}

#[derive(Default)]
struct Shared {
    /// En millièmes.
    progress: AtomicU64,
    stop: AtomicBool,
}

/// L'installation en cours. L'abandonner garde ce qui est déjà téléchargé.
pub struct Install {
    level: u32,
    dir: PathBuf,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Install {
    /// `dir` : le dossier REngine du profil.
    pub fn start(dir: &Path, level: u32) -> Option<Self> {
        let pack = Pack::of(level)?;
        let shared = Arc::new(Shared::default());
        let (dir, state) = (dir.to_owned(), shared.clone());
        let place = dir.clone();
        let worker = std::thread::Builder::new()
            .name("textures-hd".into())
            .spawn(move || {
                download(pack, &place, &state)?;
                unpack(pack, &place, &state)
            })
            .ok()?;
        Some(Self { level, dir, shared, worker: Some(worker) })
    }

    pub fn percent(&self) -> u32 {
        (self.shared.progress.load(Ordering::Relaxed) / 10) as u32
    }

    /// Le résultat, une seule fois : le choix de textures servi, ou ce qui a échoué.
    pub fn finished(&mut self) -> Option<Result<u32, String>> {
        let worker = self.worker.take_if(|worker| worker.is_finished())?;
        let done = worker.join().unwrap_or_else(|_| Err("l'installation s'est arrêtée".into()));
        Some(done.map(|()| self.level))
    }

    /// Renonce : ce qui était téléchargé est effacé.
    pub fn abandon(mut self) {
        self.halt();
        if let Some(pack) = Pack::of(self.level) {
            let _ = fs::remove_file(pack.part(&self.dir));
        }
    }

    fn halt(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Retire le pack 2K quand le 4K, qui couvre les mêmes fichiers, vient de le remplacer.
pub fn tidy(dir: &Path, level: u32) {
    for old in PACKS.iter().filter(|pack| pack.level < level) {
        // Sorti des packs d'un coup, puis effacé tranquillement.
        let trash = dir.join("Downloads").join("ancien");
        if fs::rename(dir.join("Packs").join(old.folder), &trash).is_ok() {
            std::thread::spawn(move || fs::remove_dir_all(trash));
        }
    }
}

fn halted(shared: &Shared) -> Result<(), String> {
    if shared.stop.load(Ordering::Relaxed) { Err("installation arrêtée".into()) } else { Ok(()) }
}

fn trouble(what: &str) -> impl Fn(io::Error) -> String {
    move |error| match error.kind() {
        io::ErrorKind::StorageFull => "le disque est plein".into(),
        _ => format!("{what} : {error}"),
    }
}

fn download(pack: &Pack, dir: &Path, shared: &Shared) -> Result<(), String> {
    let part = pack.part(dir);
    fs::create_dir_all(dir.join("Downloads")).map_err(trouble("création du dossier"))?;
    let have = || fs::metadata(&part).map_or(0, |meta| meta.len());
    if have() > pack.size {
        fs::remove_file(&part).map_err(trouble("reprise"))?;
    }
    // Réserver la place d'un coup dit tout de suite si elle manque, plutôt qu'au bout de dix minutes.
    let probe = dir.join("Downloads").join("place");
    let room = File::create(&probe).and_then(|file| file.set_len(pack.size - have() + pack.unpacked));
    let _ = fs::remove_file(&probe);
    if room.is_err() {
        let need = (pack.size - have() + pack.unpacked) as f32 / 1e9;
        return Err(format!("il faut {need:.0} Go libres sur le disque"));
    }
    if have() == pack.size {
        return Ok(());
    }

    let mut child = curl()
        .args(["--fail", "--location", "--silent", "--show-error", "--proto", "=https", "--proto-redir", "=https"])
        .args(["--retry", "5", "--connect-timeout", "20", "--speed-limit", "1000", "--speed-time", "60"])
        .args(["--continue-at", "-", "--output"])
        .arg(&part)
        .arg(format!("{SOURCE}{}", pack.file))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(trouble("curl est introuvable"))?;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(trouble("téléchargement"))? {
            break status;
        }
        if let Err(stopped) = halted(shared) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(stopped);
        }
        // Le transfert compte pour neuf dixièmes : déplier va bien plus vite.
        shared.progress.store(have() * 900 / pack.size, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(200));
    };
    if status.success() && have() == pack.size {
        return Ok(());
    }
    let mut said = String::new();
    let _ = child.stderr.take().map(|mut pipe| pipe.read_to_string(&mut said));
    Err(match (status.code(), said.trim()) {
        (Some(23), _) => "le disque est plein".into(),
        (Some(6 | 7), _) => "pas de connexion".into(),
        (_, "") => "téléchargement incomplet".into(),
        (_, said) => format!("téléchargement impossible : {said}"),
    })
}

/// Celui de Windows d'abord : un autre `curl` du PATH peut être plus ancien. Sans fenêtre noire.
fn curl() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        let system = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32/curl.exe"));
        let mut command = Command::new(system.filter(|path| path.is_file()).unwrap_or_else(|| "curl".into()));
        command.creation_flags(NO_WINDOW);
        command
    }
    #[cfg(not(windows))]
    Command::new("curl")
}

fn unpack(pack: &Pack, dir: &Path, shared: &Shared) -> Result<(), String> {
    let (part, fresh) = (pack.part(dir), dir.join("Downloads").join(pack.folder));
    let _ = fs::remove_dir_all(&fresh);
    let done = extract(&part, &fresh, shared);
    if let Err(error) = done {
        let _ = fs::remove_dir_all(&fresh);
        // Une archive abîmée ne se répare pas en reprenant. Un arrêt ou un disque plein, si.
        if matches!(error, Broken::Archive) {
            let _ = fs::remove_file(&part);
        }
        return Err(error.to_string());
    }
    fs::write(fresh.join("CREDITS.txt"), CREDITS).map_err(trouble("écriture"))?;
    let packs = dir.join("Packs");
    fs::create_dir_all(&packs).map_err(trouble("création du dossier"))?;
    fs::rename(&fresh, packs.join(pack.folder)).map_err(trouble("mise en place"))?;
    let _ = fs::remove_file(part);
    Ok(())
}

#[derive(Debug)]
enum Broken {
    Archive,
    Disk(String),
}

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Archive => f.write_str("l'archive est abîmée, il faut la télécharger de nouveau"),
            Self::Disk(said) => f.write_str(said),
        }
    }
}

/// Déplie les textures d'une archive `.zip`.
fn extract(archive: &Path, to: &Path, shared: &Shared) -> Result<(), Broken> {
    let disk = |error: io::Error| Broken::Disk(trouble("écriture")(error));
    let file = File::open(archive).map_err(disk)?;
    // SAFETY : l'archive est à nous seuls, et plus rien ne l'écrit une fois téléchargée.
    let bytes = unsafe { memmap2::Mmap::map(&file) }.map_err(disk)?;
    let entries = entries(&bytes).ok_or(Broken::Archive)?;
    let total = entries.iter().map(|entry| entry.size).sum::<u64>().max(1);
    let written = AtomicU64::new(0);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(THREADS).build().map_err(|e| Broken::Disk(e.to_string()))?;
    pool.install(|| {
        entries.par_iter().try_for_each(|entry| {
            halted(shared).map_err(Broken::Disk)?;
            let content = entry.read(&bytes).ok_or(Broken::Archive)?;
            let path = entry.path.iter().fold(to.to_owned(), |path, part| path.join(part));
            fs::create_dir_all(path.parent().unwrap_or(to)).map_err(disk)?;
            File::create(path).and_then(|mut file| file.write_all(&content)).map_err(disk)?;
            let sum = written.fetch_add(entry.size, Ordering::Relaxed) + entry.size;
            shared.progress.store(900 + sum * 100 / total, Ordering::Relaxed);
            Ok(())
        })
    })
}

struct Entry {
    path: Vec<String>,
    deflated: bool,
    crc: u32,
    packed: u64,
    size: u64,
    at: u64,
}

impl Entry {
    fn read(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let at = usize::try_from(self.at).ok()?;
        let head = bytes.get(at..)?;
        if le(head, 0, 4)? != 0x0403_4b50 {
            return None;
        }
        let start = 30 + le(head, 26, 2)? as usize + le(head, 28, 2)? as usize;
        let data = head.get(start..)?.get(..usize::try_from(self.packed).ok()?)?;
        let mut out = Vec::with_capacity(usize::try_from(self.size).ok()?);
        if self.deflated {
            // Jamais plus que la taille annoncée : une archive piégée ne remplit pas la mémoire.
            flate2::read::DeflateDecoder::new(data).take(self.size + 1).read_to_end(&mut out).ok()?;
        } else {
            out.extend_from_slice(data);
        }
        let mut crc = flate2::Crc::new();
        crc.update(&out);
        (out.len() as u64 == self.size && crc.sum() == self.crc).then_some(out)
    }
}

/// Un entier de `n` octets, petit-boutiste.
fn le(bytes: &[u8], at: usize, n: usize) -> Option<u64> {
    let field = bytes.get(at..at.checked_add(n)?)?;
    Some(field.iter().rev().fold(0, |sum, &b| sum << 8 | u64::from(b)))
}

/// Les textures que liste le sommaire d'un `.zip`, au-delà de quatre gigaoctets compris.
fn entries(bytes: &[u8]) -> Option<Vec<Entry>> {
    const MARK: [u8; 4] = [b'P', b'K', 5, 6];
    let from = bytes.len().saturating_sub(65_557);
    let end = from + bytes[from..].windows(4).rposition(|window| window == MARK)?;
    let (mut count, mut at) = (le(bytes, end + 10, 2)?, le(bytes, end + 16, 4)?);
    if let Some(locator) = end.checked_sub(20).filter(|&at| le(bytes, at, 4) == Some(0x0706_4b50)) {
        let wide = le(bytes, locator + 8, 8)? as usize;
        if le(bytes, wide, 4)? != 0x0606_4b50 {
            return None;
        }
        (count, at) = (le(bytes, wide + 32, 8)?, le(bytes, wide + 48, 8)?);
    }
    let mut at = usize::try_from(at).ok()?;
    let mut out = Vec::new();
    for _ in 0..count {
        if le(bytes, at, 4)? != 0x0201_4b50 {
            return None;
        }
        let [name, extra, comment] = [28, 30, 32].map(|field| le(bytes, at + field, 2).map(|n| n as usize));
        let (name, extra, comment) = (name?, extra?, comment?);
        let mut entry = Entry {
            path: Vec::new(),
            deflated: match le(bytes, at + 10, 2)? { 0 => false, 8 => true, _ => return None },
            crc: le(bytes, at + 16, 4)? as u32,
            packed: le(bytes, at + 20, 4)?,
            size: le(bytes, at + 24, 4)?,
            at: le(bytes, at + 42, 4)?,
        };
        // Les valeurs trop grandes pour quatre octets suivent, dans cet ordre, sous l'étiquette 1.
        let (mut field, last) = (at + 46 + name, at + 46 + name + extra);
        while field + 4 <= last {
            let size = le(bytes, field + 2, 2)? as usize;
            if le(bytes, field, 2)? == 1 {
                let mut value = field + 4;
                for slot in [&mut entry.size, &mut entry.packed, &mut entry.at] {
                    if *slot == 0xffff_ffff {
                        *slot = le(bytes, value, 8)?;
                        value += 8;
                    }
                }
            }
            field += 4 + size;
        }
        if let Some(path) = texture(&String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name)?)) {
            entry.path = path;
            out.push(entry);
        }
        at = last + comment;
    }
    Some(out)
}

/// Le chemin d'une texture de l'archive, ou rien : ni notice, ni dossier, ni chemin qui sorte du pack.
fn texture(name: &str) -> Option<Vec<String>> {
    let parts: Vec<String> = name.split(['/', '\\']).map(str::to_lowercase).collect();
    let sound = parts.iter().all(|part| !part.is_empty() && !part.starts_with('.') && !part.contains(':'));
    (sound && parts[0] == "textures" && parts.last()?.ends_with(".dds")).then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un `.zip` minimal, aux grandes valeurs dans le champ étendu si `wide`.
    fn zip(files: &[(&str, &[u8], bool)], wide: bool) -> Vec<u8> {
        let (mut out, mut index) = (Vec::new(), Vec::new());
        let words = |out: &mut Vec<u8>, list: &[(u64, usize)]| list.iter().for_each(|&(v, n)| out.extend(&v.to_le_bytes()[..n]));
        for &(name, content, deflated) in files {
            let mut crc = flate2::Crc::new();
            crc.update(content);
            let data = if deflated {
                let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(content).unwrap();
                encoder.finish().unwrap()
            } else {
                content.to_vec()
            };
            let (at, method, sum) = (out.len() as u64, if deflated { 8 } else { 0 }, u64::from(crc.sum()));
            let (packed, size, long) = (data.len() as u64, content.len() as u64, name.len() as u64);
            words(&mut out, &[(0x0403_4b50, 4), (45, 2), (0, 2), (method, 2), (0, 4), (sum, 4), (packed, 4), (size, 4), (long, 2), (0, 2)]);
            out.extend(name.as_bytes());
            out.extend(&data);
            let short = |v: u64| if wide { 0xffff_ffff } else { v };
            words(&mut index, &[(0x0201_4b50, 4), (45, 4), (0, 2), (method, 2), (0, 4), (sum, 4), (short(packed), 4), (short(size), 4)]);
            words(&mut index, &[(long, 2), (if wide { 28 } else { 0 }, 2), (0, 2), (0, 8), (short(at), 4)]);
            index.extend(name.as_bytes());
            if wide {
                words(&mut index, &[(1, 2), (24, 2), (size, 8), (packed, 8), (at, 8)]);
            }
        }
        let (at, long, count) = (out.len() as u64, index.len() as u64, files.len() as u64);
        out.extend(index);
        if wide {
            let end = out.len() as u64;
            words(&mut out, &[(0x0606_4b50, 4), (44, 8), (45, 4), (0, 8), (count, 8), (count, 8), (long, 8), (at, 8)]);
            words(&mut out, &[(0x0706_4b50, 4), (0, 4), (end, 8), (1, 4)]);
        }
        let short = |v: u64, n: usize| if wide { (u64::MAX, n) } else { (v, n) };
        words(&mut out, &[(0x0605_4b50, 4), (0, 4), short(count, 2), short(count, 2), short(long, 4), short(at, 4), (0, 2)]);
        out
    }

    #[test]
    fn an_archive_gives_its_textures_and_nothing_outside_the_pack() {
        let files: [(&str, &[u8], bool); 6] = [
            ("Textures/Sol/Herbe.DDS", &[7; 5000], true),
            ("textures\\mur.dds", b"brique", false),
            ("lisez-moi.txt", b"bonjour", true),
            ("textures/../../ailleurs.dds", b"non", false),
            ("textures/c:/ailleurs.dds", b"non", false),
            ("textures/sol/", b"", false),
        ];
        let dir = std::env::temp_dir().join(format!("fnv-hires-{}", std::process::id()));
        for wide in [false, true] {
            let archive = dir.join("a.zip");
            fs::create_dir_all(&dir).unwrap();
            fs::write(&archive, zip(&files, wide)).unwrap();
            let shared = Shared::default();
            extract(&archive, &dir.join("sorti"), &shared).unwrap();
            assert_eq!(fs::read(dir.join("sorti/textures/sol/herbe.dds")).unwrap(), [7; 5000]);
            assert_eq!(fs::read(dir.join("sorti/textures/mur.dds")).unwrap(), b"brique");
            assert_eq!(fs::read_dir(dir.join("sorti")).unwrap().count(), 1);
            assert_eq!(shared.progress.load(Ordering::Relaxed), 1000);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_damaged_archive_is_refused() {
        let good = zip(&[("textures/mur.dds", b"brique rouge", false)], false);
        let list = entries(&good).unwrap();
        assert_eq!(list[0].read(&good).unwrap(), b"brique rouge");
        let mut bad = good.clone();
        let at = bad.windows(6).position(|w| w == b"brique").unwrap();
        bad[at] ^= 1;
        assert!(list[0].read(&bad).is_none(), "la somme ne correspond plus");
        assert!(entries(&good[..good.len() - 30]).is_none(), "coupée avant la fin");
        assert!(entries(b"").is_none());
    }

    #[test]
    fn an_installed_pack_and_an_interrupted_one_are_recognised() {
        let dir = std::env::temp_dir().join(format!("fnv-hires-etat-{}", std::process::id()));
        assert_eq!((installed(&dir), pending(&dir)), (0, None));
        fs::create_dir_all(dir.join("Packs/0 - FNV PBR 2K")).unwrap();
        fs::create_dir_all(dir.join("Downloads")).unwrap();
        fs::write(dir.join("Downloads/FNV-Upscaled.zip"), b"PK").unwrap();
        assert_eq!((installed(&dir), pending(&dir)), (2, Some(3)));
        fs::create_dir_all(dir.join("Packs/0 - FNV PBR 4K")).unwrap();
        assert_eq!(installed(&dir), 3);
        tidy(&dir, 3);
        assert!(!dir.join("Packs/0 - FNV PBR 2K").exists());
        assert_eq!(installed(&dir), 3);
        std::thread::sleep(Duration::from_millis(100));
        fs::remove_dir_all(dir).unwrap();
    }

    /// À lancer à la main : `RENGINE_HIRES_DIR` désigne un dossier d'essai, où une archive coupée se
    /// complète par le réseau avant de se déplier. Neuf gigaoctets : jamais avec les autres tests.
    #[test]
    #[ignore = "télécharge et déplie un vrai pack"]
    fn the_real_pack_resumes_and_installs() {
        let Some(dir) = std::env::var_os("RENGINE_HIRES_DIR").map(PathBuf::from) else { return };
        let level = pending(&dir).unwrap_or(2);
        let mut install = Install::start(&dir, level).unwrap();
        let mut last = u32::MAX;
        let done = loop {
            if install.percent() != last {
                last = install.percent();
                println!("{last} %");
            }
            if let Some(done) = install.finished() {
                break done;
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        assert_eq!(done, Ok(level));
        assert_eq!((installed(&dir), pending(&dir)), (level, None));
    }
}
