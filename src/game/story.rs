//! Un joueur de papier qui suit la quête principale : il parle, attend, entre et active, sans corps ni
//! image, sur les vraies données. Là où il s'arrête, un vrai joueur s'arrêterait aussi.
//!
//! Une conversation s'explore en entier : le robot essaie chaque réponse jusqu'à ce que l'histoire avance.
//! Il ne juge donc pas si le chemin est bon, seulement s'il existe.

use std::collections::{HashMap, VecDeque};

use super::dialogue::Dialogue;
use super::script::{Effect, Event, Frame, Machine};
use crate::formats::esm::EsmContents;
use crate::formats::esm::dialogue::{Compare, Condition, Operand, RunOn};
use crate::vfs::VirtualFileSystem;

struct Robot {
    esm: EsmContents,
    vfs: VirtualFileSystem,
    m: Machine,
    d: Dialogue,
    here: u32,
    at: [f32; 3],
    days: f32,
    /// Ce qui s'est dit en dernier, pour comprendre un échec.
    heard: Vec<String>,
    tried: std::collections::HashSet<u32>,
    /// Les étapes que personne n'a données.
    missed: usize,
    /// Le bouton que le robot presse quand un message en propose.
    answer: usize,
    /// Un script a rendu la main au menu principal.
    over: bool,
}

impl Robot {
    fn new() -> Self {
        let vfs = VirtualFileSystem::default();
        let mut esm = crate::formats::esm::load(&crate::vfs::installed_data().join("FalloutNV.esm")).unwrap();
        let main = esm.worldspace_by_editor_id("WastelandNV").unwrap().form_id;
        esm.open_worlds(main);
        let mut m = Machine::load(&esm);
        let inside = esm.interiors.values().flat_map(|c| c.references.iter().chain(&c.actors));
        for r in esm.references.iter().chain(&esm.actor_refs).filter(|r| r.worldspace == main).chain(inside) {
            if let Some(&script) = esm.object_scripts.get(&r.base_id) {
                m.place(r, script);
            }
        }
        let d = Dialogue::new(&esm);
        Self { esm, vfs, m, d, here: 0, at: [0.0; 3], days: 1.0, heard: Vec::new(), tried: Default::default(), missed: 0, answer: 0, over: false }
    }

    fn id(&self, name: &str) -> u32 {
        *self.esm.forms_by_name.get(&name.to_lowercase()).unwrap_or_else(|| panic!("{name} n'existe pas"))
    }

    fn stage(&self, quest: &str) -> i32 {
        self.m.quests().get(&self.id(quest)).map_or(-1, |q| i32::from(q.stage))
    }

