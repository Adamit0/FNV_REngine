//! L'évaluation des traits.
//!
//! Chaque trait est calculé à la demande, en suivant ses références de tuile en tuile, puis gardé
//! jusqu'à la prochaine modification de l'arbre. Le moteur d'origine fait l'inverse — il propage
//! chaque changement vers les traits qui en dépendent — mais le résultat est le même, et un écran
//! complet (le Pip-Boy et ses quelques milliers de traits) se recalcule en bien moins d'une
//! milliseconde.

use super::*;

impl Tiles {
    /// La valeur d'un trait.
    pub(crate) fn value(&self, tile: TileId, id: TraitId) -> Value {
        if let Some(value) = self.cache.borrow().get(&(tile, id)) {
            return value.clone();
        }
        // Un trait qui dépend de lui-même vaut zéro le temps du calcul, plutôt que de boucler. Les
        // fichiers du jeu n'en contiennent pas, mais un trait posé par le code peut en créer.
        if !self.busy.borrow_mut().insert((tile, id)) {
            return Value::Num(0.0);
        }
        let value = self.compute(tile, id);
        self.busy.borrow_mut().remove(&(tile, id));
        self.cache.borrow_mut().insert((tile, id), value.clone());
        value
    }

    fn compute(&self, tile: TileId, id: TraitId) -> Value {
        let k = self.known;
        let t = &self.tiles[tile];

        // La taille d'un texte est celle de son dessin : le XML la lit, ne l'écrit pas.
        if t.kind == Kind::Text && (id == k.width || id == k.height) {
            let size = self.text_size(tile);
            return Value::Num(if id == k.width { size[0] } else { size[1] });
        }
        if id == k.filewidth || id == k.fileheight {
            let file = self.value(tile, k.filename).text();
            let size = self.library.image_size(&file).unwrap_or([0.0, 0.0]);
            return Value::Num(if id == k.filewidth { size[0] } else { size[1] });
        }
        if id == k.childcount {
            return Value::Num(t.children.len() as f32);
        }

        let value = match t.traits.iter().find(|(trait_id, _)| *trait_id == id) {
            Some((_, Expr::Const(value))) => value.clone(),
            Some((_, Expr::Ops(ops))) => self.run(tile, ops),
            None => self.default_value(tile, id),
        };
        // Laisser vivre l'expression du menu, y compris si un mod change le libellé.
        if id == k.pc_button && let Some(key) = t.button {
            self.buttons.hint(key, value)
        } else {
            value
        }
    }

    /// La valeur d'un trait que la tuile ne déclare pas.
    fn default_value(&self, tile: TileId, id: TraitId) -> Value {
        let k = self.known;
        let kind = self.tiles[tile].kind;
        // Un texte sans `<string>` n'écrit rien. Le zéro des autres traits s'écrirait « 0 » :
        // c'est ce que montraient les sept lignes de statistiques vides de l'écran de
        // chargement, que le code du jeu ne remplit qu'à l'occasion.
        if id == k.string {
            return Value::Str(String::new());
        }
        let n = if id == k.visible {
            TRUE
        } else if id == k.alpha || id == k.brightness {
            255.0
        } else if id == k.zoom {
            100.0
        } else if kind == Kind::Image && id == k.width {
            return self.value(tile, k.filewidth);
        } else if kind == Kind::Image && id == k.height {
            return self.value(tile, k.fileheight);
        } else if kind == Kind::Menu && id == k.width {
            self.screen.width
        } else if kind == Kind::Menu && id == k.height {
            self.screen.height
        } else {
            0.0
        };
        Value::Num(n)
    }

    fn run(&self, tile: TileId, ops: &[Op]) -> Value {
        let mut acc = Value::Num(0.0);
        for op in ops {
            let operand = match &op.operand {
                Operand::Absent => None,
                Operand::Const(value) => Some(value.clone()),
                Operand::Ref { src, name } => Some(self.reference(tile, src, name, &acc)),
                Operand::Nested(inner) => Some(self.run(tile, inner)),
            };
            acc = apply(op.kind, acc, operand);
        }
        acc
    }

    fn reference(&self, tile: TileId, src: &Src, name: &TraitName, acc: &Value) -> Value {
        let (text, id) = if name.dynamic {
            let full = format!("{}{}", name.text, acc.text().trim());
            match self.lookup(&full) {
                Some(id) => (full, id),
                None => return Value::Num(0.0),
            }
        } else {
            (name.text.clone(), name.id)
        };

        if *src == Src::Screen {
            let screen = self.screen;
            return Value::Num(match text.as_str() {
                "width" => screen.width,
                "height" => screen.height,
                "cropx" | "safezonex" => screen.crop[0],
                "cropy" | "safezoney" => screen.crop[1],
                // Rapport entre l'espace des menus et les pixels de l'écran. Les traits fins
                // (`_line_thickness`) le multiplient : à 1, ils font une unité d'interface.
                "resolutionconverter" => 1.0,
                _ => 0.0,
            });
        }

        match self.resolve(tile, src) {
            Some(target) => self.value(target, id),
            None => Value::Num(0.0),
        }
    }

