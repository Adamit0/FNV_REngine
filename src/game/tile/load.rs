//! Construction de l'arbre de tuiles à partir du XML.
//!
//! Un élément est l'une de ces quatre choses :
//!
//! - une **tuile** (`<rect>`, `<image>`, `<text>`...), qui devient un nœud de l'arbre ;
//! - un **modèle** (`<template>`), rangé de côté : c'est le code qui l'instanciera, une fois
//!   par ligne de liste ou par icône de boussole ;
//! - une **inclusion** (`<include src="list_box.xml"/>`), dont le contenu est versé dans la tuile
//!   courante comme s'il y avait été écrit. Les traits écrits *après* l'inclusion l'emportent, ce
//!   qui fait des fichiers de `prefabs\` des gabarits qu'on surcharge ;
//! - un **trait**, tout le reste.

use super::*;

/// Garde-fou contre une inclusion qui s'inclurait elle-même.
const MAX_INCLUDE_DEPTH: usize = 16;

impl Tiles {
    /// Les constantes partagées de `globals.xml` (`_line_thickness`, `_gap_size`...), que les
    /// écrans lisent par `src="globals()"`.
    pub(super) fn load_globals(&mut self) {
        let Some(nodes) = self.library.file("globals.xml") else { return };
        let root = nodes.iter().find_map(|n| match n {
            Node::Element(e) if Kind::from_tag(&e.name).is_some() => Some(e),
            _ => None,
        });
        if let Some(root) = root {
            self.globals = Some(self.build(root, None, None, 0));
        }
    }

    /// Charge un écran depuis son fichier (`hud_main_menu.xml`, ou un chemin complet), et le
    /// range sous le nom que lui donne son attribut `name`.
    pub fn load_menu(&mut self, file: &str) -> Option<TileId> {
        let Some(nodes) = self.library.file(file) else {
            eprintln!("[Interface] Écran introuvable : {file}");
            return None;
        };
        let element = nodes.iter().find_map(|n| match n {
            Node::Element(e) if e.name == "menu" => Some(e),
            _ => None,
        })?;
        let id = self.build(element, None, None, 0);
        let name = self.tiles[id].name.clone();
        self.menus.insert(name, id);
        Some(id)
    }

    /// Crée la tuile décrite par `element` et toute sa descendance.
    pub(super) fn build(
        &mut self,
        element: &Element,
        parent: Option<TileId>,
        menu: Option<TileId>,
        depth: usize,
    ) -> TileId {
        let kind = Kind::from_tag(&element.name).unwrap_or(Kind::Rect);
        let id = self.alloc(kind, element.attribute("name").unwrap_or(""), parent, menu);
        let menu = self.tiles[id].menu;
        self.fill(id, menu, &element.children, depth);
        id
    }

    fn fill(&mut self, tile: TileId, menu: TileId, nodes: &[Node], depth: usize) {
        for node in nodes {
            let Node::Element(e) = node else { continue };
            if Kind::from_tag(&e.name).is_some() {
                self.build(e, Some(tile), Some(menu), depth);
            } else if e.name == "template" {
                if let Some(name) = e.attribute("name") {
                    self.templates.insert((menu, name.trim().to_lowercase()), Arc::new(e.clone()));
                }
            } else if e.name == "include" {
                let Some(src) = e.attribute("src") else { continue };
                if depth >= MAX_INCLUDE_DEPTH {
                    self.warn(&format!("inclusion trop profonde : {src}"));
                    continue;
                }
                match self.library.file(src) {
                    Some(included) => self.fill(tile, menu, &included, depth + 1),
                    None => self.warn(&format!("fichier inclus introuvable : {src}")),
                }
            } else {
                // `<width></width>` : « posé par le code ». Rien à déclarer, et surtout pas un
                // texte vide qui écraserait la valeur d'un gabarit inclus plus haut.
                if e.elements().next().is_none() && e.text().is_empty() {
                    continue;
                }
                let id = self.intern(&e.name);
                let expr = self.parse_expr(e);
                self.define(tile, id, expr);
            }
        }
    }

    fn parse_expr(&mut self, element: &Element) -> Expr {
        match self.parse_ops(element) {
            Some(ops) => Expr::Ops(ops.into()),
            None => Expr::Const(self.resolve_text(&element.text())),
        }
    }

