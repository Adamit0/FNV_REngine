//! Vérifier la navigation en mémoire, puis les cibles du XML installé à la demande.

use super::*;
use crate::game::tile::Library;
use crate::render::ui::DrawList;

#[test]
fn audio_screen_is_modal_and_keeps_the_installations_defaults() {
    let mut state = Options::default();
    state.volumes.defaults.music = 0.73;
    state.input(Input::Open);
    state.input(Input::Adjust(-1));
    assert_eq!(state.volumes.current.master, 1.0);
    state.input(Input::Select);
    state.input(Input::Move(-1));
    state.input(Input::Adjust(-50));
    assert_eq!(state.volumes.current.footsteps, 0.0);
    state.input(Input::Move(1));
    state.input(Input::Adjust(-1));
    assert_eq!(state.volumes.current.master, 0.95);
    state.input(Input::Defaults);
    assert_eq!(state.volumes.current.music, 0.73);
    assert_eq!(state.volumes.current, state.volumes.defaults);
    state.input(Input::Back);
    assert!(state.active() && !state.editing());
    state.input(Input::Back);
    assert!(!state.active());
}

#[test]
fn xml_options_use_the_drawn_targets_for_arrows_and_dragging() {
    let mut library = Library::default();
    library.add_file(
        "menus\\test.xml",
        br#"<menu name="Test">
        <rect name="settings_container"/>
        <rect name="options_container"><height>200</height></rect>
        <hotrect name="main_back_button"/>
        <hotrect name="main_defaults_button"/>
        <template name="lb_item_template"><hotrect name="category"/></template>
        <template name="lb_meter_template">
            <hotrect name="row">
                <locus>&true;</locus><target>&true;</target><width>300</width>
                <y><copy src="me()" trait="_y"/></y>
                <hotrect name="lb_meter_hotrect">
                    <target>&true;</target><depth>1</depth><x>50</x><width>200</width><height>25</height>
                </hotrect>
                <image name="lb_meter_right">
                    <target>&true;</target><depth>2</depth><x>260</x><width>20</width><height>25</height>
                </image>
            </hotrect>
        </template>
    </menu>"#,
    );
    let mut tiles = Tiles::new(library);
    let root = tiles.load_menu("test.xml").unwrap();
    let mut panel = Panel::build(&mut tiles, root, &EsmContents::default()).unwrap();
    let mut state = Options::default();
    state.input(Input::Open);
    state.input(Input::Select);
    panel.update(&mut tiles, root, &state);
    let hot = tiles.draw(root, &mut DrawList::default(), &Default::default(), Default::default());
    panel.targets(&hot, &mut state);

    // Sur la deuxième ligne, la flèche et la jauge passent devant la ligne.
    assert_eq!(state.click([270.0, 42.0]), Some(Input::Adjust(1)));
    assert_eq!(state.selected, 1);
    assert_eq!(state.click([150.0, 42.0]), Some(Input::Set(1, 10)));
    assert_eq!(state.hover([-30.0, 100.0]), Some(Input::Set(1, 0)));
    assert_eq!(state.hover([310.0, 125.0]), Some(Input::Set(1, 20)));
    state.release();
    assert_eq!(state.hover([60.0, 40.0]), None);
    state.click([150.0, 42.0]);
    state.input(Input::Back);
    assert_eq!(state.hover([270.0, 42.0]), None);
    assert_eq!(state.click([270.0, 42.0]), None);
}

/// Les polices et les traductions peuvent changer l'emprise des boutons.
/// Le menu reste en mémoire pendant tout le test, sans écrire dans le profil.
#[test]
#[ignore = "lit le dossier Data de l'installation (FNV_DATA ou chemin par défaut)"]
fn installed_audio_menu() {
    use crate::formats::esm;
    use crate::game::menu::{Character, Interface, Menu, Palette, Screen, SystemColors};
    use crate::vfs::VirtualFileSystem;

    let data = std::env::var_os("FNV_DATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::Options::default().data_path);
    let vfs = std::sync::Arc::new(VirtualFileSystem::mount(data).unwrap());
    let settings = crate::render::world::game_settings(&vfs);
    let esm = esm::load_groups(&vfs.data_path().join(crate::DEFAULT_ESM), Some(esm::INTERFACE_GROUPS)).unwrap();
    let library = Library::load(vfs, &settings, esm.texts.clone());
    let mut menu = Menu::new(Palette::from_settings(&settings));
    menu.attach(Interface::new(Tiles::new(library), SystemColors::from_settings(&settings), &esm));
    assert!(menu.has_options());
    let character = Character::new(&esm);
    for screen in [Screen::Main, Screen::Pause] {
        menu.go_to(screen);
        menu.options.input(Input::Open);
        menu.options.input(Input::Select);
        for size in [(1024, 768), (1920, 1080), (3440, 1440)] {
            menu.draw(&mut DrawList::default(), size, &esm, &character, None, &Default::default());
            let target = |wanted| menu.options.hot.iter().find(|(_, h)| *h == wanted).unwrap().0;
            assert!(target(Hit::Defaults).bottom() <= target(Hit::Back).y + 1.0);
            for i in 0..Volume::ALL.len() {
                let bar = target(Hit::Gauge(i));
                assert!(bar.width > 0.0 && bar.height > 0.0);
                let center = [bar.x + bar.width / 2.0, bar.y + bar.height / 2.0];
                assert!(matches!(menu.options.hit(center), Some((_, Hit::Gauge(k))) if k == i));
            }
        }
    }
}