    /// Va se tenir près de quelqu'un ou de quelque chose.
    fn go(&mut self, name: &str) {
        let at = self.m.whereabouts(self.id(name)).unwrap_or_else(|| panic!("{name} n'est nulle part"));
        (self.here, self.at) = (at.place, at.position);
        self.wait(1.0);
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            let effects = self.m.drain_effects();
            if effects.is_empty() {
                break;
            }
            for effect in effects {
                match effect {
                    Effect::Say { speaker, topic, target } => self.d.say(speaker, topic, target),
                    Effect::Converse { speaker, target, topic } if self.d.current.is_none() => {
                        self.d.converse(speaker, target, topic, &self.esm, &mut self.m, &self.vfs);
                    }
                    Effect::Topic(topic) => self.d.learn(topic),
                    Effect::Open(menu) => self.m.menu_closed(menu),
                    Effect::Over => self.over = true,
                    Effect::Ask { owner, .. } => self.m.answer(owner, self.answer),
                    Effect::Moved { form, at } if form == self.m.player_form() => (self.here, self.at) = (at.place, at.position),
                    _ => {}
                }
            }
        }
    }

    fn wait(&mut self, seconds: f32) {
        for _ in 0..(seconds * 5.0) as usize {
            self.m.tick(Frame { delta: 0.2, hour: 12.0, days: self.days, player: self.at, here: self.here, facing: 0.0 });
            self.settle();
            self.d.update(0.2, &self.esm, &mut self.m, &self.vfs);
        }
    }

    /// Laisse parler jusqu'à une question, ou jusqu'à la fin.
    fn listen(&mut self) {
        for _ in 0..80 {
            self.settle();
            let Some(line) = self.d.current.as_ref().map(|c| c.line.as_ref().map(|l| l.text.clone())) else { return };
            let Some(text) = line else { return };
            self.heard.push(text);
            self.d.skip(&self.esm, &mut self.m, &self.vfs);
        }
    }

    /// Parle à quelqu'un jusqu'à ce que `done` soit vrai, en essayant toutes les réponses.
    fn talk(&mut self, name: &str, done: impl Fn(&mut Robot) -> bool) -> bool {
        let (who, player) = (self.id(name), self.m.player_form());
        self.heard.clear();
        self.d.current = None;
        self.d.converse(who, player, 0, &self.esm, &mut self.m, &self.vfs);
        self.listen();
        if done(self) {
            return true;
        }
        let mut tried: HashMap<u32, usize> = HashMap::new();
        let mut ended = None;
        let mut open = VecDeque::from([(self.m.snapshot(), self.d.snapshot(), self.heard.clone())]);
        let start = (self.m.snapshot(), self.heard.clone());
        for _ in 0..600 {
            let Some((machine, talk, heard)) = open.pop_front() else { break };
            let Some(talk) = talk else { continue };
            let count = {
                self.enter(&machine, &talk);
                self.d.current.as_ref().map_or(0, |c| c.choices.len())
            };
            if std::env::var("RECIT").is_ok() {
                println!("    ? {:?}", self.d.current.iter().flat_map(|c| &c.choices).map(|c| format!("{:x} {}", c.info, c.text)).collect::<Vec<_>>());
            }
            for choice in 0..count {
                self.enter(&machine, &talk);
                self.heard = heard.clone();
                self.d.hover(choice);
                let Some(asked) = self.d.current.as_ref().and_then(|c| c.choices.get(choice)).cloned() else { continue };
                let times = tried.entry(asked.info).or_default();
                *times += 1;
                if *times > 2 {
                    continue;
                }
                self.heard.push(format!("> {}", asked.text));
                self.d.choose(&self.esm, &mut self.m, &self.vfs);
                self.listen();
                if done(self) {
                    self.d.current = None;
                    self.m.set_talking(0);
                    return true;
                }
                if std::env::var("RECIT").is_ok() {
                    println!("    {} | {:?}", self.d.current.as_ref().map_or("fin".into(), |c| format!("{} choix", c.choices.len())), self.heard.iter().rev().take(4).rev().collect::<Vec<_>>());
                }
                if self.d.current.is_none() && ended.is_none() {
                    ended = Some(self.m.snapshot());
                }
                if self.d.current.is_some() {
                    open.push_back((self.m.snapshot(), self.d.snapshot(), self.heard.clone()));
                }
            }
        }
        self.tried = tried.keys().copied().collect();
        if std::env::var("RECIT").is_ok() {
            println!("  !! {name} : {} réponses essayées, sans suite. Au début : {:?}", tried.len(), start.1.iter().take(4).collect::<Vec<_>>());
        }
        // Rien n'est venu : la conversation s'est tout de même tenue, et la suivante partira de là.
        self.m.rewind(ended.unwrap_or(start.0));
        self.d.current = None;
        self.m.set_talking(0);
        false
    }

    /// Tient une conversation précise : à chaque menu, la réponse qui contient le morceau suivant.
    fn answer_with(&mut self, name: &str, words: &[&str]) {
        self.go(name);
        let (who, player) = (self.id(name), self.m.player_form());
        self.heard.clear();
        self.d.current = None;
        self.d.converse(who, player, 0, &self.esm, &mut self.m, &self.vfs);
        self.listen();
        self.answers(name, words);
    }

    /// Répond à la conversation ouverte, puis la quitte.
    fn answers(&mut self, name: &str, words: &[&str]) {
        for word in words {
            let offered: Vec<String> = self.d.current.iter().flat_map(|c| &c.choices).map(|c| c.text.clone()).collect();
            let Some(choice) = offered.iter().position(|text| text.contains(word)) else {
                println!("NON {name} : « {word} » n'est pas proposé parmi {offered:#?}, après {:?}", self.heard.last());
                self.missed += 1;
                break;
            };
            self.d.hover(choice);
            self.d.choose(&self.esm, &mut self.m, &self.vfs);
            self.listen();
        }
        self.d.current = None;
        self.m.set_talking(0);
        self.wait(2.0);
    }

    fn enter(&mut self, machine: &super::script::MachineSave, talk: &super::dialogue::DialogueSave) {
        self.m.rewind(machine.clone());
        self.m.drain_effects();
        self.d.restore(talk.clone(), &self.esm, &mut self.m, &self.vfs);
    }

    /// Va parler à quelqu'un pour faire avancer une quête, et dit ce qui manque si rien ne vient.
    fn until(&mut self, who: &str, quest: &str, stage: i32) {
        self.go(who);
        let reached = self.stage(quest) >= stage || (0..4).any(|_| self.talk(who, |r| r.stage(quest) >= stage));
        self.wait(2.0);
        println!("{} {who} -> {quest} {stage} (étape {})", if reached { "ok " } else { "NON" }, self.stage(quest));
        if !reached {
            self.missed += 1;
            self.why(who, &format!("setstage {quest} {stage}"));
        }
    }

    /// Parle jusqu'à ce qu'un objet, une variable ou autre chose soit là.
    fn hear(&mut self, who: &str, what: &str, done: impl Fn(&mut Robot) -> bool) {
        self.go(who);
        let reached = done(self) || (0..4).any(|_| self.talk(who, &done));
        self.wait(2.0);
        println!("{} {who} -> {what}", if reached { "ok " } else { "NON" });
        if !reached {
            self.missed += 1;
            self.why(who, what);
        }
    }

    /// Les répliques dont le code contient `order`, et les conditions qui les retiennent.
    fn why(&mut self, who: &str, order: &str) {
        let squeeze = |code: &str| code.to_lowercase().replace(';', " ; ").split_whitespace().collect::<Vec<_>>().join(" ");
        let (who, player, order) = (self.id(who), self.m.player_form(), squeeze(order));
        let name = |r: &Robot, form: u32| r.esm.forms_by_name.iter().find(|&(_, &f)| f == form).map_or(format!("{form:x}"), |(n, _)| n.clone());
        let mut found: Vec<u32> = self.esm.infos.iter()
            .filter(|(_, i)| [&i.begin, &i.end].iter().any(|code| (squeeze(code) + " ").contains(&format!("{order} "))))
            .map(|(&id, _)| id).collect();
        found.sort();
        found.truncate(8);
        // Et celles qui y mènent, de proche en proche, tant qu'elles n'ont pas été dites.
        let mut line = 0;
        while line < found.len() && found.len() < 24 {
            let id = found[line];
            line += 1;
            if self.tried.contains(&id) {
                continue;
            }
            let topic = self.esm.infos[&id].topic;
            let before: Vec<u32> = self.esm.infos.iter().filter(|(b, i)| (i.choices.contains(&topic) || i.adds.contains(&topic)) && !found.contains(b)).map(|(&b, _)| b).collect();
            found.extend(before);
        }
        for id in found {
            let info = self.esm.infos[&id].clone();
            let topic = self.esm.topics.get(&info.topic).map_or("", |t| t.text.as_str());
            println!("     {id:08x} « {} » sujet {} quête {} ({}{})", if info.prompt.is_empty() { topic } else { &info.prompt },
                name(self, info.topic), name(self, info.quest), if self.m.quest_running(info.quest) { "en cours" } else { "ARRÊTÉE" }, if self.tried.contains(&id) { ", dite" } else { "" });
            for c in &info.conditions {
                let (value, held) = self.m.weigh(c, who, player);
                if !held {
                    println!("        manque : n°{} {} {} vaut {value:?}, voulu {:?} {:?}{} sur {:?}", c.function, name(self, c.params[0]), name(self, c.params[1]), c.compare, c.operand, if c.or { " (ou)" } else { "" }, c.run_on);
                }
            }
        }
    }

    /// Toutes les réponses qu'une réplique nomme, offertes ou non, et ce qui retient les autres.
    #[allow(dead_code)]
    fn replies(&mut self, who: &str, words: &str) {
        let (who, player) = (self.id(who), self.m.player_form());
        let lines: Vec<u32> = self.esm.infos.iter().filter(|(_, i)| i.responses.iter().any(|r| r.text.contains(words))).map(|(&id, _)| id).collect();
        for id in lines {
            let info = self.esm.infos[&id].clone();
            println!("     {id:08x} drapeaux {:x}, {} réponses, fin : {}", info.flags, info.choices.len(), info.end.replace('\n', " / "));
            for topic in &info.choices {
                let Some(topic) = self.esm.topics.get(topic).cloned() else { continue };
                for id in topic.infos {
                    let Some(reply) = self.esm.infos.get(&id).cloned() else { continue };
                    let missing: Vec<String> = reply.conditions.iter().filter_map(|c| {
                        let (value, held) = self.m.weigh(c, who, player);
                        (!held).then(|| format!("n°{} {:x} {:x} vaut {value:?}, voulu {:?} {:?}", c.function, c.params[0], c.params[1], c.compare, c.operand))
                    }).collect();
                    println!("        {id:08x} « {} » {} dite {} {missing:?}", topic.text, reply.prompt, self.m.said(id));
                }
            }
        }
    }

    fn run(&mut self, line: &str) {
        self.m.run_line(&self.esm, line).unwrap_or_else(|e| panic!("{line} : {e}"));
        self.settle();
        self.wait(1.0);
    }

    fn has(&self, item: &str) -> bool {
        self.m.player().inventory.get(&self.id(item)).is_some_and(|&n| n > 0)
    }

    /// La référence d'un nom, ou la première posée de l'objet qu'il désigne.
    fn placed(&self, name: &str) -> u32 {
        let base = self.id(name);
        let inside = self.esm.interiors.values().flat_map(|c| &c.references);
        self.esm.references.iter().chain(inside).find(|r| r.base_id == base || r.form_id == base).map_or(base, |r| r.form_id)
    }

    /// Entre dans un volume, qu'on nomme par son objet : peu d'entre eux ont un nom à eux.
    fn enters(&mut self, name: &str) {
        let (form, player) = (self.placed(name), self.m.player_form());
        self.m.fire(form, &Event::OnTriggerEnter, player);
        self.wait(2.0);
    }

    /// Reste dans un volume : son script tourne à chaque image.
    fn stays(&mut self, name: &str, seconds: f32) {
        let (form, player) = (self.placed(name), self.m.player_form());
        for _ in 0..(seconds * 5.0) as usize {
            self.m.fire(form, &Event::OnTrigger, player);
            self.wait(0.2);
        }
    }

    /// Se sert d'une chose, et presse le bouton `answer` si elle pose une question.
    fn uses(&mut self, name: &str, answer: usize) {
        let (form, player) = (self.placed(name), self.m.player_form());
        if let Some(at) = self.m.whereabouts(form) {
            (self.here, self.at) = (at.place, at.position);
            // Le monteur la dirait présente à qui se tient devant : son script tourne.
            self.m.follow(vec![(form, at.position)]);
        }
        self.wait(1.0);
        self.answer = answer;
        self.m.activate(form, player);
        self.wait(1.0);
        self.listen();
        self.wait(2.0);
        self.answer = 0;
    }

    fn finished(&self, quest: &str, objective: u32) -> bool {
        self.m.quests().get(&self.id(quest)).is_some_and(|q| q.objectives_completed.contains(&(objective as _)))
    }

    fn shown(&self, quest: &str, objective: u32) -> bool {
        self.m.quests().get(&self.id(quest)).is_some_and(|q| q.objectives_displayed.contains(&(objective as _)))
    }

    fn global(&self, name: &str) -> f32 {
        self.m.snapshot().globals.get(&name.to_lowercase()).copied().unwrap_or(-1.0)
    }
}

