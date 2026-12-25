//! Du texte source à un arbre.
//!
//! Le langage est à lignes : une instruction se termine au retour à la ligne, jamais avant. C'est
//! ce qui permet d'avaler les arguments d'un appel sans savoir combien il en prend.

use std::fmt;

/// Une erreur d'analyse, située.
///
/// Le moteur ne s'arrête pas dessus : un script illisible est écarté et signalé, les autres
/// tournent. Mais elle doit être visible, sinon on croit exécuter un jeu qu'on n'exécute pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// Numéro de ligne dans le source, à partir de 1.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ligne {} : {}", self.line, self.message)
    }
}

/// Le type déclaré d'une variable locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarKind {
    /// `short`, `int`, `long` : le jeu tronque à l'affectation.
    Integer,
    /// `float`.
    Float,
    /// `ref` : contient un objet du monde, pas un nombre.
    Reference,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    pub name: String,
    pub kind: VarKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
}

/// Une expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f32),
    Text(String),
    /// Un nom, éventuellement précédé d'une cible et suivi d'arguments.
    ///
    /// L'analyse ne peut pas trancher entre les trois choses qu'un nom peut désigner — une
    /// variable locale, une fonction du moteur, un objet du plugin — parce que rien dans la
    /// syntaxe ne les distingue : `iCount`, `GetSelf` et `Caps001` s'écrivent pareil. C'est
    /// l'exécution qui tranchera, en cherchant d'abord dans les variables, puis dans les
    /// fonctions, puis dans le plugin.
    Name {
        /// La référence sur laquelle porte l'appel : le `rSelf` de `rSelf.GetLinkedRef`.
        target: Option<String>,
        name: String,
        args: Vec<Expr>,
    },
    Unary {
        op: UnaryOp,
        value: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
}

/// Une instruction.
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// `set <cible>.<nom> to <valeur>`
    Set {
        target: Option<String>,
        name: String,
        value: Expr,
    },
    /// Un appel dont on jette le résultat, seul sur sa ligne.
    Call(Expr),
    /// `if` / `elseif` / `else` / `endif`, aplati en une liste de branches gardées et un sinon.
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        otherwise: Vec<Stmt>,
    },
    Return,
}

/// Ce qui déclenche un bloc.
///
/// Les effectifs cités sont ceux du fichier du jeu : ils disent quels événements valent d'être
/// traités en premier, et lesquels attendront.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// À chaque image, tant que l'objet est chargé. 663 blocs.
    GameMode,
    /// À chaque image, mais pendant qu'un menu est ouvert. 46 blocs.
    MenuMode,
    /// Le joueur active l'objet. 526 blocs.
    OnActivate,
    /// La référence entre en scène. 333 blocs.
    OnLoad,
    /// Le personnage meurt. 415 blocs.
    OnDeath,
    OnMurder,
    OnHit,
    OnHitWith,
    /// L'objet entre dans un inventaire. 201 blocs.
    OnAdd,
    OnEquip,
    OnUnequip,
    OnDrop,
    OnReset,
    /// Quelque chose est dans le volume de déclenchement. 134 blocs.
    OnTrigger,
    /// Quelque chose vient d'y entrer. 706 blocs — l'événement le plus fréquent du jeu.
    OnTriggerEnter,
    OnTriggerLeave,
    OnStartCombat,
    OnCombatEnd,
    OnPackageStart,
    OnPackageDone,
    OnPackageEnd,
    OnPackageChange,
    ScriptEffectStart,
    ScriptEffectUpdate,
    ScriptEffectFinish,
    SayToDone,
    OnMagicEffectHit,
    OnDestructionStageChange,
    OnFire,
    OnRelease,
    OnGrab,
    /// Le couvercle se lève, la porte s'ouvre.
    OnOpen,
    OnClose,
    /// Un événement que ce moteur ne connaît pas encore. Gardé sous son nom plutôt qu'écarté :
    /// un bloc inconnu doit se voir dans un recensement, pas disparaître.
    Other(String),
}

impl Event {
    fn parse(word: &str) -> Event {
        match word.to_ascii_lowercase().as_str() {
            "gamemode" => Event::GameMode,
            "menumode" => Event::MenuMode,
            "onactivate" => Event::OnActivate,
            "onload" => Event::OnLoad,
            "ondeath" => Event::OnDeath,
            "onmurder" => Event::OnMurder,
            "onhit" => Event::OnHit,
            "onhitwith" => Event::OnHitWith,
            "onadd" => Event::OnAdd,
            "onequip" => Event::OnEquip,
            "onunequip" => Event::OnUnequip,
            "ondrop" => Event::OnDrop,
            "onreset" => Event::OnReset,
            "ontrigger" => Event::OnTrigger,
            "ontriggerenter" => Event::OnTriggerEnter,
            "ontriggerleave" => Event::OnTriggerLeave,
            "onstartcombat" => Event::OnStartCombat,
            "oncombatend" => Event::OnCombatEnd,
            "onpackagestart" => Event::OnPackageStart,
            "onpackagedone" => Event::OnPackageDone,
            "onpackageend" => Event::OnPackageEnd,
            "onpackagechange" => Event::OnPackageChange,
            "scripteffectstart" => Event::ScriptEffectStart,
            "scripteffectupdate" => Event::ScriptEffectUpdate,
            "scripteffectfinish" => Event::ScriptEffectFinish,
            "saytodone" => Event::SayToDone,
            "onmagiceffecthit" => Event::OnMagicEffectHit,
            "ondestructionstagechange" => Event::OnDestructionStageChange,
            "onfire" => Event::OnFire,
            "onrelease" => Event::OnRelease,
            "ongrab" => Event::OnGrab,
            "onopen" => Event::OnOpen,
            "onclose" => Event::OnClose,
            _ => Event::Other(word.to_string()),
        }
    }
}

