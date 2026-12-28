use super::*;
use crate::formats::esm::{EsmContents, parse_sources};

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [&sig[..], &(data.len() as u16).to_le_bytes(), data].concat()
}

fn record(sig: &[u8; 4], form: u32, flags: u32, body: &[Vec<u8>]) -> Vec<u8> {
    let body = body.concat();
    let words = [body.len() as u32, flags, form, 0, 15].map(u32::to_le_bytes).concat();
    [&sig[..], &words, &body].concat()
}

fn group(label: &[u8; 4], kind: i32, inside: &[Vec<u8>]) -> Vec<u8> {
    let inside = inside.concat();
    let size = (HEADER_SIZE + inside.len()) as u32;
    [&b"GRUP"[..], &size.to_le_bytes(), label, &kind.to_le_bytes(), &[0; 8], &inside].concat()
}

fn header(masters: &[&str]) -> Vec<u8> {
    let names: Vec<_> = masters.iter().map(|m| sub(b"MAST", format!("{m}\0").as_bytes())).collect();
    record(b"TES4", 0, 0, &names)
}

fn name(text: &str) -> Vec<u8> {
    sub(b"EDID", format!("{text}\0").as_bytes())
}

fn id(form: u32) -> [u8; 4] {
    form.to_le_bytes()
}

fn posed(form: u32, base: u32, x: f32, flags: u32) -> Vec<u8> {
    let place = [x, 0.0, 0.0, 0.0, 0.0, 0.0].map(f32::to_le_bytes).concat();
    record(b"REFR", form, flags, &[sub(b"NAME", &id(base)), sub(b"DATA", &place)])
}

/// Un intérieur `cell` et ce qu'il contient, dans ses groupes.
fn room(cell: Vec<u8>, form: u32, inside: &[Vec<u8>]) -> Vec<u8> {
    let children = group(&id(form), 6, &[group(&id(form), 9, inside)]);
    group(b"CELL", 0, &[group(&[0; 4], 2, &[group(&[0; 4], 3, &[cell, children])])])
}

fn merged(files: &[Vec<u8>]) -> EsmContents {
    read_region(files, None)
}

fn read_region(files: &[Vec<u8>], region: Option<crate::formats::esm::TerrainRegion<'_>>) -> EsmContents {
    let names = ["FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm"];
    let order: Vec<Plugin> = names
        .iter()
        .map(|name| Plugin { path: name.into(), name: name.to_string(), rank: official_rank(name).unwrap() })
        .collect();
    let sources: Vec<Source> = files.iter().zip(&order).map(|(data, p)| Source::new(data, p.rank, &order)).collect();
    parse_sources(&sources, None, region)
}

