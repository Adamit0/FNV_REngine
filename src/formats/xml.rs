//! Lecteur XML des écrans du jeu (`menus\*.xml`).
//!
//! Ces fichiers ne sont pas du XML au sens strict, et un lecteur conforme les refuserait presque
//! tous :
//!
//! - ce sont des **fragments** : `hudtemplates.xml` aligne une quarantaine de `<template>` sans
//!   racine commune, `list_box.xml` commence directement par des traits ;
//! - leurs entités (`&true;`, `&hudmain;`, `&-sStatsXP;`) ne sont déclarées nulle part : c'est le
//!   moteur qui les connaît. Elles sont donc laissées telles quelles dans le texte, et c'est
//!   l'interpréteur des tuiles qui les résout ;
//! - quelques balises sont **cassées** : `hud_main_menu.xml` contient `<systemcolor</systemcolor>`,
//!   et plusieurs commentaires s'ouvrent par `<!---` ou se ferment par `--->` ;
//! - quelques fichiers commencent par une marque d'ordre d'octets UTF-8.
//!
//! Le lecteur accepte donc tout ce qu'il peut, et ne renonce jamais : une balise fermante sans
//! ouvrante est ignorée, une ouvrante sans fermante se termine avec son parent, un `<` au milieu
//! d'une balise la termine. Sur les 120 fichiers XML du jeu, aucun ne produit d'arbre absurde.
//!
//! Les noms de balises et d'attributs sont rendus en minuscules : le moteur d'origine les compare
//! sans tenir compte de la casse (`<menu name="StatsMenu">` est désigné par `src="StatsMenu"`, et
//! `<_PCButton_A>` est relu par `trait="_pcbutton_a"` ailleurs).

/// Un nœud de l'arbre : une balise, ou le texte entre deux balises.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Element(Element),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    /// Nom de la balise, en minuscules.
    pub name: String,
    /// Attributs dans l'ordre du fichier, noms en minuscules, valeurs telles qu'écrites.
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    /// Valeur d'un attribut, sans tenir compte de la casse du nom.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Les balises filles, sans le texte.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    /// Le texte direct de la balise, sans celui de ses filles, débarrassé des blancs autour.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for node in &self.children {
            if let Node::Text(t) = node {
                out.push_str(t);
            }
        }
        out.trim().to_string()
    }
}

/// Accepte aussi les accents des menus enregistrés sous Windows.
pub fn parse_bytes(bytes: &[u8]) -> Vec<Node> {
    parse(&super::decode_text(bytes))
}

/// Analyse un fragment et rend ses nœuds de premier niveau.
pub fn parse(source: &str) -> Vec<Node> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let bytes = source.as_bytes();

    // La pile des balises ouvertes. Le fond est une racine fictive qui recueille le fragment.
    let mut stack: Vec<Element> = vec![Element::default()];
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            let end = find_byte(bytes, i, b'<').unwrap_or(bytes.len());
            push_text(&mut stack, &source[i..end]);
            i = end;
            continue;
        }

        let rest = &source[i..];
        if rest.starts_with("<!--") {
            // Un commentaire va jusqu'au premier `-->`, ce qui couvre aussi `--->`. Non fermé, il
            // emporte la fin du fichier : c'est ce que ferait le moteur.
            i = rest[4..].find("-->").map_or(bytes.len(), |end| i + 4 + end + 3);
            continue;
        }
        if rest.starts_with("<?") || rest.starts_with("<!") {
            i = find_byte(bytes, i, b'>').map_or(bytes.len(), |end| end + 1);
            continue;
        }

        if rest.starts_with("</") {
            let (name, after) = read_name(bytes, i + 2);
            // Jusqu'au `>` s'il vient avant tout autre `<`.
            i = match (find_byte(bytes, after, b'>'), find_byte(bytes, after, b'<')) {
                (Some(close), Some(open)) if open < close => open,
                (Some(close), _) => close + 1,
                (None, _) => bytes.len(),
            };
            close_element(&mut stack, &name);
            continue;
        }

        // Balise ouvrante.
        let (name, mut j) = read_name(bytes, i + 1);
        if name.is_empty() {
            // Un `<` isolé : c'est du texte.
            push_text(&mut stack, "<");
            i += 1;
            continue;
        }
        let mut element = Element { name, ..Element::default() };
        let mut self_closing = false;
        loop {
            j = skip_spaces(bytes, j);
            match bytes.get(j) {
                None => break,
                Some(b'>') => {
                    j += 1;
                    break;
                }
                Some(b'/') => {
                    self_closing = true;
                    j += 1;
                }
                // `<systemcolor</systemcolor>` : la balise s'arrête au `<` suivant.
                Some(b'<') => break,
                Some(_) => {
                    let (attribute, after) = read_name(bytes, j);
                    if attribute.is_empty() {
                        j += 1;
                        continue;
                    }
                    j = skip_spaces(bytes, after);
                    let mut value = String::new();
                    if bytes.get(j) == Some(&b'=') {
                        j = skip_spaces(bytes, j + 1);
                        match bytes.get(j) {
                            Some(&quote @ (b'"' | b'\'')) => {
                                let end = find_byte(bytes, j + 1, quote).unwrap_or(bytes.len());
                                value = source[j + 1..end].to_string();
                                j = (end + 1).min(bytes.len());
                            }
                            _ => {
                                let start = j;
                                while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                                    j += 1;
                                }
                                value = source[start..j].to_string();
                            }
                        }
                    }
                    element.attributes.push((attribute, value));
                }
            }
        }
        i = j;

        if self_closing {
            stack.last_mut().expect("racine").children.push(Node::Element(element));
        } else {
            stack.push(element);
        }
    }

    // Les balises restées ouvertes se ferment avec le fichier.
    while stack.len() > 1 {
        let element = stack.pop().expect("au moins deux");
        stack.last_mut().expect("racine").children.push(Node::Element(element));
    }
    stack.pop().map(|root| root.children).unwrap_or_default()
}