/// Un joueur au sommet de ses moyens : le robot cherche un chemin, pas une difficulté.
fn capable() -> Robot {
    let mut r = Robot::new();
    for value in ["barter", "science", "speech", "medicine", "repair", "explosives", "lockpick", "sneak", "guns", "survival", "energyweapons", "unarmed", "meleeweapons"] {
        r.run(&format!("player.setav {value} 100"));
    }
    for value in ["strength", "perception", "endurance", "charisma", "intelligence", "agility", "luck"] {
        r.run(&format!("player.setav {value} 10"));
    }
    r.run("player.additem caps001 20000");
    r
}

/// De Novac à la mort de Benny, le Jeton en poche et l'invitation de César reçue.
fn with_the_chip() -> Robot {
    let mut r = capable();
    r.run("setstage vmq01 10");
    r.until("mannyvargasref", "vms01", 10);
    let note = r.id("vmq01jessupnote");
    r.m.learn_note(note);
    r.wait(2.0);
    r.hear("lucky38mrhouseref", "le contrat", |r| r.heard.iter().any(|line| line.contains("Jeton de platine")));
    r.until("vmqtopsswankref", "vmqtops", 15);
    let benny = r.id("bennyref");
    r.m.slay(benny);
    r.wait(2.0);
    r.run("player.additem vplatinumchip 1");
    r.hear("vvulpesincultastripref", "vmq02 1", |r| r.stage("vmq02") >= 1);
    r
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_caesar_sees_his_bunker_fall_and_house_after_it() {
    let mut r = with_the_chip();
    r.enters("fortarrivaltrigger");
    r.until("fortcaesarref", "vmq02", 5);
    // Les trois régulateurs, à l'explosif : le bunker s'effondre avec son armée.
    for regulator in ["svpowerregulator01ref", "svpowerregulator02ref", "svpowerregulator03ref"] {
        r.go(regulator);
        let form = r.id(regulator);
        r.m.damage_object(form, 5000.0);
        r.wait(3.0);
    }
    r.wait(10.0);
    println!("bunker : {}, VMQ02 {}", r.global("vstoryeventsecuritronsfort"), r.stage("vmq02"));
    r.until("fortcaesarref", "vmq02", 10);
    let house = r.id("nvcrmrhouse01ref");
    r.m.slay(house);
    r.wait(3.0);
    r.until("fortcaesarref", "vmq02", 20);
    assert_eq!(r.missed, 0);
}

/// Le diaporama de la fin, de la première phrase du narrateur au retour au menu.
fn epilogue(r: &mut Robot) -> Vec<String> {
    r.d.current = None;
    r.enters("endingtrigger");
    let mut told: Vec<String> = Vec::new();
    for _ in 0..3000 {
        r.wait(0.4);
        if let Some((_, text)) = r.d.subtitle()
            && told.last().is_none_or(|last| last != text)
        {
            told.push(text.to_string());
        }
        if r.over {
            break;
        }
    }
    told
}

/// Suit un trajet écrit, une ligne par geste. Ce qui n'est pas un geste du robot est un ordre de script.
fn follow(r: &mut Robot, route: &str) {
    for line in route.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |i: usize| words.get(i).and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
        match words[0] {
            "étape" => r.until(words[1], words[2], number(3) as i32),
            "objectif" => r.hear(words[1], &format!("setobjectivecompleted {} {} 1", words[2], words[3]), |r| r.finished(words[2], number(3) as u32)),
            "affiche" => r.hear(words[1], &format!("setobjectivedisplayed {} {} 1", words[2], words[3]), |r| r.shown(words[2], number(3) as u32)),
            "apprend" => r.hear(words[1], &format!("set {} to {}", words[2], words[3]), |r| r.global(words[2]) == number(3)),
            // La variable numéro n du script d'une quête, que presque toutes les répliques consultent.
            "variable" => {
                let (quest, value) = (r.id(words[2]), number(4));
                let test = Condition { compare: Compare::Equal, or: false, operand: Operand::Number(value), function: 79, params: [quest, number(3) as u32], run_on: RunOn::Subject };
                r.hear(words[1], &format!("set {} to {value}", words[2]), |r| {
                    let player = r.m.player_form();
                    r.m.weigh(&test, player, player).1
                });
            }
            "dialogue" => {
                let said = line.split_once(':').map_or("", |(_, said)| said);
                r.answer_with(words[1].trim_end_matches(':'), &said.split('/').map(str::trim).collect::<Vec<_>>());
            }
            "va" => r.go(words[1]),
            "entre" => r.enters(words[1]),
            "reste" => r.stays(words[1], number(2)),
            // Un personnage aborde le joueur sur un sujet précis, comme le font ses paquets de dialogue.
            "aborde" => {
                let (who, replies) = line.trim_start_matches("aborde").split_once(':').unwrap_or((line.trim_start_matches("aborde"), ""));
                let who: Vec<&str> = who.split_whitespace().collect();
                r.go(who[0]);
                r.d.current = None;
                r.run(&format!("{}.startconversation player {}", who[0], who[1]));
                r.listen();
                r.answers(who[0], &replies.split('/').map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>());
            }
            // Le bouton que presse le joueur aux messages qui s'ouvrent d'eux-mêmes.
            "répond" => r.answer = number(1) as usize,
            "lit" => {
                let known = r.m.quest_variables(r.id(words[1])).into_iter().filter(|v| v.1 != 0.0);
                println!("   {} : {:?}", words[1], known.map(|(name, value)| format!("{name} {value}")).collect::<Vec<_>>());
            }
            "utilise" => r.uses(words[1], number(2) as usize),
            "attend" => r.wait(number(1)),
            "tue" => {
                let who = r.id(words[1]);
                r.m.slay(who);
                r.wait(3.0);
            }
            "voit" => {
                for name in &words[1..] {
                    let form = r.id(name);
                    match r.m.quests().get(&form).cloned() {
                        Some(q) => println!("   {name} : étape {}, objectifs {:?}, remplis {:?}", q.stage, q.objectives_displayed, q.objectives_completed),
                        None => println!("   {name} : {}, {:?}", r.global(name), r.m.whereabouts(form)),
                    }
                }
            }
            "fin" => {
                let told = epilogue(r);
                println!("fin : {} répliques, retour au menu {}, en {:x}", told.len(), r.over, r.here);
                for line in told {
                    println!("   {line}");
                }
            }
            _ => r.run(line),
        }
    }
}

