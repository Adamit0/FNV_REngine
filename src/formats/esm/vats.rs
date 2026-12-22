//! Les parties du corps qu'on peut désigner dans le V.A.T.S. (BPTD).
//! Le nom de l'os du membre (BPNN) et celui qu'on doit viser (BPNT) diffèrent
//! parfois. Un bras, par exemple, se vise à l'avant-bras.

use super::{decode_string, subrecords};

/// DefaultBodyPartData, employé par les NPC_. Un CREA a sa propre référence PNAM.
pub const HUMANOID: u32 = 0x1d;

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub name: String,
    pub bone: String,
    /// Racine de la branche du squelette qui porte ce membre (BPNN).
    pub root: String,
    /// Type anatomique, 0 pour le tronc. L'ordre des membres varie d'un BPTD à l'autre.
    pub kind: u8,
    /// Valeur d'acteur de ce membre pour GetVATSValue (tête, tronc, bras…).
    pub value: u8,
    /// BPND + 6, réserve du membre en pourcentage des PV maximum de l'acteur.
    pub health: u8,
    pub chance: u8,
    /// Le bit 6 de BPND impose la chance du membre, indépendamment de l'arme.
    pub absolute: bool,
}

pub(super) fn read(body: &[u8]) -> Vec<Part> {
    let mut parts = Vec::new();
    let (mut name, mut bone, mut root) = (String::new(), String::new(), String::new());
    for (sig, data) in subrecords(body) {
        match sig {
            b"BPTN" => {
                name = decode_string(data).trim().to_owned();
                bone.clear();
                root.clear();
            }
            b"BPNN" => root = decode_string(data).trim().to_owned(),
            b"BPNT" => bone = decode_string(data).trim().to_owned(),
            b"BPND" => {
                let name = std::mem::take(&mut name);
                let bone = std::mem::take(&mut bone);
                let root = std::mem::take(&mut root);
                // Un nom absent ou un BPND tronqué ne doit rien léguer au membre suivant.
                if data.len() >= 9 && !name.is_empty() && !bone.is_empty() {
                    parts.push(Part { name, bone, root, kind: data[5], health: data[6], value: data[7], chance: data[8], absolute: data[4] & 64 != 0 });
                }
            }
            _ => {}
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{parse_actor, parse_weapon};

    fn field(body: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        body.extend(kind);
        body.extend((data.len() as u16).to_le_bytes());
        body.extend(data);
    }

    #[test]
    fn names_and_aim_bones_stay_with_their_own_part() {
        let mut b = Vec::new();
        field(&mut b, b"BPTN", b"Incomplet\0");
        field(&mut b, b"BPNT", b"Neck\0");
        field(&mut b, b"BPND", &[0; 8]);
        field(&mut b, b"BPNT", b"Arm\0");
        field(&mut b, b"BPND", &[0; 84]);
        field(&mut b, b"BPTN", b"T\xeate\t\0");
        field(&mut b, b"BPNN", b"Neck\0");
        field(&mut b, b"BPNT", b"Head\0");
        let mut data = [0; 84];
        data[4..9].copy_from_slice(&[0x49, 1, 20, 25, 30]);
        field(&mut b, b"BPND", &data);
        field(&mut b, b"BPTN", b"Sans os\0");
        field(&mut b, b"BPND", &data);
        assert_eq!(read(&b), [Part { name: "Tête".into(), bone: "Head".into(), root: "Neck".into(), kind: 1, value: 25, health: 20, chance: 30, absolute: true }]);
    }

    #[test]
    fn pnam_is_not_a_face_on_a_creature() {
        let mut b = Vec::new();
        field(&mut b, b"PNAM", &0x0300_4321u32.to_le_bytes());
        let creature = parse_actor(&b, true);
        assert_eq!(creature.body_data, 0x0300_4321);
        assert!(creature.head_parts.is_empty());
        let npc = parse_actor(&b, false);
        assert_eq!(npc.body_data, HUMANOID);
        assert_eq!(npc.head_parts, [0x0300_4321]);
    }

    #[test]
    fn a_creature_stops_at_the_template_that_supplies_its_traits() {
        use super::super::{Actor, EsmContents, TEMPLATE_TRAITS};
        let mut esm = EsmContents::default();
        for (id, data, parent, flags) in [(1, 10, 2, TEMPLATE_TRAITS), (2, 20, 3, 0), (3, 30, 0, 0)] {
            esm.actors.insert(id, Actor {
                creature: true, body_data: data, template: parent, template_flags: flags, ..Default::default()
            });
        }
        assert_eq!(esm.resolved_actor(1).unwrap().body_data, 20);
        assert_eq!(esm.resolved_actor(2).unwrap().body_data, 20);
    }

    #[test]
    fn only_an_explicit_valid_cost_overrides_the_attack_setting() {
        let parse = |data: &[u8]| {
            let mut b = Vec::new();
            field(&mut b, b"DNAM", data);
            parse_weapon(&b).vats_cost
        };
        let mut d = [0; 72];
        d[68..72].copy_from_slice(&17f32.to_le_bytes());
        assert_eq!(parse(&d), None);
        d[56] = 0x0a;
        assert_eq!(parse(&d[..71]), None);
        assert_eq!(parse(&d), Some(17.));
        for n in [0., -5., f32::NAN, f32::INFINITY] {
            d[68..72].copy_from_slice(&n.to_le_bytes());
            assert_eq!(parse(&d), None);
        }
    }

    #[test]
    fn the_weapons_base_chance_is_between_the_projectile_and_animation() {
        let mut b = Vec::new();
        field(&mut b, b"DNAM", &[0; 40]);
        assert_eq!(parse_weapon(&b).vats_chance, 0);
        let mut data = [0; 204];
        data[40..43].copy_from_slice(&[18, 68, 1]);
        b.clear();
        field(&mut b, b"DNAM", &data);
        let w = parse_weapon(&b);
        assert_eq!((w.vats_chance, w.attack_anim, w.projectiles), (18, 68, 1));
    }
}
