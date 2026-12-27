use super::*;
use crate::render::ui::{Command, DrawList};

#[test]
#[ignore = "demande les données du jeu"]
fn installed_data_alone_has_menu_text() {
    use crate::vfs::VirtualFileSystem;
    let vfs = std::sync::Arc::new(VirtualFileSystem::mount(crate::vfs::installed_data()).unwrap());
    // Pas de Fallout_default.ini à côté de Data : passer volontairement une configuration vide.
    let library = Library::load(vfs, &crate::formats::ini::Ini::default(), Default::default());
    let font = library.font(1).expect("la police du menu doit venir de Data");
    assert!(font.measure("Continuer") > 0.0);
    // Tester la table directement, car `font(9)` se rabattrait sur la première.
    assert!(library.fonts.contains_key(&9));
}

/// Un jeu d'écrans en mémoire, sans archives : les fichiers sont donnés en clair.
fn tiles_with(files: &[(&str, &str)]) -> Tiles {
    let mut library = Library::default();
    for (path, source) in files {
        library.add_file(path, source.as_bytes());
    }
    library.add_string("sStatsXP", "PX");
    let mut tiles = Tiles::new(library);
    tiles.set_screen(ScreenInfo { width: 1280.0, height: 960.0, crop: [15.0, 15.0] });
    tiles
}

#[test]
fn expressions_follow_references_between_tiles() {
    let mut tiles = tiles_with(&[(
        "menus\\test.xml",
        r#"<menu name="TestMenu">
            <rect name="frame">
                <locus>&true;</locus>
                <width> <copy src="screen()" trait="width"/> <sub> 80 </sub> </width>
                <_buffer> <copy src="screen()" trait="cropx"/> <mult> 2 </mult> </_buffer>
                <rect name="box">
                    <width> 200 </width>
                    <x>
                        <copy src="parent()" trait="width"/>
                        <sub src="me()" trait="width"/>
                        <sub src="parent()" trait="_buffer"/>
                    </x>
                    <y> <copy src="sibling(other)" trait="height"/> <div> 2 </div> </y>
                </rect>
                <rect name="other"> <height> 64 </height> </rect>
            </rect>
        </menu>"#,
    )]);
    let menu = tiles.load_menu("test.xml").expect("menu chargé");
    assert_eq!(tiles.menu("testmenu"), Some(menu), "les noms de menus ignorent la casse");
    let frame = tiles.find(menu, "frame").unwrap();
    let boxed = tiles.find(menu, "box").unwrap();
    assert_eq!(tiles.num(frame, "width"), 1200.0);
    // 1200 - 200 - 2 x 15
    assert_eq!(tiles.num(boxed, "x"), 970.0);
    assert_eq!(tiles.num(boxed, "y"), 32.0);

    // Le code change l'écran : tout se recalcule.
    tiles.set_screen(ScreenInfo { width: 1706.0, height: 960.0, crop: [15.0, 15.0] });
    assert_eq!(tiles.num(boxed, "x"), 1706.0 - 80.0 - 200.0 - 30.0);
}

#[test]
fn booleans_conditions_and_dynamic_trait_names() {
    let mut tiles = tiles_with(&[(
        "menus\\test.xml",
        r#"<menu name="M">
            <user0> &false; </user0>
            <image name="i">
                <_brightness_1> 100 </_brightness_1>
                <_brightness_2> 200 </_brightness_2>
                <_brightness> 2 </_brightness>
                <brightness> <copy src="me()" trait="_brightness"/> <copy src="me()" trait="_brightness_"/> </brightness>
                <zoom> <copy> 100 </copy> <add> <copy> 33 </copy> <onlyif src="io()" trait="user0"/> </add> </zoom>
                <visible> <not src="io()" trait="user0"/> <and> <copy> 3 </copy> <gt> 2 </gt> </and> </visible>
                <string> &-sStatsXP; </string>
                <_label> <copy> &-sStatsXP; </copy> <add> : </add> </_label>
            </image>
        </menu>"#,
    )]);
    let menu = tiles.load_menu("test.xml").unwrap();
    let image = tiles.find(menu, "i").unwrap();
    assert_eq!(tiles.num(image, "brightness"), 200.0, "_brightness_ + 2 désigne _brightness_2");
    assert_eq!(tiles.num(image, "zoom"), 100.0, "onlyif faux : l'opérande ne s'ajoute pas");
    assert_eq!(tiles.num(image, "visible"), TRUE);
    assert_eq!(tiles.get(image, "string"), Value::Str("PX".into()), "les libellés viennent du plugin");
    assert_eq!(tiles.get(image, "_label"), Value::Str("PX:".into()));

    tiles.set(menu, "user0", true);
    assert_eq!(tiles.num(image, "zoom"), 133.0);
    assert_eq!(tiles.num(image, "visible"), FALSE);
}