    /// Les opérateurs d'un élément. Un texte placé avant eux vaut un `<copy>` initial.
    /// `None` si l'élément n'en contient aucun : c'est alors une constante.
    fn parse_ops(&mut self, element: &Element) -> Option<Vec<Op>> {
        if element.elements().next().is_none() {
            return None;
        }
        let mut ops = Vec::new();
        let text = element.text();
        if !text.is_empty() {
            ops.push(Op { kind: OpKind::Copy, operand: Operand::Const(self.resolve_text(&text)) });
        }
        for child in element.elements() {
            match op_kind(&child.name) {
                Some(kind) => {
                    let operand = self.parse_operand(child);
                    ops.push(Op { kind, operand });
                }
                None => self.warn(&format!("opérateur inconnu <{}>", child.name)),
            }
        }
        Some(ops)
    }

    fn parse_operand(&mut self, element: &Element) -> Operand {
        if let Some(src) = element.attribute("src") {
            let text = element.attribute("trait").unwrap_or("").trim().to_lowercase();
            let dynamic = text.ends_with('_');
            let id = self.intern(&text);
            return Operand::Ref { src: parse_src(src), name: TraitName { text, id, dynamic } };
        }
        if let Some(ops) = self.parse_ops(element) {
            return Operand::Nested(ops.into());
        }
        let text = element.text();
        if text.is_empty() { Operand::Absent } else { Operand::Const(self.resolve_text(&text)) }
    }

    /// La valeur d'un texte du XML : une entité, un libellé du plugin, un nombre ou un texte.
    pub(super) fn resolve_text(&self, text: &str) -> Value {
        let text = text.trim();

        if let Some(name) = text.strip_prefix('&').and_then(|t| t.strip_suffix(';'))
            && !name.contains(['&', ';'])
        {
            if let Some(setting) = name.strip_prefix('-') {
                return Value::Str(self.gmst(setting));
            }
            return Value::Num(self.entity(name));
        }

        // Un texte où des libellés sont insérés : `&-sStatsXP; :`.
        let mut expanded = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("&-") {
            let Some(end) = rest[start..].find(';') else { break };
            expanded.push_str(&rest[..start]);
            expanded.push_str(&self.gmst(&rest[start + 2..start + end]));
            rest = &rest[start + end + 1..];
        }
        expanded.push_str(rest);

        let numeric = expanded.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'));
        match expanded.parse::<f32>() {
            Ok(n) if numeric && n.is_finite() => Value::Num(n),
            _ => Value::Str(expanded),
        }
    }

    /// Un libellé `GMST`. Absent, il s'affiche sous son nom : un écran où manque un texte doit le
    /// montrer, pas le taire.
    fn gmst(&self, name: &str) -> String {
        if let Some(text) = self.library.string(name) {
            return text.to_string();
        }
        if let Some(&(_, text)) = BUILT_IN.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            return text.to_string();
        }
        self.warn(&format!("libellé absent du plugin : {name}"));
        name.to_string()
    }

    /// La valeur d'une entité. Le moteur les connaît sans les déclarer : celles-ci sont toutes
    /// celles que les fichiers du jeu emploient.
    fn entity(&self, name: &str) -> f32 {
        let lower = name.to_lowercase();
        let value = match lower.as_str() {
            "true" => TRUE,
            "false" => FALSE,
            "left" => LEFT,
            "center" => CENTER,
            "right" => RIGHT,
            // Pour `<zoom>` : étirer l'image aux dimensions de la tuile.
            "scale" => -1.0,
            // La version PC : ni Xbox, ni console, et toujours en haute définition.
            "xbox" | "xenon" | "console" => FALSE,
            "highdef" => TRUE,
            "nosystemcolor" => draw::NO_COLOR,
            "hudmain" => draw::HUD_MAIN,
            "hudalt" => draw::HUD_ALT,
            "terminal" => draw::TERMINAL,
            "pipboy" => draw::PIPBOY,
            "mainmenu" => draw::MAIN_MENU,
            "system" => draw::SYSTEM,
            "uselocalcolor" => draw::LOCAL_COLOR,
            // Boutons de manette, dans l'ordre des `_filename_N` de `text_box.xml`.
            "xbuttona" | "default_accept" => 1.0,
            "xbuttonb" => 2.0,
            "xbuttonx" => 3.0,
            "xbuttony" => 4.0,
            "xbuttonlt" => 5.0,
            "xbuttonrt" => 6.0,
            "xbuttonlb" => 7.0,
            "xbuttonrb" => 8.0,
            "xbuttonls" | "xbuttonl" => 9.0,
            "xbuttonrs" | "xbuttonr" => 10.0,
            // Identifiants que seul le code consulte : il suffit qu'ils diffèrent.
            "glow_branch" => 1001.0,
            "noglow_branch" => 1002.0,
            "generic" => 1003.0,
            "pipboymenu" => 1004.0,
            "xitem" => 1005.0,
            "xlist" => 1006.0,
            "xboxhint" => 1007.0,
            "no_click_past" => 1.0,
            "does_not_stack" => 2.0,
            "nosound" => 0.0,
            "up" => 1.0,
            "down" => 2.0,
            "prev" => 3.0,
            "next" => 4.0,
            "first" => 5.0,
            "last" => 6.0,
            // Les classes de menus (`&StartMenu;`) et les noms réservés (`&_ListItem;`).
            _ if lower.ends_with("menu") || lower.starts_with('_') || lower == "main" || lower == "hudmain" => 0.0,
            _ => {
                self.warn(&format!("entité inconnue &{name};"));
                0.0
            }
        };
        value
    }

    /// Signale une anomalie une seule fois : les écrans se reconstruisent souvent.
    pub(super) fn warn(&self, message: &str) {
        if self.warned.borrow_mut().insert(message.to_string()) {
            eprintln!("[Interface] {message}");
        }
    }
}