/// Un bloc `begin … end`.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub event: Event,
    /// Ce qui suit le nom de l'événement : le numéro de menu pour `MenuMode`, l'arme pour
    /// `OnHitWith`. Gardé sous forme de texte, faute de pouvoir résoudre un nom d'objet ici.
    pub filter: Vec<String>,
    pub body: Vec<Stmt>,
}

/// Un script analysé.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// Le nom déclaré par `scn`. Il ne coïncide pas toujours avec l'identifiant d'éditeur du
    /// record, et c'est celui du record qui fait foi pour retrouver le script.
    pub name: String,
    pub variables: Vec<Variable>,
    pub blocks: Vec<Block>,
}

/// Analyse un script complet, en-tête et blocs compris.
pub fn parse_script(source: &str) -> Result<Program, ParseError> {
    Parser::new(source).program()
}

/// Analyse un fragment : un corps d'instructions sans en-tête ni `begin`.
///
/// C'est sous cette forme que le jeu range les 7 371 scripts de réplique et les 737 scripts de
/// résultat d'étape de quête — du code posé là, qui s'exécute quand la réplique est dite ou
/// l'étape franchie.
pub fn parse_fragment(source: &str) -> Result<Vec<Stmt>, ParseError> {
    let mut parser = Parser::new(source);
    let body = parser.statements(&[])?;
    parser.expect_end("un fragment ne contient que des instructions")?;
    Ok(body)
}

// --- Analyse lexicale -------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Number(f32),
    Text(String),
    Dot,
    Comma,
    Open,
    Close,
    Op(BinOp),
    NewLine,
    /// Un caractère que le langage n'utilise pas.
    ///
    /// Ne pas échouer dessus est délibéré : le compilateur du jeu tolère du texte parasite après
    /// une déclaration de variable — on trouve dans le fichier un `short HDLab0   1= The
    /// laboratory is now "brewing" a drug`, sans point-virgule. Échouer ici perdrait le script
    /// entier ; le laisser passer permet à l'analyseur de sauter la fin de la ligne.
    Junk,
}

fn tokenize(source: &str) -> Vec<(Token, usize)> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut at = 0;
    let mut line = 1;

    while at < chars.len() {
        let c = chars[at];
        match c {
            '\n' => {
                out.push((Token::NewLine, line));
                line += 1;
                at += 1;
            }
            // Un deux-points ne veut rien dire ici. L'ordinateur du Cloaque d'Old World Blues en a
            // un, tapé pour un point-virgule, et le jeu passe outre.
            ' ' | '\t' | '\r' | ':' => at += 1,
            // Un commentaire court jusqu'au bout de la ligne, sans l'avaler.
            ';' => {
                while at < chars.len() && chars[at] != '\n' {
                    at += 1;
                }
            }
            '"' => {
                at += 1;
                let start = at;
                while at < chars.len() && chars[at] != '"' && chars[at] != '\n' {
                    at += 1;
                }
                out.push((Token::Text(chars[start..at].iter().collect()), line));
                // Une chaîne non refermée en fin de ligne ne doit pas manger le retour.
                if at < chars.len() && chars[at] == '"' {
                    at += 1;
                }
            }
            // `.5` est un nombre, mais `.1stFloorDetect` est l'accès à une variable dont le nom
            // commence par un chiffre — le jeu en déclare, et
            // `set repconhqfreeform.1stfloordetect to 1` réunit les deux pièges sur une ligne.
            '.' => {
                let mut after = at + 1;
                while after < chars.len() && chars[after].is_ascii_digit() {
                    after += 1;
                }
                let is_number = after > at + 1
                    && !chars.get(after).is_some_and(|&c| c.is_ascii_alphabetic() || c == '_');
                if is_number {
                    let (value, next) = read_number(&chars, at);
                    out.push((Token::Number(value), line));
                    at = next;
                } else {
                    out.push((Token::Dot, line));
                    at += 1;
                }
            }
            // Un `-` collé au chiffre qui suit, et précédé d'un blanc, est un littéral négatif et
            // non une soustraction. Mesuré : les 234 lignes du jeu qui écrivent un identifiant, un
            // blanc, puis `-chiffre` sont toutes des littéraux — `RewardKarma -75`,
            // `moveTo v34Loc01REF -32 32 0`, `Set iSceneState to -1`. Aucune soustraction ne
            // s'écrit ainsi : elles gardent toutes leurs espaces des deux côtés.
            '-' if chars.get(at + 1).is_some_and(char::is_ascii_digit)
                && (at == 0 || matches!(chars[at - 1], ' ' | '\t' | '\r' | '\n' | ',' | '(')) =>
            {
                let (value, next) = read_number(&chars, at + 1);
                out.push((Token::Number(-value), line));
                at = next;
            }
            ',' => {
                out.push((Token::Comma, line));
                at += 1;
            }
            '(' => {
                out.push((Token::Open, line));
                at += 1;
            }
            ')' => {
                out.push((Token::Close, line));
                at += 1;
            }
            // Un identifiant a le droit de commencer par un chiffre : le jeu déclare
            // `int 1stFloorDetect` et nomme un script `1EWatchFiendDeathScript`. Ce n'est donc un
            // nombre que si aucune lettre ne suit les chiffres.
            _ if c.is_ascii_digit() => {
                let mut after_digits = at;
                while after_digits < chars.len() && chars[after_digits].is_ascii_digit() {
                    after_digits += 1;
                }
                if chars.get(after_digits).is_some_and(|&c| c.is_ascii_alphabetic() || c == '_') {
                    let start = at;
                    while at < chars.len()
                        && (chars[at].is_ascii_alphanumeric() || chars[at] == '_')
                    {
                        at += 1;
                    }
                    out.push((Token::Word(chars[start..at].iter().collect()), line));
                } else {
                    let (value, next) = read_number(&chars, at);
                    out.push((Token::Number(value), line));
                    at = next;
                }
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let start = at;
                while at < chars.len() && (chars[at].is_ascii_alphanumeric() || chars[at] == '_') {
                    at += 1;
                }
                out.push((Token::Word(chars[start..at].iter().collect()), line));
            }
            _ => {
                let two: String = chars[at..(at + 2).min(chars.len())].iter().collect();
                let (op, width) = match two.as_str() {
                    "==" => (Some(BinOp::Eq), 2),
                    "!=" => (Some(BinOp::Ne), 2),
                    "<=" => (Some(BinOp::Le), 2),
                    ">=" => (Some(BinOp::Ge), 2),
                    "&&" => (Some(BinOp::And), 2),
                    "||" => (Some(BinOp::Or), 2),
                    _ => match c {
                        '+' => (Some(BinOp::Add), 1),
                        '-' => (Some(BinOp::Sub), 1),
                        '*' => (Some(BinOp::Mul), 1),
                        '/' => (Some(BinOp::Div), 1),
                        '%' => (Some(BinOp::Rem), 1),
                        '<' => (Some(BinOp::Lt), 1),
                        '>' => (Some(BinOp::Gt), 1),
                        // Le langage écrit l'égalité `==` ; le `=` isolé n'apparaît que dans du
                        // texte parasite, qu'on saute.
                        '=' => (Some(BinOp::Eq), 1),
                        _ => (None, 1),
                    },
                };
                out.push((op.map_or(Token::Junk, Token::Op), line));
                at += width;
            }
        }
    }

    out
}