/// Les traits écrits après une inclusion l'emportent sur ceux du gabarit inclus.
#[test]
fn included_prefabs_are_overridden_by_what_follows() {
    let mut tiles = tiles_with(&[
        ("menus\\prefabs\\box.xml", "<_fill> 40 </_fill><width> 10 </width><image name=\"line\"><width> <copy src=\"parent()\" trait=\"width\"/> </width></image>"),
        (
            "menus\\test.xml",
            r#"<menu name="M"><rect name="b"><include src="Box.xml"/><width> 300 </width></rect></menu>"#,
        ),
    ]);
    let menu = tiles.load_menu("test.xml").unwrap();
    let b = tiles.find(menu, "b").unwrap();
    let line = tiles.child(b, "line").expect("la tuile du gabarit est créée");
    assert_eq!(tiles.num(b, "_fill"), 40.0);
    assert_eq!(tiles.num(line, "width"), 300.0);
}

#[test]
fn templates_are_instantiated_by_the_code() {
    let mut tiles = tiles_with(&[(
        "menus\\test.xml",
        r#"<menu name="M">
            <_item_height> 48 </_item_height>
            <rect name="list"> <locus>&true;</locus> </rect>
            <template name="item">
                <hotrect name="row">
                    <height> <copy src="io()" trait="_item_height"/> </height>
                    <y> <copy src="me()" trait="listindex"/> <mul src="me()" trait="height"/> </y>
                </hotrect>
            </template>
        </menu>"#,
    )]);
    let menu = tiles.load_menu("test.xml").unwrap();
    let list = tiles.find(menu, "list").unwrap();
    assert!(tiles.find(menu, "row").is_none(), "un modèle n'est pas une tuile");
    let rows: Vec<TileId> = (0..3).map(|_| tiles.instantiate(list, "item").unwrap()).collect();
    for (index, &row) in rows.iter().enumerate() {
        tiles.set(row, "listindex", index);
    }
    assert_eq!(tiles.num(rows[2], "y"), 96.0);
    tiles.remove(rows[1]);
    assert_eq!(tiles.children(list), &[rows[0], rows[2]]);
}

/// Le `x` d'un texte justifié à droite est son bord droit.
#[test]
fn text_anchors_and_tints_follow_the_game_rules() {
    let mut tiles = tiles_with(&[(
        "menus\\test.xml",
        r#"<menu name="M">
            <rect name="branch">
                <systemcolor> &hudmain; </systemcolor>
                <image name="pic"> <filename> Interface\HUD\a.dds </filename> <width> 64 </width> <height> 32 </height> <x> 10 </x> <alpha> 0 </alpha> </image>
                <image name="strip"> <filename> strip.dds </filename> <width> 100 </width> <height> 64 </height> <zoom> 100 </zoom> </image>
            </rect>
        </menu>"#,
    )]);
    tiles.library.add_image_size("strip.dds", [1000.0, 64.0]);
    let menu = tiles.load_menu("test.xml").unwrap();
    let mut list = DrawList::default();
    tiles.draw(menu, &mut list, &SystemColors::default(), Placement::default());
    let images: Vec<&Command> = list.commands().collect();
    assert_eq!(images.len(), 2);
    let Command::Image { rect, path, color, .. } = images[0] else { panic!() };
    assert_eq!(path, "textures\\interface\\hud\\a.dds");
    assert_eq!(rect.x, 10.0);
    assert_eq!(color.a, 0.0, "la transparence de la tuile s'applique");
    assert_eq!(color.g, SystemColors::default().hud_main.g, "la teinte de la branche s'hérite");
    // La bande n'est pas écrasée dans la tuile : on en voit 100 pixels sur 1000.
    let Command::Image { rect, uv, .. } = images[1] else { panic!() };
    assert_eq!(rect.width, 100.0);
    assert!((uv[2] - 0.1).abs() < 1e-6);
}

#[test]
fn hidden_parents_hide_their_children() {
    let mut tiles = tiles_with(&[(
        "menus\\test.xml",
        r#"<menu name="M"><rect name="r"><visible>&false;</visible><image name="i"><filename>a.dds</filename><width>4</width><height>4</height></image></rect></menu>"#,
    )]);
    let menu = tiles.load_menu("test.xml").unwrap();
    let mut list = DrawList::default();
    tiles.draw(menu, &mut list, &SystemColors::default(), Placement::default());
    assert!(list.is_empty());
    let r = tiles.find(menu, "r").unwrap();
    tiles.set(r, "visible", true);
    tiles.draw(menu, &mut list, &SystemColors::default(), Placement::default());
    assert_eq!(list.commands().count(), 1);
}