fn op_kind(tag: &str) -> Option<OpKind> {
    Some(match tag {
        "copy" | "ref" => OpKind::Copy,
        "add" => OpKind::Add,
        "sub" => OpKind::Sub,
        "mul" | "mult" => OpKind::Mul,
        "div" => OpKind::Div,
        "mod" => OpKind::Mod,
        "min" => OpKind::Min,
        "max" => OpKind::Max,
        "floor" | "trunc" => OpKind::Floor,
        "ceil" => OpKind::Ceil,
        "round" => OpKind::Round,
        "abs" => OpKind::Abs,
        "rand" => OpKind::Rand,
        "eq" => OpKind::Eq,
        "neq" => OpKind::Neq,
        "lt" => OpKind::Lt,
        "lte" => OpKind::Lte,
        "gt" => OpKind::Gt,
        "gte" => OpKind::Gte,
        "and" => OpKind::And,
        "or" => OpKind::Or,
        "not" => OpKind::Not,
        "onlyif" => OpKind::OnlyIf,
        "onlyifnot" | "onlynotif" => OpKind::OnlyIfNot,
        _ => return None,
    })
}

fn parse_src(src: &str) -> Src {
    let lower = src.trim().to_lowercase();
    let (head, argument) = match lower.find('(') {
        Some(open) => (
            lower[..open].trim(),
            lower[open + 1..].trim_end().trim_end_matches(')').trim().to_string(),
        ),
        None => (lower.as_str(), String::new()),
    };
    match head {
        "me" => Src::Me,
        "parent" => Src::Parent,
        "grandparent" => Src::Grandparent,
        "sibling" => Src::Sibling(argument),
        "child" => Src::Child(argument),
        "screen" => Src::Screen,
        "io" => Src::Io,
        "globals" | "strings" => Src::Globals,
        _ => Src::Named(lower.clone()),
    }
}

/// Les libellés que les écrans emploient mais que le plugin ne contient pas.
///
/// Un `GMST` n'est écrit dans `FalloutNV.esm` que si sa valeur diffère de celle que
/// l'exécutable porte en dur : ces onze-là n'y sont pas, ni en français ni en anglais. Leurs
/// valeurs sont celles que le jeu affiche à leur place.
const BUILT_IN: [(&str, &str); 11] = [
    ("sStatsRADAbbrev", "RAD"),
    ("sStatsEFFAbbrev", "EFF"),
    ("sStatsSpecial", "S.P.E.C.I.A.L."),
    ("sPCMenuHintS", "S)"),
    ("sPCMenuHintX", "X)"),
    ("sPCMenuHintE", "E)"),
    ("sPCMenuHintF", "F)"),
    ("sPCMenuHintR", "R)"),
    ("sInventoryMod", "Modifier"),
    ("sModffects", "Modifications"),
    // Le repère de la barre d'expérience du HUD : un simple trait.
    ("sXPProgressMarker", "|"),
];