fn find_byte(bytes: &[u8], from: usize, byte: u8) -> Option<usize> {
    bytes.get(from..)?.iter().position(|&b| b == byte).map(|p| from + p)
}

fn skip_spaces(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Lit un nom de balise ou d'attribut, rendu en minuscules.
fn read_name(bytes: &[u8], from: usize) -> (String, usize) {
    let mut end = from;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.') || b >= 0x80 {
            end += 1;
        } else {
            break;
        }
    }
    (String::from_utf8_lossy(&bytes[from..end]).to_lowercase(), end)
}

fn push_text(stack: &mut [Element], text: &str) {
    if text.is_empty() {
        return;
    }
    let children = &mut stack.last_mut().expect("racine").children;
    match children.last_mut() {
        Some(Node::Text(previous)) => previous.push_str(text),
        _ => children.push(Node::Text(text.to_string())),
    }
}

/// Ferme la balise `name`, et avec elle toutes celles qu'on avait oublié de fermer dedans. Une
/// fermante qui ne correspond à rien d'ouvert est ignorée.
fn close_element(stack: &mut Vec<Element>, name: &str) {
    let Some(depth) = stack.iter().rposition(|e| e.name == name) else { return };
    if depth == 0 {
        return;
    }
    while stack.len() > depth {
        let element = stack.pop().expect("profondeur vérifiée");
        stack.last_mut().expect("racine").children.push(Node::Element(element));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_element(nodes: &[Node]) -> &Element {
        let elements: Vec<&Element> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) => Some(e),
                Node::Text(_) => None,
            })
            .collect();
        assert_eq!(elements.len(), 1, "un seul élément attendu");
        elements[0]
    }

    #[test]
    fn a_fragment_keeps_its_siblings_and_entities() {
        let nodes = parse("<x> 5 </x>\n<visible>&true;</visible>");
        let names: Vec<&str> = nodes
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) => Some(e.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["x", "visible"]);
        let Node::Element(visible) = &nodes[2] else { panic!() };
        assert_eq!(visible.text(), "&true;", "les entités sont laissées à l'interpréteur");
    }

    #[test]
    fn attributes_and_self_closing_tags() {
        let nodes = parse(r#"<Width><copy src="parent()" trait="Width"/><SUB> 5 </sub></width>"#);
        let width = only_element(&nodes);
        assert_eq!(width.name, "width");
        let ops: Vec<&Element> = width.elements().collect();
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0].attribute("SRC"), Some("parent()"));
        assert_eq!(ops[0].attribute("trait"), Some("Width"), "les valeurs gardent leur casse");
        assert_eq!(ops[1].name, "sub");
        assert_eq!(ops[1].text(), "5");
    }

    #[test]
    fn windows_punctuation_and_utf8_can_share_a_fragment() {
        let nodes = parse_bytes(b"<text name=\"\x8cuvre\">Entr\xe9e \x96 d\xc3\xa9j\xc3\xa0 5 \x80</text>");
        let node = only_element(&nodes);
        assert_eq!(node.attribute("NAME"), Some("Œuvre"));
        assert_eq!(node.text(), "Entrée – déjà 5 €");
    }

    #[test]
    fn unicode_files_with_an_explicit_bom() {
        let text = "<text>Déjà là</text>";
        for le in [true, false] {
            let bytes: Vec<u8> = format!("\u{feff}{text}")
                .encode_utf16()
                .flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() })
                .collect();
            assert_eq!(parse_bytes(&bytes), parse(text));
        }
        assert_eq!(parse_bytes(format!("\u{feff}{text}").as_bytes()), parse(text));
    }

    /// Les défauts réels des fichiers du jeu, relevés dans `hud_main_menu.xml` et ailleurs.
    #[test]
    fn the_broken_markup_of_the_game_files_is_tolerated() {
        let nodes = parse(
            "\u{feff}<image name=\"a\"><systemcolor</systemcolor><!--- note ---><x>3</x></image>",
        );
        let image = only_element(&nodes);
        let names: Vec<&str> = image.elements().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["systemcolor", "x"]);
        assert_eq!(image.elements().nth(1).unwrap().text(), "3");
    }

    #[test]
    fn unclosed_and_stray_tags_do_not_lose_content() {
        // `<b>` n'est jamais fermée, `</c>` ne ferme rien.
        let nodes = parse("<a><b>1</c><d>2</d></a><e/>");
        let Node::Element(a) = &nodes[0] else { panic!() };
        assert_eq!(a.name, "a");
        let b = a.elements().next().unwrap();
        assert_eq!(b.name, "b");
        assert_eq!(b.text(), "1");
        assert_eq!(b.elements().next().unwrap().name, "d", "<d> reste dans <b>, jamais fermée");
        let Node::Element(e) = &nodes[1] else { panic!() };
        assert_eq!(e.name, "e");
    }

    #[test]
    fn an_unterminated_comment_swallows_the_rest() {
        let nodes = parse("<a>1</a><!-- jamais fermé <b>2</b>");
        assert_eq!(nodes.len(), 1);
    }
}