/// Lit un nombre à partir de `at`, et rend sa valeur et la position juste après.
fn read_number(chars: &[char], at: usize) -> (f32, usize) {
    let start = at;
    let mut end = at;
    while end < chars.len() && chars[end].is_ascii_digit() {
        end += 1;
    }
    if chars.get(end) == Some(&'.') && chars.get(end + 1).is_some_and(char::is_ascii_digit) {
        end += 1;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
    }
    let text: String = chars[start..end].iter().collect();
    (text.parse().unwrap_or(0.0), end)
}

// --- Analyse syntaxique -----------------------------------------------------------------------

/// Les mots qui ne peuvent pas être un nom de variable ni de fonction.
const KEYWORDS: &[&str] =
    &["set", "to", "if", "elseif", "else", "endif", "begin", "end", "return", "scn", "scriptname"];

const DECLARATIONS: &[(&str, VarKind)] = &[
    ("short", VarKind::Integer),
    ("int", VarKind::Integer),
    ("long", VarKind::Integer),
    ("float", VarKind::Float),
    ("ref", VarKind::Reference),
    // Un seul script l'écrit en toutes lettres, dans Lonesome Road.
    ("reference", VarKind::Reference),
];

struct Parser {
    tokens: Vec<(Token, usize)>,
    at: usize,
    /// Les variables déclarées, d'où qu'elles viennent.
    ///
    /// Elles s'accumulent ici plutôt que dans le bloc courant parce que le compilateur du jeu les
    /// hisse toutes au niveau du script : `ChallengeAnimalSCRIPT` écrit `int rank` à l'intérieur
    /// de son `begin ScriptEffectStart`, et la table compilée du record la range malgré tout parmi
    /// les variables du script. Une variable est donc au script, jamais au bloc.
    variables: Vec<Variable>,
}

impl Parser {
    fn new(source: &str) -> Parser {
        Parser { tokens: tokenize(source), at: 0, variables: Vec::new() }
    }