    /// La tuile que désigne un `src`.
    fn resolve(&self, tile: TileId, src: &Src) -> Option<TileId> {
        let t = &self.tiles[tile];
        let named_child = |parent: TileId, name: &str| {
            self.tiles[parent].children.iter().copied().find(|&c| self.tiles[c].name == name)
        };
        match src {
            Src::Me => Some(tile),
            Src::Parent => t.parent,
            Src::Grandparent => t.parent.and_then(|p| self.tiles[p].parent),
            Src::Sibling(name) => named_child(t.parent?, name),
            Src::Child(name) => named_child(tile, name),
            Src::Io => Some(t.menu),
            Src::Globals => self.globals,
            Src::Screen => None,
            Src::Named(name) => {
                if self.tiles[t.menu].name == *name {
                    return Some(t.menu);
                }
                if let Some(&menu) = self.menus.get(name) {
                    return Some(menu);
                }
                let key = (t.menu, name.clone());
                if let Some(found) = self.named.borrow().get(&key) {
                    return *found;
                }
                let found = self.find(t.menu, name);
                self.named.borrow_mut().insert(key, found);
                found
            }
        }
    }

    /// Les lignes d'un texte telles qu'il sera dessiné : coupé à `wrapwidth` s'il en a une, et
    /// limité à `wraplines` lignes.
    pub(crate) fn text_lines(&self, tile: TileId, font: &BitmapFont) -> Vec<String> {
        let k = self.known;
        let text = self.value(tile, k.string).text();
        if text.is_empty() {
            return Vec::new();
        }
        let wrap = self.value(tile, k.wrapwidth).num();
        let mut lines: Vec<String> =
            if wrap > 0.0 { font.wrap(&text, wrap) } else { text.split('\n').map(str::to_string).collect() };
        let limit = self.value(tile, k.wraplines).num();
        if limit >= 1.0 {
            lines.truncate(limit as usize);
        }
        lines
    }

    /// Le numéro de police d'un texte, 1 s'il n'en déclare pas.
    pub(crate) fn font_index(&self, tile: TileId) -> usize {
        let font = self.value(tile, self.known.font).num();
        if font >= 1.0 { font as usize } else { 1 }
    }

    fn text_size(&self, tile: TileId) -> [f32; 2] {
        let Some(font) = self.library.font(self.font_index(tile)) else { return [0.0, 0.0] };
        let lines = self.text_lines(tile, font);
        let width = lines.iter().map(|line| font.measure(line)).fold(0.0, f32::max);
        [width, lines.len() as f32 * font.line_height]
    }
}

fn boolean(b: bool) -> Value {
    Value::Num(if b { TRUE } else { FALSE })
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Str(a), Value::Str(b)) => a.trim().eq_ignore_ascii_case(b.trim()),
        _ => (a.num() - b.num()).abs() < 1e-4,
    }
}

fn apply(kind: OpKind, acc: Value, operand: Option<Value>) -> Value {
    use OpKind::*;

    // Les opérateurs sans opérande laissent l'accumulateur tel quel, sauf ceux qui n'en ont
    // jamais besoin.
    let Some(b) = operand else {
        return match kind {
            Floor => Value::Num(acc.num().floor()),
            Ceil => Value::Num(acc.num().ceil()),
            Round => Value::Num(acc.num().round()),
            Abs => Value::Num(acc.num().abs()),
            Not => boolean(!acc.truthy()),
            _ => acc,
        };
    };
    let (x, y) = (acc.num(), b.num());

    match kind {
        Copy => b,
        Add => match (acc, b) {
            (Value::Num(a), Value::Num(b)) => Value::Num(a + b),
            // Un texte s'ajoute à un accumulateur vide sans hériter de son zéro.
            (Value::Num(a), Value::Str(b)) if a == 0.0 => Value::Str(b),
            (a, b) => Value::Str(a.text() + &b.text()),
        },
        Sub => Value::Num(x - y),
        Mul => Value::Num(x * y),
        Div => Value::Num(if y == 0.0 { x } else { x / y }),
        Mod => Value::Num(if y == 0.0 { x } else { x % y }),
        Min => Value::Num(x.min(y)),
        Max => Value::Num(x.max(y)),
        Floor => Value::Num(x.floor()),
        Ceil => Value::Num(x.ceil()),
        Round => Value::Num(x.round()),
        Abs => Value::Num(x.abs()),
        // Le hasard ne sert qu'à faire scintiller quelques écrans : sans lui ils restent fixes.
        Rand => acc,
        Eq => boolean(equal(&acc, &b)),
        Neq => boolean(!equal(&acc, &b)),
        Lt => boolean(x < y),
        Lte => boolean(x <= y),
        Gt => boolean(x > y),
        Gte => boolean(x >= y),
        And => boolean(acc.truthy() && b.truthy()),
        Or => boolean(acc.truthy() || b.truthy()),
        Not => boolean(!b.truthy()),
        OnlyIf => {
            if b.truthy() {
                acc
            } else {
                Value::Num(0.0)
            }
        }
        OnlyIfNot => {
            if b.truthy() {
                Value::Num(0.0)
            } else {
                acc
            }
        }
    }
}