/// Un trait qui dépend de lui-même ne fait pas boucler l'interpréteur.
#[test]
fn a_cycle_does_not_hang() {
    let mut tiles = tiles_with(&[(
        "menus\\test.xml",
        r#"<menu name="M"><rect name="r"><x><copy src="me()" trait="y"/></x><y><copy src="me()" trait="x"/><add>1</add></y></rect></menu>"#,
    )]);
    let menu = tiles.load_menu("test.xml").unwrap();
    let r = tiles.find(menu, "r").unwrap();
    assert!(tiles.num(r, "x").is_finite());
}

#[test]
fn pad_hints_follow_the_live_xml_without_changing_the_action_or_the_target() {
    let mut t = tiles_with(&[("test.xml", r#"<menu name="Test">
        <_local>Retour (K)</_local>
        <hotrect name="ok"><target>&true;</target><width>99</width><height>28</height>
            <string>&-sStatsXP;</string>
            <_PCButtonText><copy src="parent()" trait="_local"/></_PCButtonText>
            <rect name="echo"><string><copy src="parent()" trait="_PCButtonText"/></string></rect>
        </hotrect>
        <rect name="no"><_PCButtonText>E)</_PCButtonText></rect>
        <rect name="missing"/>
        <rect name="empty"><_PCButtonText> </_PCButtonText></rect>
    </menu>"#)]);
    let root = t.load_menu("test.xml").unwrap();
    let ok = t.button(root, "ok", Button::A).unwrap();
    let cancel = t.button(root, "no", Button::B).unwrap();
    let echo = t.find(root, "echo").unwrap();
    let blanks = ["missing", "empty"].map(|name| t.button(root, name, Button::X).unwrap());
    let original = blanks.map(|id| t.get(id, "_PCButtonText"));
    for (device, key, back) in [
        (None, "Retour (K)", "(E)"),
        (Some("Xbox"), "Retour (A)", "(B)"),
        (Some("DualSense"), "Retour (Croix)", "(Rond)"),
        (Some("Manette"), "Retour (K)", "(E)"),
    ] {
        t.button_hints(device);
        assert_eq!(t.get(echo, "string").text(), key);
        assert_eq!(t.get(cancel, "_PCButtonText").text(), back);
        assert_eq!(t.get(ok, "string").text(), "PX");
        assert_eq!(original, blanks.map(|id| t.get(id, "_PCButtonText")));
        let hot = t.draw(root, &mut DrawList::default(), &Default::default(), Placement::default());
        assert_eq!(hot.len(), 1);
        assert_eq!((hot[0].tile, hot[0].rect.width), (ok, 99.));
    }
    t.button_hints(Some("DualShock"));
    t.set(root, "_local", "Volver (L)");
    assert_eq!(t.get(echo, "string").text(), "Volver (Croix)");
    t.button_hints(None);
    assert_eq!(t.get(echo, "string").text(), "Volver (L)");
}

#[test]
fn shortcuts_drawn_alone_keep_both_parentheses_when_the_device_changes() {
    let mut t = tiles_with(&[
        ("inventory_menu.xml", r#"<menu name="inventory">
            <rect name="im_repairbutton"><_PCButtonText>&-sPCMenuHintR;</_PCButtonText></rect>
        </menu>"#),
        ("quantity_menu.xml", r#"<menu name="quantity">
            <rect name="qm_amountmeter"/><rect name="qm_decreasearrow"/><rect name="qm_increasearrow"/>
            <rect name="qm_okbutton"><_PCButtonText>&-sPCMenuHintA;</_PCButtonText></rect>
            <rect name="qm_cancelbutton"><_PCButtonText>&-sPCMenuHintE;</_PCButtonText></rect>
        </menu>"#),
    ]);
    crate::game::pipboy::PipboyScreens::build(&mut t).unwrap();
    crate::game::container::Quantity::build(&mut t).unwrap();
    let repair = t.find(t.menu("inventory").unwrap(), "im_repairbutton").unwrap();
    let ok = t.find(t.menu("quantity").unwrap(), "qm_okbutton").unwrap();
    let cancel = t.find(t.menu("quantity").unwrap(), "qm_cancelbutton").unwrap();
    for (device, expected) in [
        (None, ["(R)", "(A)", "(E)"]),
        (Some("Xbox"), ["(X)", "(A)", "(B)"]),
        (Some("DualSense"), ["(Carré)", "(Croix)", "(Rond)"]),
        (None, ["(R)", "(A)", "(E)"]),
    ] {
        t.button_hints(device);
        assert_eq!([repair, ok, cancel].map(|id| t.get(id, "_PCButtonText").text()), expected);
    }
}
