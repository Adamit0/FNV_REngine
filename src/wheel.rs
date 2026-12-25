//! Donner un ordre à un compagnon : ouvrir la roue, y choisir, et faire ce qu'elle dit.

use winit::keyboard::KeyCode;

use crate::App;
use crate::game::container::Exchange;
use crate::game::script::Taken;
use crate::game::wheel::{EXIT, ORDERS, Order, Slice, Wheel};

impl App {
    /// E sur un compagnon. Rend `false` si ce n'en est pas un, ou s'il n'entend aucun ordre : les alliés
    /// d'une quête se laissent seulement parler.
    pub(crate) fn open_wheel(&mut self, who: u32) -> bool {
        let machine = &self.scene.machine;
        if !machine.is_teammate(who) || !machine.can_act(who) || self.talk_menu_open() || !self.menu.has_wheel() {
            return false;
        }
        if !self.residents().iter().any(|&(r, _)| r == who) {
            return false;
        }
        let contents = self.scene.contents.clone();
        let hurt = self.scene.machine.health_fraction(who) < 1.0;
        let stimpaks = self.stimpaks();
        let slices = ORDERS.map(|order| {
            let machine = &mut self.scene.machine;
            let second = match order {
                Order::Aggression => !machine.is_aggressive(who),
                Order::Wait => machine.local(who, "Waiting") == 0.0,
                Order::Distance => machine.local(who, "IsFollowingLong") == 0.0,
                Order::Weapon => machine.local(who, "CombatStyleMelee") != 0.0,
                _ => false,
            };
            let open = match order {
                Order::Stimpak => hurt && stimpaks > 0,
                Order::Talk | Order::BackUp => true,
                _ => order.topic(second).is_some_and(|topic| {
                    self.dialogue.as_ref().is_some_and(|d| d.answers(topic, who, &contents, machine))
                }),
            };
            Slice { open, second }
        });
        if !slices.iter().zip(ORDERS).any(|(slice, order)| slice.open && order.topic(slice.second).is_some()) {
            return false;
        }
        let name = contents.names.get(&self.scene.machine.base_of(who)).cloned().unwrap_or_default();
        self.menu.wheel = Some(Wheel::new(who, name, stimpaks, slices));
        self.menu.clear_talk_hits();
        self.pressed.clear();
        self.let_go();
        self.set_mouse_capture(false);
        self.audio.play_interface("uimenuok");
        true
    }

    fn stimpaks(&self) -> i32 {
        let item = self.scene.contents.forms_by_name.get("stimpak").copied().unwrap_or(0);
        self.scene.machine.player().inventory.get(&item).copied().unwrap_or(0)
    }

    pub(crate) fn wheel_key(&mut self, code: KeyCode) -> bool {
        let Some(wheel) = self.menu.wheel.as_mut() else { return false };
        match code {
            KeyCode::ArrowRight | KeyCode::ArrowDown | KeyCode::KeyD | KeyCode::KeyS => wheel.turn(1),
            KeyCode::ArrowLeft | KeyCode::ArrowUp | KeyCode::KeyA | KeyCode::KeyW => wheel.turn(-1),
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => self.wheel_order(),
            KeyCode::KeyE | KeyCode::Escape | KeyCode::Tab | KeyCode::Backspace => self.close_wheel(),
            KeyCode::F2 => self.screenshot(),
            _ => {}
        }
        true
    }

    pub(crate) fn wheel_hover(&mut self) -> bool {
        let cursor = self.cursor;
        let Some(wheel) = self.menu.wheel.as_mut() else { return false };
        let before = wheel.order();
        wheel.point(cursor);
        if wheel.order().is_some() && wheel.order() != before {
            self.audio.play_interface("uimenufocus");
        }
        true
    }

    pub(crate) fn wheel_click(&mut self) -> bool {
        if !self.wheel_hover() {
            return false;
        }
        match self.menu.talk_at(self.cursor) {
            Some(EXIT) => self.close_wheel(),
            _ => self.wheel_order(),
        }
        true
    }

    fn close_wheel(&mut self) {
        self.menu.wheel = None;
        self.menu.clear_talk_hits();
        self.audio.play_interface("uimenucancel");
        self.set_mouse_capture(true);
    }

    fn wheel_order(&mut self) {
        let Some(wheel) = self.menu.wheel.take_if(|wheel| wheel.order().is_some()) else { return };
        let Some((order, second)) = wheel.order() else { return };
        println!("[Compagnie] {} : {order:?}{}.", wheel.name, if second { " (second)" } else { "" });
        self.menu.clear_talk_hits();
        self.audio.play_interface("uimenuok");
        self.set_mouse_capture(true);
        let player = self.scene.machine.player_form();
        match order {
            Order::Talk => _ = self.talk_to(wheel.who),
            Order::BackUp => self.back_up(wheel.who),
            Order::Stimpak => self.nurse(wheel.who),
            _ => {
                if let (Some(topic), Some(dialogue)) = (order.topic(second), self.dialogue.as_mut()) {
                    dialogue.say(wheel.who, topic, player);
                }
            }
        }
    }

    fn nurse(&mut self, who: u32) {
        let Some(item) = self.scene.contents.forms_by_name.get("stimpak").copied() else { return };
        if let Some(Taken::Done { sound }) = self.scene.machine.nurse(who, item)
            && let Some(&(_, at)) = self.residents().iter().find(|(r, _)| *r == who)
        {
            self.audio.play_at(sound, at);
        }
    }

    /// `OpenTeammateContainer` : on échange avec quelqu'un de bien vivant. Le jeu ouvre l'écran par-dessus la
    /// conversation, et l'on y revient en le fermant.
    pub(crate) fn trade_with(&mut self, who: u32) {
        if self.menu.exchange.is_some() || self.menu.barter.is_some() || self.scene.machine.is_dead(who) {
            return;
        }
        let base = self.scene.machine.base_of(who);
        let contents = self.scene.contents.clone();
        let name = contents.names.get(&base).cloned().unwrap_or_default();
        let stock = contents.resolved_actor(base).map(|actor| actor.stock).unwrap_or_default();
        let mut exchange = Exchange::new(who, name, stock, None);
        exchange.limit = Some(self.scene.machine.burden(who));
        self.show_exchange(exchange);
    }
}