    /// Lit `<type> <nom>`, et jette le reste de la ligne.
    ///
    /// Le compilateur du jeu tolère du texte derrière une déclaration, et le fichier en contient :
    /// `short HDLab0    1= The laboratory is now "brewing" a drug`, sans point-virgule.
    fn declaration(&mut self, kind: VarKind) -> Result<(), ParseError> {
        self.at += 1;
        match self.peek() {
            Some(Token::Word(name)) => {
                self.variables.push(Variable { name: name.clone(), kind });
                self.at += 1;
            }
            _ => return self.fail("une déclaration attend un nom de variable"),
        }
        self.skip_rest_of_line();
        self.end_of_line("après une déclaration")
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|(token, _)| token)
    }

    /// La ligne du jeton courant, ou celle du dernier jeton si on est au bout.
    fn line(&self) -> usize {
        self.tokens
            .get(self.at)
            .or_else(|| self.tokens.last())
            .map_or(1, |&(_, line)| line)
    }

    fn fail<T>(&self, message: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError { line: self.line(), message: message.into() })
    }

    /// Le mot courant en minuscules, s'il y en a un.
    fn word(&self) -> Option<String> {
        match self.peek() {
            Some(Token::Word(w)) => Some(w.to_ascii_lowercase()),
            _ => None,
        }
    }

    fn skip_blank_lines(&mut self) {
        while matches!(self.peek(), Some(Token::NewLine)) {
            self.at += 1;
        }
    }

    /// Saute une ligne purement décorative, et dit si elle en a sauté une.
    ///
    /// `VMS12QuestScript` sépare ses paragraphes de déclarations par des rangées de tirets, sans
    /// `;` pour les annoncer — le compilateur du jeu les a ignorées. Le critère est étroit à
    /// dessein : la ligne ne doit contenir ni mot, ni nombre, ni chaîne, donc aucune instruction
    /// ne peut s'y cacher. Sans cela il faudrait tolérer *toute* ligne incomprise, et un script
    /// mal lu passerait pour un script bien lu.
    fn skip_decorative_line(&mut self) -> bool {
        let mut end = self.at;
        loop {
            match self.tokens.get(end).map(|(token, _)| token) {
                None | Some(Token::NewLine) => break,
                Some(Token::Word(_) | Token::Number(_) | Token::Text(_)) => return false,
                Some(_) => end += 1,
            }
        }
        if end == self.at {
            return false;
        }
        self.at = end;
        if matches!(self.peek(), Some(Token::NewLine)) {
            self.at += 1;
        }
        true
    }

    /// Saute tout ce qui reste sur la ligne courante.
    fn skip_rest_of_line(&mut self) {
        while !matches!(self.peek(), None | Some(Token::NewLine)) {
            self.at += 1;
        }
    }

    /// Exige la fin de l'instruction : un retour à la ligne, ou la fin du source.
    fn end_of_line(&mut self, what: &str) -> Result<(), ParseError> {
        match self.peek() {
            None => Ok(()),
            Some(Token::NewLine) => {
                self.at += 1;
                Ok(())
            }
            Some(token) => self.fail(format!("{what} : {} en trop", describe(token))),
        }
    }

    fn expect_end(&mut self, what: &str) -> Result<(), ParseError> {
        self.skip_blank_lines();
        match self.peek() {
            None => Ok(()),
            Some(token) => self.fail(format!("{what} : {} inattendu", describe(token))),
        }
    }

    fn program(&mut self) -> Result<Program, ParseError> {
        let mut program =
            Program { name: String::new(), variables: Vec::new(), blocks: Vec::new() };

        loop {
            self.skip_blank_lines();
            if self.peek().is_none() {
                break;
            }
            if self.skip_decorative_line() {
                continue;
            }
            // Une déclaration a le droit de se trouver n'importe où, ici comme dans un bloc.
            let Some(word) = self.word() else {
                return self.fail("ni une déclaration, ni un bloc, ni un séparateur");
            };

            match word.as_str() {
                "scn" | "scriptname" => {
                    self.at += 1;
                    match self.peek() {
                        Some(Token::Word(name)) => {
                            program.name = name.clone();
                            self.at += 1;
                        }
                        _ => return self.fail("`scn` attend le nom du script"),
                    }
                    // Comme après une déclaration, le compilateur du jeu laisse traîner du texte
                    // derrière le nom : `188tradingpostbehavior` en porte.
                    self.skip_rest_of_line();
                    self.end_of_line("après le nom du script")?;
                }
                "begin" => program.blocks.push(self.block()?),
                _ => match DECLARATIONS.iter().find(|(key, _)| *key == word) {
                    Some(&(_, kind)) => self.declaration(kind)?,
                    None => return self.fail(format!("`{word}` n'a rien à faire hors d'un bloc")),
                },
            }
        }

        program.variables = std::mem::take(&mut self.variables);
        Ok(program)
    }

    fn block(&mut self) -> Result<Block, ParseError> {
        self.at += 1; // `begin`
        let event = match self.peek() {
            Some(Token::Word(name)) => {
                let event = Event::parse(name);
                self.at += 1;
                event
            }
            _ => return self.fail("`begin` attend un nom d'événement"),
        };

        // Ce qui suit l'événement le précise : `begin MenuMode 1013`, `begin OnHitWith WeapX`.
        let mut filter = Vec::new();
        loop {
            match self.peek() {
                Some(Token::Word(w)) => filter.push(w.clone()),
                Some(Token::Number(n)) => filter.push(n.to_string()),
                _ => break,
            }
            self.at += 1;
        }
        self.end_of_line("après l'en-tête du bloc")?;

        let body = self.statements(&["end"])?;
        if self.word().as_deref() != Some("end") {
            return self.fail("bloc jamais refermé par `end`");
        }
        self.at += 1;
        // Quelques blocs se referment en rappelant l'événement qu'ils ferment — `End OnAdd`.
        self.skip_rest_of_line();
        self.end_of_line("après `end`")?;

        Ok(Block { event, filter, body })
    }

    /// Lit des instructions jusqu'à rencontrer l'un des mots d'arrêt, qu'elle ne consomme pas.
    ///
    /// Tolère au passage les fermetures orphelines, parce que le fichier du jeu en contient et que
    /// le compilateur d'origine les a acceptées — ces scripts tournent dans le vrai jeu, donc ils
    /// doivent tourner ici. `VCG01GrabSkullTriggerSCRIPT` referme un seul `if` avec deux `endif` ;
    /// `SantiagoFXSCRIPT` écrit une chaîne de conditions où chaque `elseif` arrive *après* le
    /// `endif` qui aurait dû le précéder. Dans ce dernier cas, reprendre l'`elseif` comme un `if`
    /// neuf donne exactement le comportement voulu : les conditions de la chaîne s'excluent
    /// mutuellement, donc les enchaîner ou les juxtaposer revient au même.
    fn statements(&mut self, stops: &[&str]) -> Result<Vec<Stmt>, ParseError> {
        let mut out = Vec::new();
        loop {
            self.skip_blank_lines();
            if self.peek().is_none() {
                break;
            }
            if let Some(word) = self.word() {
                // `end` referme toujours, même une conditionnelle restée ouverte : c'est ce qui
                // permet à un `if` sans `endif` de ne pas emporter le bloc entier.
                if word == "end" || stops.contains(&word.as_str()) {
                    break;
                }
                match word.as_str() {
                    "endif" => {
                        self.at += 1;
                        self.skip_rest_of_line();
                        self.end_of_line("après un `endif` orphelin")?;
                        continue;
                    }
                    // Un `else` orphelin s'ignore, mais sans avaler la suite de la ligne : il
                    // peut être suivi d'un `if` qui, lui, ouvre une vraie conditionnelle.
                    "else" => {
                        self.at += 1;
                        continue;
                    }
                    "elseif" => {
                        out.push(self.if_statement()?);
                        continue;
                    }
                    _ => {
                        // Une déclaration au milieu d'un bloc : elle appartient quand même au
                        // script, et ne produit aucune instruction.
                        if let Some(&(_, kind)) =
                            DECLARATIONS.iter().find(|(key, _)| *key == word)
                        {
                            self.declaration(kind)?;
                            continue;
                        }
                    }
                }
            }
            out.push(self.statement()?);
        }
        Ok(out)
    }

    fn statement(&mut self) -> Result<Stmt, ParseError> {
        match self.word().as_deref() {
            Some("set") => {
                self.at += 1;
                let (target, name) = self.dotted_name("`set` attend un nom de variable")?;
                if self.word().as_deref() != Some("to") {
                    return self.fail("`set` attend `to` après la variable");
                }
                self.at += 1;
                let value = self.expression()?;
                self.end_of_line("après une affectation")?;
                Ok(Stmt::Set { target, name, value })
            }
            Some("if") => self.if_statement(),
            Some("return") => {
                self.at += 1;
                self.end_of_line("après `return`")?;
                Ok(Stmt::Return)
            }
            _ => {
                let call = self.expression()?;
                self.end_of_line("après un appel")?;
                Ok(Stmt::Call(call))
            }
        }
    }

    fn if_statement(&mut self) -> Result<Stmt, ParseError> {
        let mut branches = Vec::new();
        let mut otherwise = Vec::new();
        self.at += 1; // `if`

        loop {
            let condition = self.expression()?;
            self.end_of_line("après une condition")?;
            let body = self.statements(&["elseif", "else", "endif"])?;
            branches.push((condition, body));

            match self.word().as_deref() {
                Some("elseif") => self.at += 1,
                Some("else") => {
                    self.at += 1;
                    // Le jeu écrit son `elseif` de trois façons : `elseif`, `else if` en deux
                    // mots, et `else ( Freed == 0 )` où le `else` porte quand même une
                    // condition. Un vrai `else`, lui, est seul sur sa ligne.
                    if self.word().as_deref() == Some("if") {
                        self.at += 1;
                    }
                    if !matches!(self.peek(), None | Some(Token::NewLine)) {
                        continue;
                    }
                    self.end_of_line("après `else`")?;
                    otherwise = self.statements(&["endif"])?;
                    break;
                }
                // Un `if` que le script oublie de refermer : le `end` du bloc l'emporte, et la
                // conditionnelle se ferme avec lui. La fin du source, elle, ne pardonne rien —
                // un script tronqué doit se signaler.
                Some("endif") | Some("end") => break,
                _ => return self.fail("`if` jamais refermé par `endif`"),
            }
        }

        match self.word().as_deref() {
            Some("endif") => {
                self.at += 1;
                self.end_of_line("après `endif`")?;
            }
            _ => {} // `end` : la boucle n'a pu sortir que par là.
        }

        Ok(Stmt::If { branches, otherwise })
    }

    /// Lit `nom` ou `cible.nom`.
    fn dotted_name(&mut self, what: &str) -> Result<(Option<String>, String), ParseError> {
        let first = match self.peek() {
            Some(Token::Word(w)) if !KEYWORDS.contains(&w.to_ascii_lowercase().as_str()) => {
                w.clone()
            }
            _ => return self.fail(what),
        };
        self.at += 1;

        if matches!(self.peek(), Some(Token::Dot)) {
            self.at += 1;
            match self.peek() {
                Some(Token::Word(w)) => {
                    let name = w.clone();
                    self.at += 1;
                    return Ok((Some(first), name));
                }
                _ => return self.fail("un point attend un nom après lui"),
            }
        }
        Ok((None, first))
    }

    fn expression(&mut self) -> Result<Expr, ParseError> {
        self.binary(0)
    }

    /// Analyse par grimpée de priorité : `||` lie le moins fort, la multiplication le plus.
    fn binary(&mut self, level: usize) -> Result<Expr, ParseError> {
        const LEVELS: &[&[BinOp]] = &[
            &[BinOp::Or],
            &[BinOp::And],
            &[BinOp::Eq, BinOp::Ne, BinOp::Lt, BinOp::Le, BinOp::Gt, BinOp::Ge],
            &[BinOp::Add, BinOp::Sub],
            &[BinOp::Mul, BinOp::Div, BinOp::Rem],
        ];

        let Some(&ops) = LEVELS.get(level) else { return self.unary() };

        let mut left = self.binary(level + 1)?;
        while let Some(&Token::Op(op)) = self.peek() {
            if !ops.contains(&op) {
                break;
            }
            self.at += 1;
            // Un opérateur sans rien derrière lui ne peut être qu'une coquille, et le fichier en
            // contient une : l'étape 0 de la quête `VCG01` finit une ligne par
            // `ApplyImageSpaceModifier VCG01FadeInFromBlackISFX *`. Le compilateur du jeu l'a
            // laissée passer ; l'ignorer garde l'instruction, échouer perdrait tout le fragment.
            if matches!(self.peek(), None | Some(Token::NewLine)) {
                break;
            }
            let right = self.binary(level + 1)?;
            left = Expr::Binary { op, left: Box::new(left), right: Box::new(right) };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        if matches!(self.peek(), Some(Token::Op(BinOp::Sub))) {
            self.at += 1;
            let value = self.unary()?;
            return Ok(Expr::Unary { op: UnaryOp::Neg, value: Box::new(value) });
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        match self.peek().cloned() {
            Some(Token::Number(value)) => {
                self.at += 1;
                Ok(Expr::Number(value))
            }
            Some(Token::Text(text)) => {
                self.at += 1;
                Ok(Expr::Text(text))
            }
            Some(Token::Open) => {
                self.at += 1;
                let inner = self.expression()?;
                if !matches!(self.peek(), Some(Token::Close)) {
                    return self.fail("parenthèse jamais refermée");
                }
                self.at += 1;
                Ok(inner)
            }
            Some(Token::Word(_)) => {
                let (target, name) = self.dotted_name("un nom était attendu")?;
                // Les arguments s'avalent tant que le jeton suivant peut en commencer un. C'est
                // le premier opérateur — ou la fin de la ligne — qui ferme la liste.
                let mut args = Vec::new();
                loop {
                    if matches!(self.peek(), Some(Token::Comma)) {
                        self.at += 1;
                        continue;
                    }
                    if !self.starts_argument() {
                        break;
                    }
                    args.push(self.argument()?);
                }
                Ok(Expr::Name { target, name, args })
            }
            Some(token) => self.fail(format!("{} n'a pas sa place dans une expression", describe(&token))),
            None => self.fail("expression attendue"),
        }
    }

    fn starts_argument(&self) -> bool {
        match self.peek() {
            Some(Token::Number(_)) | Some(Token::Text(_)) => true,
            // Un mot-clé ne peut pas être un argument : c'est le `to` de `set x to y`.
            Some(Token::Word(w)) => !KEYWORDS.contains(&w.to_ascii_lowercase().as_str()),
            _ => false,
        }
    }

    /// Un argument est toujours un atome : jamais un appel avec ses propres arguments, faute de
    /// quoi `SetObjectiveDisplayed VMS38 10 1` verrait `VMS38` avaler `10` et `1`.
    fn argument(&mut self) -> Result<Expr, ParseError> {
        match self.peek().cloned() {
            Some(Token::Number(value)) => {
                self.at += 1;
                Ok(Expr::Number(value))
            }
            Some(Token::Text(text)) => {
                self.at += 1;
                Ok(Expr::Text(text))
            }
            _ => {
                let (target, name) = self.dotted_name("un argument était attendu")?;
                Ok(Expr::Name { target, name, args: Vec::new() })
            }
        }
    }
}

fn describe(token: &Token) -> String {
    match token {
        Token::Word(w) => format!("`{w}`"),
        Token::Number(n) => format!("le nombre {n}"),
        Token::Text(t) => format!("la chaîne \"{t}\""),
        Token::Dot => "un point".into(),
        Token::Comma => "une virgule".into(),
        Token::Open => "une parenthèse ouvrante".into(),
        Token::Close => "une parenthèse fermante".into(),
        Token::Op(_) => "un opérateur".into(),
        Token::NewLine => "une fin de ligne".into(),
        Token::Junk => "un caractère inconnu".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(name: &str) -> Expr {
        Expr::Name { target: None, name: name.into(), args: Vec::new() }
    }

    fn only_statement(source: &str) -> Stmt {
        let body = parse_fragment(source).expect("le fragment doit s'analyser");
        assert_eq!(body.len(), 1, "un seul énoncé attendu dans {source:?}");
        body.into_iter().next().unwrap()
    }

    fn call_of(source: &str) -> (Option<String>, String, Vec<Expr>) {
        match only_statement(source) {
            Stmt::Call(Expr::Name { target, name, args }) => (target, name, args),
            other => panic!("un appel était attendu, pas {other:?}"),
        }
    }

    fn condition_of(source: &str) -> Expr {
        match only_statement(source) {
            Stmt::If { branches, .. } => branches[0].0.clone(),
            other => panic!("une conditionnelle était attendue, pas {other:?}"),
        }
    }

    #[test]
    fn reads_the_two_oddities_of_the_dlc() {
        let program = parse_script(
            "scn X\nreference rActor\nbegin OnTriggerEnter\nset rActor to getActionRef\nshowMessage Y:\nend\n",
        )
        .expect("script des DLC");
        assert_eq!(program.variables, [Variable { name: "rActor".into(), kind: VarKind::Reference }]);
    }

    #[test]
    fn reads_a_whole_script() {
        let program = parse_script(
            "scn VCampGoldLoudspeakerScript\n\
             \n\
             int DoOnce\n\
             ref mySelf\n\
             \n\
             begin onLoad\n\
             \tif DoOnce == 0\n\
             \t\tset mySelf to getSelf\n\
             \t\tactivate mySelf\n\
             \t\tset DoOnce to 1\n\
             \tendif\n\
             end\n",
        )
        .expect("script du jeu");

        assert_eq!(program.name, "VCampGoldLoudspeakerScript");
        assert_eq!(
            program.variables,
            [
                Variable { name: "DoOnce".into(), kind: VarKind::Integer },
                Variable { name: "mySelf".into(), kind: VarKind::Reference },
            ]
        );
        assert_eq!(program.blocks.len(), 1);
        assert_eq!(program.blocks[0].event, Event::OnLoad);
        match &program.blocks[0].body[..] {
            [Stmt::If { branches, otherwise }] => {
                assert_eq!(branches.len(), 1);
                assert_eq!(branches[0].1.len(), 3, "trois instructions dans la branche");
                assert!(otherwise.is_empty());
            }
            other => panic!("une conditionnelle était attendue, pas {other:?}"),
        }
    }

    /// Le cœur de la grammaire : sans parenthèses ni virgules, c'est le premier opérateur qui
    /// ferme la liste d'arguments.
    #[test]
    fn arguments_stop_at_the_first_operator() {
        assert_eq!(
            condition_of("if GetStage VMS38 >= 10\nendif\n"),
            Expr::Binary {
                op: BinOp::Ge,
                left: Box::new(Expr::Name {
                    target: None,
                    name: "GetStage".into(),
                    args: vec![name("VMS38")],
                }),
                right: Box::new(Expr::Number(10.0)),
            }
        );
    }

    /// Un argument est un atome : sinon `VMS38` avalerait `10` et `1`, et l appel n aurait qu un
    /// seul argument au lieu de trois.
    #[test]
    fn arguments_are_atoms_never_nested_calls() {
        let (target, fname, args) = call_of("SetObjectiveDisplayed VMS38 10 1\n");
        assert_eq!((target, fname.as_str()), (None, "SetObjectiveDisplayed"));
        assert_eq!(args, [name("VMS38"), Expr::Number(10.0), Expr::Number(1.0)]);
    }

    #[test]
    fn reads_a_call_on_a_reference() {
        let (target, fname, args) = call_of("Player.AddItem Caps001 100\n");
        assert_eq!(target.as_deref(), Some("Player"));
        assert_eq!(fname, "AddItem");
        assert_eq!(args, [name("Caps001"), Expr::Number(100.0)]);
    }

    /// La virgule est décorative : le jeu écrit `StartConversation Player, Greeting`.
    #[test]
    fn commas_separate_nothing() {
        let (_, _, args) =
            call_of("VStreetNCRMonorailGuard01REF.StartConversation Player, Greeting\n");
        assert_eq!(args, [name("Player"), name("Greeting")]);
    }

    #[test]
    fn operators_bind_in_the_expected_order() {
        let value = match only_statement("set x to 1 + 2 * 3\n") {
            Stmt::Set { value, .. } => value,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            value,
            Expr::Binary {
                op: BinOp::Add,
                left: Box::new(Expr::Number(1.0)),
                right: Box::new(Expr::Binary {
                    op: BinOp::Mul,
                    left: Box::new(Expr::Number(2.0)),
                    right: Box::new(Expr::Number(3.0)),
                }),
            }
        );

        // La comparaison lie plus fort que `&&`, qui lie plus fort que `||`.
        match condition_of("if iCount == 1 && fTimer >= 0.1\nendif\n") {
            Expr::Binary { op: BinOp::And, .. } => {}
            other => panic!("`&&` devait être la racine, pas {other:?}"),
        }
        match condition_of("if a == 1 || b == 2 && c == 3\nendif\n") {
            Expr::Binary { op: BinOp::Or, right, .. } => {
                assert!(matches!(*right, Expr::Binary { op: BinOp::And, .. }));
            }
            other => panic!("`||` devait être la racine, pas {other:?}"),
        }
    }

    /// Un `-` collé au chiffre est un littéral ; entouré d espaces, c est une soustraction.
    /// `moveTo v34Loc01REF -32 32 0` en dépend, et `set timer to timer + x` aussi.
    #[test]
    fn a_glued_minus_is_a_negative_argument_a_spaced_one_is_a_subtraction() {
        let (_, _, args) = call_of("v34F2CagedGhoul01REF.moveTo v34Loc01REF -32 32 0\n");
        assert_eq!(
            args,
            [name("v34Loc01REF"), Expr::Number(-32.0), Expr::Number(32.0), Expr::Number(0.0)]
        );

        let value = match only_statement("set x to y - 1\n") {
            Stmt::Set { value, .. } => value,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            value,
            Expr::Binary {
                op: BinOp::Sub,
                left: Box::new(name("y")),
                right: Box::new(Expr::Number(1.0)),
            }
        );
    }

    /// `int 1stFloorDetect` puis `set repconhqfreeform.1stfloordetect to 1` : un nom peut
    /// commencer par un chiffre, y compris après un point — où il ne faut surtout pas lire `.1`
    /// comme un nombre.
    #[test]
    fn a_name_may_start_with_a_digit() {
        let program = parse_script(
            "scn 1EWatchFiendDeathScript\nint 1stFloorDetect\nbegin GameMode\n\
             set repconhqfreeform.1stfloordetect to 1\nend\n",
        )
        .expect("noms commençant par un chiffre");
        assert_eq!(program.name, "1EWatchFiendDeathScript");
        assert_eq!(program.variables[0].name, "1stFloorDetect");
        match &program.blocks[0].body[0] {
            Stmt::Set { target, name, value } => {
                assert_eq!(target.as_deref(), Some("repconhqfreeform"));
                assert_eq!(name, "1stfloordetect");
                assert_eq!(*value, Expr::Number(1.0));
            }
            other => panic!("{other:?}"),
        }
        // Le vrai nombre décimal reste un nombre.
        assert_eq!(
            only_statement("set f to 0.25\n"),
            Stmt::Set { target: None, name: "f".into(), value: Expr::Number(0.25) }
        );
    }

    #[test]
    fn reads_a_quoted_string() {
        match condition_of("if IsDLCInstalled \"Tribal Pack\" != 1\nendif\n") {
            Expr::Binary { left, .. } => assert_eq!(
                *left,
                Expr::Name {
                    target: None,
                    name: "IsDLCInstalled".into(),
                    args: vec![Expr::Text("Tribal Pack".into())],
                }
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn comments_and_blank_lines_disappear() {
        let body =
            parse_fragment("; on commence\n\nStopQuest VCG00 ; et on note\n\n;VictorREF.disable\n")
                .expect("commentaires");
        assert_eq!(body.len(), 1, "seul l appel non commenté subsiste");
    }

    // --- Les tolérances, chacune motivée par un script réel du jeu -----------------------------

    /// `SantiagoFXSCRIPT` place chaque `elseif` *après* le `endif` qui aurait dû le précéder.
    /// Reprendre l `elseif` comme un `if` neuf donne le même comportement : les conditions de la
    /// chaîne s excluent mutuellement.
    #[test]
    fn tolerates_an_elseif_stranded_after_its_endif() {
        let program = parse_script(
            "scn SantiagoFXSCRIPT\nint bump\nbegin gamemode\n\
             \tif timer > 1.5 && bump == 0\n\t\tset bump to 1\n\tendif\n\
             \telseif timer > 2.5 && bump == 1\n\t\tset bump to 2\n\tendif\n\
             end\n",
        )
        .expect("chaîne malformée mais livrée telle quelle par le jeu");
        let body = &program.blocks[0].body;
        assert_eq!(body.len(), 2, "deux conditionnelles juxtaposées");
        assert!(matches!(body[0], Stmt::If { .. }) && matches!(body[1], Stmt::If { .. }));
    }

    /// `VCG01GrabSkullTriggerSCRIPT` referme un seul `if` avec deux `endif`.
    #[test]
    fn tolerates_an_orphan_endif() {
        let program = parse_script(
            "ScriptName VCG01GrabSkullTriggerSCRIPT\nbegin onTriggerEnter\n\
             \tif IsActionRef player == 1\n\t\tsetStage CGTutorial 20\n\tendif\n\tendif\nEnd\n",
        )
        .expect("`endif` en trop");
        assert_eq!(program.blocks[0].body.len(), 1);
    }

    /// `ChallengeAnimalSCRIPT` déclare `int rank` *à l intérieur* de son bloc, puis s en sert.
    /// Le compilateur du jeu la range parmi les variables du script : on en fait autant.
    #[test]
    fn hoists_a_declaration_written_inside_a_block() {
        let program = parse_script(
            "scn ChallengeAnimalSCRIPT\nbegin ScriptEffectStart\n\
             int rank;\nset rank to player.HasPerk AnimalChallengePerk\nend\n",
        )
        .expect("déclaration dans un bloc");
        assert_eq!(
            program.variables,
            [Variable { name: "rank".into(), kind: VarKind::Integer }],
            "la variable appartient au script, pas au bloc"
        );
        assert_eq!(program.blocks[0].body.len(), 1, "une déclaration ne produit aucune instruction");
    }

    /// `VMS12QuestScript` sépare ses paragraphes par des rangées de tirets, sans `;`.
    #[test]
    fn skips_a_row_of_dashes_used_as_a_separator() {
        let program = parse_script(
            "scn VMS12QuestScript\n\
             ------------------------------\n\
             short bFirstReconHelp\n\
             ------------------------------\n\
             begin GameMode\nend\n",
        )
        .expect("séparateurs décoratifs");
        assert_eq!(program.variables.len(), 1);
        assert_eq!(program.blocks.len(), 1);
    }

    /// Le piège que la tolérance précédente doit éviter : une ligne incomprise en tête de script
    /// ne doit pas faire abandonner la lecture en silence, sinon un script à moitié lu passe pour
    /// un script bien lu — et son `begin` disparaît sans que rien ne le signale.
    #[test]
    fn an_unreadable_top_level_line_is_never_swallowed() {
        let error = parse_script("scn S\n\"du texte egare\"\nbegin GameMode\nDisable\nend\n")
            .expect_err("une ligne incomprise doit se signaler");
        assert_eq!(error.line, 2);
    }

    /// Le jeu écrit son `elseif` de trois façons.
    #[test]
    fn tolerates_the_three_spellings_of_elseif() {
        for source in [
            "if a == 1\nDisable\nelseif a == 2\nEnable\nendif\n",
            "if a == 1\nDisable\nelse if a == 2\nEnable\nendif\n",
            "if a == 1\nDisable\nelse ( a == 2 )\nEnable\nendif\n",
        ] {
            match only_statement(source) {
                Stmt::If { branches, otherwise } => {
                    assert_eq!(branches.len(), 2, "deux branches gardées dans {source:?}");
                    assert!(otherwise.is_empty(), "aucun sinon dans {source:?}");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_real_else_still_works() {
        match only_statement("if a == 1\nDisable\nelse\nEnable\nendif\n") {
            Stmt::If { branches, otherwise } => {
                assert_eq!(branches.len(), 1);
                assert_eq!(otherwise.len(), 1);
            }
            other => panic!("{other:?}"),
        }
    }

    /// `VMSRSEchoQuestTakeLogScript` referme son bloc par `End OnAdd`, et
    /// `VCassTimerRegionBarkScript` laisse un `if` sans `endif` jusqu au `End`.
    #[test]
    fn tolerates_a_named_end_and_an_unclosed_if() {
        let program = parse_script("scn S\nbegin OnAdd\nRemoveMe\nEnd OnAdd\n")
            .expect("`End` qui nomme son événement");
        assert_eq!(program.blocks[0].event, Event::OnAdd);
        assert_eq!(program.blocks[0].body.len(), 1);

        let program = parse_script("scn S\nbegin GameMode\nif a == 1\nDisable\nEnd\n")
            .expect("`if` jamais refermé");
        assert!(matches!(program.blocks[0].body[0], Stmt::If { .. }));
    }

    /// L étape 0 de `VCG01` finit une ligne par un `*` sans opérande.
    #[test]
    fn tolerates_an_operator_with_nothing_after_it() {
        let (_, fname, args) = call_of("ApplyImageSpaceModifier VCG01FadeInFromBlackISFX *\n");
        assert_eq!(fname, "ApplyImageSpaceModifier");
        assert_eq!(args, [name("VCG01FadeInFromBlackISFX")]);
    }

    /// Le compilateur du jeu laisse traîner du texte derrière une déclaration, et le fichier en
    /// contient : `short HDLab0    1= The laboratory is now "brewing" a drug`.
    #[test]
    fn tolerates_junk_after_a_declaration() {
        let program = parse_script(
            "scn S\nshort HDLab0\t1= The laboratory is now \"brewing\" a drug\n\
             begin GameMode\nend\n",
        )
        .expect("texte parasite après une déclaration");
        assert_eq!(program.variables[0].name, "HDLab0");
        assert_eq!(program.variables.len(), 1);
    }

    // --- Ce qui doit encore échouer -----------------------------------------------------------

    /// La tolérance a des limites : un script tronqué doit se signaler, pas s analyser à moitié.
    #[test]
    fn still_refuses_what_makes_no_sense() {
        assert!(parse_script("scn S\nbegin GameMode\nDisable\n").is_err(), "bloc jamais refermé");
        assert!(parse_script("scn S\nDisable\n").is_err(), "instruction hors de tout bloc");
        assert!(parse_fragment("set to 1\n").is_err(), "affectation sans variable");
        assert!(parse_fragment("set x 1\n").is_err(), "affectation sans `to`");
        assert!(parse_fragment("if a == 1\n").is_err(), "conditionnelle jamais refermée");
    }

    #[test]
    fn an_error_names_its_line() {
        let error = parse_fragment("Disable\nEnable\nset to 1\n").unwrap_err();
        assert_eq!(error.line, 3);
    }
}