#[test]
fn circular_masters_are_loaded_once_before_the_requested_file() {
    let dir = std::env::temp_dir().join(format!("rengine-cycle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("A.esm"), header(&["B.esm", "Base.esm"])).unwrap();
    std::fs::write(dir.join("B.esm"), header(&["A.esm", "Base.esm"])).unwrap();
    std::fs::write(dir.join("Base.esm"), header(&[])).unwrap();
    let order = LoadOrder::find(&dir, "A.esm", false);
    std::fs::remove_dir_all(dir).unwrap();
    let loaded: Vec<_> = order.plugins().iter().map(|p| (p.name.as_str(), p.rank)).collect();
    assert_eq!(loaded, [("Base.esm", 0), ("B.esm", 10), ("A.esm", 11)]);
}

#[test]
fn the_last_plugin_cannot_take_the_runtime_rank_or_wrap_to_zero() {
    let mut order = LoadOrder::default();
    order.plugins.push(Plugin { path: PathBuf::new(), name: "Fin.esm".into(), rank: 0xFE });
    order.add(Path::new("."), "UnDeTrop.esm", 0, &mut HashSet::new());
    assert_eq!(order.plugins().len(), 1);
}

#[test]
fn each_dlc_keeps_its_rank_whatever_is_installed() {
    assert_eq!(official_rank("falloutnv.ESM"), Some(0));
    assert_eq!(official_rank("LONESOMEROAD.esm"), Some(4));
    assert_eq!(official_rank("YUP.esm"), None);
}

#[test]
fn a_dlc_keeps_its_own_relief_textures_and_water_outside_the_requested_region() {
    use crate::formats::esm::{CELL_HAS_WATER, LAND_GRID, TerrainRegion};
    let base = [header(&[]), record(b"WRLD", 1, 0, &[name("Carte")])].concat();
    let mut cells = Vec::new();
    for (i, x) in [-5i32, -4, 2, 3].into_iter().enumerate() {
        let form = 0x0100_0100 + 2 * i as u32;
        let grid = [x.to_le_bytes(), id(0)].concat();
        cells.push(record(b"CELL", form, 0, &[sub(b"XCLC", &grid), sub(b"DATA", &[CELL_HAS_WATER])]));
        let shape = sub(b"VHGT", &[0; 4 + LAND_GRID * LAND_GRID]);
        let paint = sub(b"BTXT", &[id(0x0100_0010), id(0)].concat());
        cells.push(record(b"LAND", form + 1, 0, &[shape, paint]));
    }
    // L'objet vient après les LAND. Son abscisse est dans la cellule -1.
    cells.push(posed(0x0100_0200, 1, -0.5, 0));
    let level = sub(b"DNAM", &[id(0), 8f32.to_le_bytes()].concat());
    let dlc = [
        header(&["FalloutNV.esm"]),
        record(b"WRLD", 0x0100_0020, 0, &[name("Port"), level]),
        group(&id(0x0100_0020), GRUP_WORLD_CHILDREN, &cells),
    ].concat();
    let region = TerrainRegion { worldspace: "Carte", center: (100, 0), radius: Some(0) };
    let mut esm = read_region(&[base, header(&["FalloutNV.esm"]), dlc], Some(region));
    esm.open_worlds(1);
    assert!(esm.interiors[&0x0200_0020].open);
    assert_eq!(esm.lands.iter().map(|l| l.grid.0).collect::<Vec<_>>(), [-4, 2]);
    assert!(esm.lands.iter().all(|l| l.worldspace == 0x0200_0020 && l.base_textures[0] == Some(0x0200_0010)));
    assert_eq!(esm.waters.len(), 2);
    assert!(esm.waters.iter().all(|w| w.worldspace == 0x0200_0020 && w.height == 8.0));
}

/// Deux DLC donnent le même numéro à deux objets : ils ne doivent plus se confondre, ni dans leur
/// en-tête, ni là où une référence les désigne.
#[test]
fn a_form_is_translated_in_headers_labels_and_fields() {
    let dlc = |cell: &str, model: &str| {
        [
            header(&["FalloutNV.esm"]),
            group(b"STAT", 0, &[record(b"STAT", 0x0100_0800, 0, &[name(model), sub(b"MODL", b"a.nif\0")])]),
            room(
                record(b"CELL", 0x0100_0900, 0, &[name(cell)]),
                0x0100_0900,
                &[posed(0x0100_0901, 0x0100_0800, 1.0, 0), posed(0x0100_0902, 0x10, 2.0, 0)],
            ),
        ]
        .concat()
    };
    let base = [header(&[]), group(b"STAT", 0, &[record(b"STAT", 0x10, 0, &[name("Mur"), sub(b"MODL", b"m.nif\0")])])];
    let esm = merged(&[base.concat(), dlc("Villa", "Casino"), dlc("Zion", "Falaise")]);
    assert_eq!(esm.forms_by_name["casino"], 0x0100_0800);
    assert_eq!(esm.forms_by_name["falaise"], 0x0200_0800);
    let bases = |cell: u32| esm.interiors[&cell].references.iter().map(|r| (r.form_id, r.base_id)).collect::<Vec<_>>();
    assert_eq!(bases(0x0100_0900), [(0x0100_0901, 0x0100_0800), (0x0100_0902, 0x10)]);
    assert_eq!(bases(0x0200_0900), [(0x0200_0901, 0x0200_0800), (0x0200_0902, 0x10)]);
}

#[test]
fn form_translation_resumes_after_extended_and_empty_fields() {
    let fields = |id: u32| {
        let mut body = sub(b"XXXX", &65_536u32.to_le_bytes());
        let mut extended = vec![0; 65_536];
        extended[..4].copy_from_slice(&id.to_le_bytes());
        body.extend(sub(b"CNTO", &extended));
        body.extend(sub(b"NAME", &[]));
        body.extend(sub(b"NAME", &id.to_le_bytes()));
        // Le dernier champ est coupé, ses octets doivent rester intacts.
        body.extend(sub(b"NAME", &0x0100_0001u32.to_le_bytes()));
        body.pop();
        body
    };
    let mut body = fields(0x0100_0001);
    let source = Source { data: &[], ranks: vec![Some(0), Some(2)] };
    source.translate(b"REFR", &mut body);
    assert!(body == fields(0x0200_0001));
}

#[test]
fn every_kind_of_field_is_translated() {
    let source = Source { data: &[], ranks: vec![Some(0), Some(3)] };
    let translated = |record: &[u8; 4], sig: &[u8; 4], data: &[u8]| {
        let mut body = sub(sig, data);
        source.translate(record, &mut body);
        body[6..].to_vec()
    };
    let own = id(0x0100_0001);
    let global = id(0x0300_0001);
    // Une condition : ses paramètres toujours, sa valeur seulement si c'est une globale.
    for (head, value) in [(0, own), (4, global)] {
        let ctda = [&[head, 0, 0, 0][..], &own, &[72, 0, 0, 0], &own, &[0; 4], &[2, 0, 0, 0], &own].concat();
        let wanted = [&[head, 0, 0, 0][..], &value, &[72, 0, 0, 0], &global, &[0; 4], &[2, 0, 0, 0], &global].concat();
        assert_eq!(translated(b"INFO", b"CTDA", &ctda), wanted);
    }
    // Les drapeaux d'une réplique ressemblent à un FormID et n'en sont pas un, le bytecode non plus.
    assert_eq!(translated(b"INFO", b"DATA", &own), own);
    assert_eq!(translated(b"SCPT", b"SCDA", &own), own);
    assert_eq!(translated(b"SCPT", b"SCRO", &own), global);
    // Un maître, un nombre et un octet haut inconnu ne bougent pas.
    for kept in [id(0x14), id(0xFFFF_FFFF), 1.0f32.to_le_bytes(), id(0x0200_0001)] {
        assert_eq!(translated(b"REFR", b"XCNT", &kept), kept);
    }
    let swap = |form: [u8; 4]| [&[1, 0, 0, 0, 3, 0, 0, 0][..], b"Mur", &form, &[0; 4]].concat();
    assert_eq!(translated(b"STAT", b"MODS", &swap(own)), swap(global));
    assert_eq!(translated(b"LVLI", b"LVLO", &[&[1, 0, 0, 0][..], &own, &[1, 0, 0, 0]].concat())[4..8], global);
    // Un champ coupé court ne fait rien planter.
    assert_eq!(translated(b"PACK", b"PLDT", &[0; 6]), [0; 6]);
}

/// Une pièce du jeu qu'un DLC réécrit garde ses meubles ; ceux qu'il déplace ne se dédoublent pas,
/// ceux qu'il supprime disparaissent, ceux qu'il ajoute s'ajoutent.
#[test]
fn a_later_plugin_replaces_moves_deletes_and_adds() {
    let base = [
        header(&[]),
        room(
            record(b"CELL", 0x50, 0, &[name("Saloon")]),
            0x50,
            &[posed(0x51, 0x10, 1.0, 0), posed(0x52, 0x10, 2.0, 0), posed(0x53, 0x10, 3.0, 0)],
        ),
    ];
    let dlc = [
        header(&["FalloutNV.esm"]),
        room(
            record(b"CELL", 0x50, 0, &[name("Saloon"), sub(b"FULL", b"Le saloon\0")]),
            0x50,
            &[posed(0x52, 0x10, 20.0, 0), posed(0x53, 0x10, 3.0, DELETED), posed(0x0100_0001, 0x10, 4.0, 0)],
        ),
    ];
    for order in [vec![base.concat(), dlc.concat()], vec![base.concat(), dlc.concat(), dlc.concat()]] {
        let last = order.len() as u32 - 1;
        let esm = merged(&order);
        let cell = &esm.interiors[&0x50];
        assert_eq!(cell.name, "Le saloon");
        let mut found: Vec<_> = cell.references.iter().map(|r| (r.form_id, r.position[0])).collect();
        found.sort_by_key(|&(form, _)| form);
        let added = (1..=last).map(|rank| (rank << 24 | 1, 4.0));
        assert_eq!(found, [(0x51, 1.0), (0x52, 20.0)].into_iter().chain(added).collect::<Vec<_>>());
        assert!(!esm.bases.contains_key(&0x53));
    }
}

/// Ce que la nouvelle version d'un record ne dit plus ne doit pas survivre de l'ancienne, sauf son
/// nom : les scripts déjà écrits le citent.
#[test]
fn nothing_of_a_replaced_record_remains_but_its_name() {
    let door = |form: u32, body: &[Vec<u8>]| group(b"DOOR", 0, &[record(b"DOOR", form, 0, body)]);
    let old = [name("Porte"), sub(b"FULL", b"La porte\0"), sub(b"SCRI", &id(0x99)), sub(b"MODL", b"p.nif\0")];
    let base = [header(&[]), door(0x10, &old)].concat();
    let dlc = [header(&["FalloutNV.esm"]), door(0x10, &[name("Grille"), sub(b"MODL", b"g.nif\0")])].concat();
    let esm = merged(&[base, dlc]);
    assert_eq!(esm.base_objects[&0x10].model, "g.nif");
    assert!(!esm.object_scripts.contains_key(&0x10) && !esm.names.contains_key(&0x10));
    assert_eq!((esm.forms_by_name["porte"], esm.forms_by_name["grille"]), (0x10, 0x10));
}

/// Les répliques d'un DLC : à la suite de celle qu'elles nomment, sinon au rang de leur quête.
#[test]
fn new_lines_find_their_place_in_a_topic() {
    let quest = |form: u32, priority: u8| record(b"QUST", form, 0, &[sub(b"DATA", &[0, priority, 0, 0, 0, 0, 0, 0])]);
    let line = |form: u32, quest: u32, after: u32| {
        record(b"INFO", form, 0, &[sub(b"QSTI", &id(quest)), sub(b"PNAM", &id(after))])
    };
    let topic = |form: u32, lines: &[Vec<u8>]| [record(b"DIAL", form, 0, &[name("GREETING")]), group(&id(form), 7, lines)].concat();
    let base = [
        header(&[]),
        group(b"QUST", 0, &[quest(1, 80), quest(2, 0)]),
        group(b"DIAL", 0, &[topic(0x10, &[line(0x11, 1, 0), line(0x12, 1, 0), line(0x13, 2, 0)])]),
    ];
    let dlc = [
        header(&["FalloutNV.esm"]),
        group(b"QUST", 0, &[quest(0x0100_0001, 55)]),
        group(
            b"DIAL",
            0,
            &[
                topic(
                    0x10,
                    &[
                        line(0x0100_0011, 0x0100_0001, 0),
                        line(0x0100_0012, 0x0100_0001, 0x0100_0011),
                        // Réécrite sans changer de place, puis une autre glissée derrière la première.
                        line(0x12, 1, 0),
                        line(0x0100_0013, 0x0100_0001, 0x11),
                    ],
                ),
                topic(0x0100_0010, &[line(0x0100_0020, 0x0100_0001, 0), line(0x0100_0021, 1, 0)]),
            ],
        ),
    ];
    let esm = merged(&[base.concat(), dlc.concat()]);
    assert_eq!(esm.topics[&0x10].infos, [0x11, 0x0100_0013, 0x12, 0x0100_0011, 0x0100_0012, 0x13]);
    assert_eq!(esm.topics[&0x0100_0010].infos, [0x0100_0020, 0x0100_0021], "l'ordre du fichier");
}

#[test]
fn a_dlc_requested_by_path_keeps_its_rank_and_folder() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("rengine-dlc-path-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    std::fs::write(dir.join("falloutnv.ESM"), header(&[]))?;
    let item = record(b"GLOB", 0x0100_0001, 0, &[name("Zion"), sub(b"FLTV", &2.0f32.to_le_bytes())]);
    let dlc = [header(&["FalloutNV.esm"]), group(b"GLOB", 0, &[item])].concat();
    std::fs::write(dir.join("honestHEARTS.esm"), dlc)?;
    let named = LoadOrder::find(&dir, "./HonestHearts.esm", false).load(None)?;
    let all = LoadOrder::find(&dir, "./HonestHearts.esm", true).load(None)?;
    std::fs::remove_dir_all(dir)?;
    for esm in [named, all] {
        assert_eq!(esm.plugins.len(), 2);
        assert_eq!(esm.forms_by_name["zion"], 0x0200_0001);
        assert_eq!(esm.filed_under(0x0200_0001), ("honesthearts.esm", 1));
    }
    Ok(())
}

#[test]
fn finds_mixed_case_dlc_and_their_masters() {
    let dir = std::env::temp_dir().join(format!("rengine-case-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("falloutnv.ESM"), header(&[])).unwrap();
    std::fs::write(dir.join("honestHEARTS.esm"), header(&["FalloutNV.esm"])).unwrap();
    let ranks = |name, dlc| {
        let esm = LoadOrder::find(&dir, name, dlc).load(None).unwrap();
        esm.plugins.into_iter().map(|(rank, _)| rank).collect::<Vec<_>>()
    };
    let installed = ranks("FalloutNV.esm", true);
    let named = ranks("HonestHearts.esm", false);
    let alone = ranks("FALLOUTNV.ESM", false);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(installed, [0, 2]);
    assert_eq!(named, [0, 2]);
    assert_eq!(alone, [0]);
}

/// Un DLC illisible ne prive pas du jeu ; le jeu illisible, si.
#[test]
fn a_broken_dlc_is_left_out() {
    let dir = std::env::temp_dir().join(format!("rengine-plugins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let glob = |form: u32, called: &str| record(b"GLOB", form, 0, &[name(called), sub(b"FLTV", &2.0f32.to_le_bytes())]);
    std::fs::write(dir.join("FalloutNV.esm"), [header(&[]), group(b"GLOB", 0, &[glob(1, "Jeu")])].concat()).unwrap();
    std::fs::write(dir.join("DeadMoney.esm"), b"rien de bon").unwrap();
    let good = [header(&["FalloutNV.esm"]), group(b"GLOB", 0, &[glob(0x0100_0001, "Zion")])].concat();
    // Coupé au milieu de son second record : le premier se lit.
    let cut = [good.clone(), glob(0x0100_0002, "Perdu")].concat();
    std::fs::write(dir.join("HonestHearts.esm"), &cut[..cut.len() - 3]).unwrap();

    let esm = LoadOrder::find(&dir, "FalloutNV.esm", true).load(None).unwrap();
    assert_eq!((esm.global("jeu", 0.0), esm.global("zion", 0.0), esm.global("perdu", 0.0)), (2.0, 2.0, 0.0));
    assert_eq!(esm.forms_by_name["zion"], 0x0200_0001);
    let ranks: Vec<_> = esm.plugins.iter().map(|(rank, _)| *rank).collect();
    assert_eq!(ranks, [0, 2]);

    let alone = LoadOrder::find(&dir, "FalloutNV.esm", false);
    assert_eq!(alone.plugins().len(), 1);
    // Un DLC demandé par son nom amène son maître avec lui, et garde son rang.
    let named = LoadOrder::find(&dir, "honesthearts.esm", false);
    assert_eq!(named.plugins().iter().map(|p| p.rank).collect::<Vec<_>>(), [0, 2]);
    std::fs::remove_file(dir.join("FalloutNV.esm")).unwrap();
    assert!(alone.load(None).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

// --- Sur les données du jeu -----------------------------------------------------------------

fn installed(dlc: bool) -> LoadOrder {
    LoadOrder::find(&crate::vfs::installed_data(), crate::DEFAULT_ESM, dlc)
}

/// Chaque record d'un plugin : signature, FormID et corps, décompressé.
fn records(data: &[u8], mut found: impl FnMut(&[u8], u32, &mut Vec<u8>)) {
    let (mut pos, mut body) = (0usize, Vec::new());
    while pos + HEADER_SIZE <= data.len() {
        let (sig, size, flags) = (&data[pos..pos + 4], u32_at(data, pos + 4) as usize, u32_at(data, pos + 8));
        let form = u32_at(data, pos + 12);
        pos += HEADER_SIZE;
        if sig == b"GRUP" {
            continue;
        }
        let raw = &data[pos..pos + size];
        pos += size;
        match flags & crate::formats::esm::FLAG_COMPRESSED != 0 {
            true => crate::formats::esm::decompress(raw, &mut body).unwrap(),
            false => {
                body.clear();
                body.extend_from_slice(raw);
            }
        }
        found(sig, form, &mut body);
    }
}

/// Aucun FormID n'échappe au tableau : dans les DLC traduits, plus aucun nombre, à aucun décalage
/// d'aucun sous-record, ne désigne encore un record sous son ancien numéro.
#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn every_known_form_is_translated() {
    let order = installed(true);
    let files = order.open().unwrap();
    assert_eq!(files.len(), 10);
    // Par (record, sous-record, décalage) : combien désignent un record, combien n'en désignent aucun.
    let mut left: HashMap<(String, String, usize), (usize, usize)> = HashMap::new();
    let mut translated = 0usize;
    for (_, data) in &files[1..] {
        let mut own = std::collections::HashSet::new();
        scan(data, None, |_, id, _| {
            own.insert(id);
        });
        own.retain(|id| id >> 24 == 1);
        // Un rang qu'aucun octet du fichier ne porte par hasard au bon endroit.
        let source = Source { data, ranks: vec![Some(0), Some(0xEE)] };
        records(data, |sig, _, body| {
            // `NAVI` indexe les plans de marche : rien ne le lit.
            if matches!(sig, b"TES4" | b"NAVI") {
                return;
            }
            each_form(sig, body, |raw| translated += usize::from(raw[3] == 1));
            source.translate(sig, body);
            for (sub, field) in subrecords(body) {
                // Du bytecode, du relief et des empreintes de textures : des octets quelconques.
                if matches!(sub, b"SCDA" | b"VHGT" | b"VNML" | b"VCLR" | b"VTXT" | b"NVVX" | b"NVTR" | b"NVGD" | b"OFST")
                    || matches!(sub, b"MODT" | b"MO2T" | b"MO3T" | b"MO4T" | b"NIFT" | b"DMDT")
                {
                    continue;
                }
                for (offset, four) in field.windows(4).enumerate().filter(|(_, four)| four[3] == 1) {
                    let text = |sig: &[u8]| String::from_utf8_lossy(sig).into_owned();
                    let seen = left.entry((text(sig), text(sub), offset)).or_default();
                    match own.contains(&u32_at(four, 0)) {
                        true => seen.0 += 1,
                        false => seen.1 += 1,
                    }
                }
            }
        });
    }
    // Un FormID est aligné sur quatre octets, sauf dans les tables de `NVEX`, larges de dix. Ailleurs,
    // et là où des nombres ne désignent rien, c'est un hasard : des drapeaux (`PKW3`), des angles.
    let aligned = |sub: &str, offset: usize| match sub {
        "NVEX" => offset % 10 == 4,
        _ => offset % 4 == 0,
    };
    let mut missed: Vec<_> = left
        .into_iter()
        .filter(|((_, sub, offset), (known, unknown))| aligned(sub, *offset) && *known >= 3 && *known > 10 * unknown)
        .collect();
    missed.sort();
    println!("{translated} FormID traduits ; restes : {missed:?}");
    assert!(missed.is_empty());
    assert!(translated > 130_000);
}

/// Le jeu et ses neuf DLC, fondus en un seul contenu.
#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn the_game_and_all_its_dlc_load_together() {
    use std::collections::HashSet;

    let t = std::time::Instant::now();
    let base = installed(false).load(None).unwrap();
    let alone = t.elapsed();
    let t = std::time::Instant::now();
    let mut all = installed(true).load(None).unwrap();
    println!("jeu seul {alone:.2?}, avec les DLC {:.2?}", t.elapsed());
    assert_eq!(all.plugins.len(), 10);
    assert_eq!(all.stats.decompression_failures, base.stats.decompression_failures);

    // Rien ne se dédouble.
    fn once<T: std::hash::Hash + Eq>(what: &str, forms: impl Iterator<Item = T>) -> usize {
        let forms: Vec<T> = forms.collect();
        let count = forms.len();
        assert_eq!(forms.into_iter().collect::<HashSet<_>>().len(), count, "{what} en double");
        count
    }
    fn placed(esm: &EsmContents) -> impl Iterator<Item = &crate::formats::esm::Reference> {
        esm.references.iter().chain(esm.interiors.values().flat_map(|c| &c.references))
    }
    let references = once("références", placed(&all).map(|r| r.form_id));
    let actors = all.actor_refs.iter().chain(all.interiors.values().flat_map(|c| &c.actors));
    let actors = once("habitants", actors.map(|r| r.form_id));
    once("mondes", all.worldspaces.iter().map(|w| w.form_id));
    once("lieux", all.markers.iter().map(|m| m.form));
    once("relief", all.lands.iter().map(|l| (l.worldspace, l.grid)));
    once("eaux", all.waters.iter().map(|w| (w.worldspace, w.grid)));
    once("stations", all.stations.iter().map(|s| s.form));
    // Une réplique peut servir à plusieurs sujets, mais jamais deux fois au même.
    let lines = once("répliques", all.topics.iter().flat_map(|(&topic, t)| t.infos.iter().map(move |&line| (topic, line))));
    let borrowed = lines - all.topics.values().flat_map(|t| &t.infos).collect::<HashSet<_>>().len();
    println!("{borrowed} répliques empruntées");
    assert!(borrowed > 3000);
    assert_eq!(lines - borrowed, all.infos.len());
    println!(
        "{references} références, {actors} habitants, {} mondes, {} pièces, {lines} répliques, {} quêtes",
        all.worldspaces.len(), all.interiors.len(), all.quests.len()
    );

    // Le jeu de base garde tout ce que les DLC ne suppriment pas : 67 références.
    let kept: HashSet<u32> = placed(&all).map(|r| r.form_id).collect();
    let lost = placed(&base).filter(|r| !kept.contains(&r.form_id)).count();
    println!("{lost} références du jeu supprimées par les DLC");
    assert!(lost <= 67);
    for (cell, room) in &base.interiors {
        assert!(all.interiors[cell].references.len() + 60 >= room.references.len(), "{}", room.editor_id);
    }

    // Tout ce qui est posé trouve son objet. Sous 0x800, ce sont ceux de l'exécutable : les repères.
    let known: HashSet<u32> = {
        let mut known = HashSet::new();
        for (plugin, data) in installed(true).open().unwrap() {
            let source = Source::new(&data, plugin.rank, &installed(true).plugins);
            scan(&data, None, |_, id, _| known.extend(source.global(id)));
        }
        known
    };
    let orphans: HashSet<u32> = placed(&all)
        .filter(|r| r.form_id >> 24 != 0 && r.base_id >= 0x800 && !known.contains(&r.base_id))
        .map(|r| r.base_id)
        .collect();
    assert!(orphans.is_empty(), "objets de DLC introuvables : {orphans:X?}");
    let astray: Vec<u32> = all.object_scripts.values().filter(|s| !all.scripts.contains_key(s)).copied().collect();
    assert!(astray.iter().all(|s| s >> 24 == 0), "{astray:X?}");

    // Les cartes des DLC sont des lieux où aller.
    let main = all.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
    all.open_worlds(main);
    for (world, least) in [
        ("NVDLC01Villa", 4_000), ("NVDLC02ZionCanyon", 15_000), ("NVDLC03BigMT", 16_000), ("NVDLC03Higgs", 700),
        ("NVDLC04DivideWorld", 3_500), ("NVDLC04NukeLegion", 700), ("FreesideNorthWorld", 2_000),
    ] {
        let place = &all.interiors[&all.forms_by_name[&world.to_lowercase()]];
        assert!(place.open && place.references.len() >= least, "{world} : {}", place.references.len());
    }
}

/// Un script compilé désigne ce qu'il cite par FormID (`SCRO`), son texte par nom. Les deux doivent
/// mener au même record, y compris d'un plugin à l'autre.
#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn names_lead_where_compiled_scripts_do() {
    let order = installed(true);
    let esm = order.load(None).unwrap();
    let (mut names, mut cited) = (HashMap::new(), Vec::new());
    for (plugin, data) in order.open().unwrap() {
        let source = Source::new(&data, plugin.rank, &order.plugins);
        records(&data, |sig, id, body| {
            let Some(form) = source.global(id) else { return };
            source.translate(sig, body);
            for (sub, field) in subrecords(body) {
                match sub {
                    b"EDID" => {
                        names.insert(form, decode_string(field).to_lowercase());
                    }
                    b"SCRO" if field.len() == 4 => cited.push((form, u32_at(field, 0))),
                    _ => {}
                }
            }
        });
    }
    let mut wrong: HashMap<(&str, u32), usize> = HashMap::new();
    let mut good = 0;
    for (script, form) in &cited {
        let Some(name) = names.get(form) else { continue };
        match esm.named(name, *script) {
            Some(found) if found == *form => good += 1,
            _ => *wrong.entry((name, *form)).or_default() += 1,
        }
    }
    println!("{good} citations sur {} mènent au bon record ; les autres : {wrong:?}", cited.len());
    assert!(wrong.is_empty());
}