/// Une voie de l'histoire principale, du Jeton de platine au retour au menu.
///
/// Les ralliements des tribus et la visite de Kimball sont tenus pour faits : ce sont des quêtes à part.
fn sees_the_end(route: &str, state: f32) {
    let mut r = with_the_chip();
    follow(&mut r, route);
    assert_eq!((r.missed, r.global("vstorystate")), (0, state));
    let told = epilogue(&mut r);
    assert!(r.over && told.len() > 15, "{told:#?}");
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_the_republic_holds_the_dam() {
    sees_the_end(include_str!("story/ncr.txt"), 61.0);
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_the_legion_takes_the_dam() {
    sees_the_end(include_str!("story/caesar.txt"), 62.0);
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_mr_house_keeps_his_city() {
    sees_the_end(include_str!("story/house.txt"), 63.0);
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_yes_man_makes_vegas_free() {
    sees_the_end(include_str!("story/yes_man.txt"), 65.0);
}

/// Un trajet à l'essai, lu dans le fichier que nomme `TRAJET`, sans rien recompiler.
#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_a_written_route() {
    let Ok(route) = std::env::var("TRAJET").map(|path| std::fs::read_to_string(path).unwrap()) else { return };
    let mut r = if route.starts_with("# jeton") { with_the_chip() } else { capable() };
    follow(&mut r, &route);
    println!("manqués : {}", r.missed);
}
