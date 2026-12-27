//! Le chargement de la zone, à côté de la fenêtre.
//!
//! Lire le plugin, les maillages et les textures prend de 10 à 12 s. Fait d'un bloc dans la
//! boucle d'événements, il laissait la fenêtre muette tout ce temps : passé 5 s sans réponse,
//! Windows la voile et ajoute « (ne répond pas) » à son titre, même si la roulette tourne.
//! Le renderer part donc sur un autre fil avec la scène à construire, et la boucle continue de
//! recevoir ses messages. Elle garde de quoi redessiner l'écran d'attente, et rien d'autre.

use crate::game::hud::HudState;
use crate::game::player::Player;
use crate::render::{self, LoadingScreen, Renderer};
use crate::{App, Scene, install_scene};
use std::thread::JoinHandle;
use std::time::Duration;

/// L'attente entre deux images de la roulette. Plus vite prendrait du temps au chargement.
pub(crate) const FRAME: Duration = Duration::from_micros(16_667);

type World = (Player, Scene);

pub(crate) struct Loading {
    worker: JoinHandle<(Renderer, World)>,
    screen: LoadingScreen,
    size: Option<winit::dpi::PhysicalSize<u32>>,
}

impl App {
    /// Confie le monde à son fil. La suite vient de [`App::loaded`], à une image prochaine.
    pub(crate) fn begin_loading(&mut self) {
        let Some((mut renderer, vfs, level)) = self.prepare_loading() else { return };
        let size = (renderer.size.width, renderer.size.height);
        self.menu.draw(&mut self.interface, size, &self.game_data, &self.character, None, &HudState::default());
        renderer.set_interface(&self.interface);
        let screen = renderer.loading_screen();
        let opts = self.opts.clone();
        let worker = std::thread::Builder::new()
            .name("chargement".into())
            .stack_size(render::LOADING_STACK)
            .spawn(move || {
                // La qualité des modèles est locale au fil qui prépare les lots.
                render::face::set_detail(level);
                let world = install_scene(&opts, &mut renderer, &vfs);
                (renderer, world)
            })
            .expect("création du fil de chargement");
        self.loading = Some(Loading { worker, screen, size: None });
    }

    /// Redessine l'attente. Rend vrai à l'image où le monde est prêt et installé.
    pub(crate) fn loaded(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) -> bool {
        let Some(loading) = &mut self.loading else { return false };
        if !loading.worker.is_finished() {
            loading.screen.present();
            return false;
        }
        let Some(Loading { worker, screen, size }) = self.loading.take() else { return false };
        println!("[Chargement] {} images de la roulette en {:.2?}.", screen.frames, screen.start.elapsed());
        let (mut renderer, world) = worker.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
        // Relâcher la dernière copie de la surface du côté de la fenêtre avant
        // de recréer la chaîne de présentation sur cette même fenêtre.
        let lost = screen.lost;
        let start = screen.start;
        drop(screen);
        if lost {
            let Some(window) = &self.window else {
                event_loop.exit();
                return false;
            };
            if let Err(e) = renderer.restore_surface(window.clone()) {
                eprintln!("[GPU] Surface perdue au chargement, restauration impossible : {e}");
                event_loop.exit();
                return false;
            }
        } else if let Some(size) = size {
            renderer.resize(size);
        }
        renderer.time_next_image("Chargement", start);
        self.renderer = Some(renderer);
        self.enter_world(world, true);
        true
    }

    pub(crate) fn resize_loading(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        if let Some(loading) = &mut self.loading {
            loading.screen.resize(size);
            loading.size = Some(size);
        }
    }
}
