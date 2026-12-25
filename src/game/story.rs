//! Un joueur de papier qui suit la quête principale : il parle, attend, entre et active, sans corps ni
//! image, sur les vraies données. Là où il s'arrête, un vrai joueur s'arrêterait aussi.
//!
//! Une conversation s'explore en entier : le robot essaie chaque réponse jusqu'à ce que l'histoire avance.
//! Il ne juge donc pas si le chemin est bon, seulement s'il existe.

use std::collections::{HashMap, VecDeque};

use super::dialogue::Dialogue;
use super::script::{Effect, Event, Frame, Machine};
use crate::formats::esm::EsmContents;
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
        Self { esm, vfs, m, d, here: 0, at: [0.0; 3], days: 1.0, heard: Vec::new(), tried: Default::default(), missed: 0, answer: 0 }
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
    fn talk(&mut self, name: &str, done: impl Fn(&Robot) -> bool) -> bool {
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
    fn hear(&mut self, who: &str, what: &str, done: impl Fn(&Robot) -> bool) {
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

    /// Entre dans un volume, qu'on nomme par son objet : peu d'entre eux ont un nom à eux.
    fn enters(&mut self, name: &str) {
        let (base, player) = (self.id(name), self.m.player_form());
        let inside = self.esm.interiors.values().flat_map(|c| &c.references);
        let form = self.esm.references.iter().chain(inside).find(|r| r.base_id == base || r.form_id == base).unwrap_or_else(|| panic!("{name} n'est posé nulle part")).form_id;
        self.m.fire(form, &Event::OnTriggerEnter, player);
        self.wait(2.0);
    }

    /// Se sert d'une chose, et presse le bouton `answer` si elle pose une question.
    fn uses(&mut self, name: &str, answer: usize) {
        self.go(name);
        let (form, player) = (self.id(name), self.m.player_form());
        self.answer = answer;
        self.m.activate(form, player);
        self.wait(3.0);
        self.answer = 0;
    }

    fn finished(&self, quest: &str, objective: u32) -> bool {
        self.m.quests().get(&self.id(quest)).is_some_and(|q| q.objectives_completed.contains(&(objective as _)))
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
fn installed_mr_house_takes_the_chip_and_an_ally() {
    let mut r = with_the_chip();
    r.hear("lucky38mrhouseref", "le Jeton remis", |r| r.global("vstoryeventchipturnedin") == 1.0 && r.stage("vmqhouse1") >= 25);
    // La démonstration du sous-sol, une minute de discours et de tirs.
    r.go("upgradesecuritronsobjectref");
    r.enters("upgradesecuritrontrigger");
    r.wait(240.0);
    println!("les Securitrons du Lucky 38 : {}, là où l'on se retrouve : {:x}", r.global("vstoryeventsecuritronsupgraded"), r.here);
    r.until("lucky38mrhouseref", "vmqhouse1", 100);
    r.enters("fortarrivaltrigger");
    r.until("fortcaesarref", "vmq02", 3);
    r.until("fortcaesarref", "vmq02", 5);
    r.uses("svmainconsoleref", 1);
    println!("les Securitrons du Fort : {}, VMQ02 {}", r.global("vstoryeventsecuritronsfort"), r.stage("vmq02"));
    r.until("lucky38mrhouseref", "vmqhouse2", 100);
    assert_eq!(r.missed, 0);
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_yes_man_unfolds_bennys_plan() {
    let mut r = with_the_chip();
    r.hear("vmqtopsyesmanref", "le plan de Benny", |r| r.m.quests()[&r.id("vmqyesman01")].objectives_displayed.len() > 0);
    let house = r.id("nvcrmrhouse01ref");
    r.m.slay(house);
    r.wait(3.0);
    println!("M. House hors jeu : {}", r.global("vstoryeventmrhouseneutralized"));
    r.hear("vmqtopsyesmanref", "SetObjectiveCompleted VMQYesMan01 50 1", |r| r.finished("vmqyesman01", 50));
    assert_eq!(r.missed, 0);
}

#[test]
#[ignore = "nécessite les données Steam de Fallout New Vegas"]
fn installed_ambassador_crocker_sends_you_to_the_boomers_then_the_king() {
    let mut r = with_the_chip();
    r.enters("vms23starttrigtopsref");
    r.until("vambassadorcrockerref", "vms23", 10);
    // Les Boomers se rallient à Nellis, une histoire à part entière.
    r.run("setstage vms15 110");
    r.run("set vstoryeventboomers to 1");
    r.until("vambassadorcrockerref", "vms23", 100);
    r.until("vambassadorcrockerref", "vms29", 10);
    assert_eq!(r.missed, 0);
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
