//! Le calque 2D : menus, écrans de chargement, Pip-Boy.
//!
//! Le moteur d'origine décrit ses écrans dans une centaine de fichiers `menus\*.xml`, écrits dans
//! un langage à traits où chaque valeur peut être une expression qui en interroge une autre
//! (`<copy src="screen()" trait="width"/>`, `<sub src="me()" trait="height"/>`). Interpréter ce
//! langage est un chantier à part entière ; ce module fait autre chose : il fournit le socle —
//! des rectangles, des images et du texte à l'écran — et va chercher dans les données du jeu tout
//! ce qui donne à l'interface son apparence, à savoir ses **polices**, ses **images** et ses
//! **couleurs**. Ce qui est réécrit ici, c'est la disposition, pas le contenu.
//!
//! La séparation avec `game::menu` est nette : celui-ci décide quoi afficher et produit une
//! [`DrawList`] — une liste de commandes sans le moindre type wgpu, donc testable sans GPU —, et
//! celui-là la transforme en triangles.

use std::collections::HashMap;
use std::sync::Arc;

use wgpu::util::DeviceExt;

use crate::formats::fnt::{self, BitmapFont};
use crate::formats::ini::Ini;
use crate::vfs::VirtualFileSystem;

use super::shaders::UiVertex;
use super::texture::{self, TextureManager};

/// Hauteur de l'espace virtuel dans lequel les menus se dessinent, en pixels.
///
/// C'est celui du jeu d'origine : ses fichiers d'interface placent tout dans un cadre de
/// 1280 x 960 — un `GMST` du plugin le rappelle noir sur blanc aux concepteurs d'écrans de
/// chargement — et ses polices sont dessinées pour cette taille. Travailler dans le même cadre
/// évite d'inventer une échelle, et rend la disposition indépendante de la résolution : seule la
/// largeur suit le format de l'écran, pour qu'un écran large montre plus de désert plutôt que des
/// menus étirés.
pub const CANVAS_HEIGHT: f32 = 960.0;

/// Dimensions du cadre virtuel pour une fenêtre donnée.
pub fn canvas_size(width: u32, height: u32) -> [f32; 2] {
    let aspect = width.max(1) as f32 / height.max(1) as f32;
    [CANVAS_HEIGHT * aspect, CANVAS_HEIGHT]
}

/// Convertit une position en pixels de fenêtre vers le cadre virtuel, pour pouvoir la comparer
/// aux rectangles que les menus ont dessinés.
pub fn to_canvas(position: (f64, f64), width: u32, height: u32) -> [f32; 2] {
    let canvas = canvas_size(width, height);
    [
        position.0 as f32 / width.max(1) as f32 * canvas[0],
        position.1 as f32 / height.max(1) as f32 * canvas[1],
    ]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn contains(&self, point: [f32; 2]) -> bool {
        point[0] >= self.x && point[0] < self.right() && point[1] >= self.y && point[1] < self.bottom()
    }

}

/// Une couleur d'interface, en sRGB — l'espace dans lequel le jeu déclare les siennes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Self { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 }
    }

    pub const BLACK: Color = Color::rgb8(0, 0, 0);
    pub const WHITE: Color = Color::rgb8(255, 255, 255);

    pub fn alpha(self, a: f32) -> Self {
        Self { a: a.clamp(0.0, 1.0), ..self }
    }

    /// La même teinte, assombrie. Sert aux éléments présents mais inactifs : le jeu ne grise pas
    /// ses entrées de menu, il les éteint.
    pub fn dim(self, factor: f32) -> Self {
        Self { r: self.r * factor, g: self.g * factor, b: self.b * factor, ..self }
    }

    /// Conversion vers l'espace linéaire, celui dans lequel le GPU mélange les fragments avant de
    /// réencoder la surface en sRGB. Sans elle, toutes les couleurs sortent trop claires.
    fn to_linear(self) -> [f32; 4] {
        fn channel(c: f32) -> f32 {
            if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        [channel(self.r), channel(self.g), channel(self.b), self.a]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Une police, désignée par son numéro dans la section `[Fonts]` du fichier de configuration —
/// la même numérotation que celle qu'emploient les écrans du jeu (`<font> 2 </font>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontId(pub usize);

impl FontId {
    /// `Fixedsys_Comp_uniform_width` : les petites lignes, celle de la console du jeu.
    pub const SMALL: FontId = FontId(5);
}

pub enum Command {
    Rect { rect: Rect, color: Color },
    /// Une image, ou la portion `uv` (gauche, haut, droite, bas, en coordonnées de texture) d'une
    /// image. Au-delà de 1, la texture se répète : c'est ainsi que se dessinent les jauges à
    /// graduations et la bande de la boussole.
    /// L'angle, en radians, tourne autour du centre de l'image, dans le sens horaire.
    Image { rect: Rect, path: String, color: Color, uv: [f32; 4], angle: f32 },
    /// Du texte. `scale` agrandit la police : les pages du Pip-Boy, dessinées dans un cadre plus
    /// petit que l'écran, en ont besoin.
    Text { rect: Rect, text: String, font: FontId, color: Color, align: Align, wrap: bool, scale: f32 },
}

/// Ce qu'un écran demande à afficher, dans le cadre virtuel et sans aucun type GPU.
#[derive(Default)]
pub struct DrawList {
    /// Chaque commande, avec le rectangle hors duquel rien d'elle ne doit paraître.
    commands: Vec<(Command, Option<Rect>)>,
    rotations: Vec<(usize, Rotation)>,
    elapsed: f32,
    hud: Option<(std::ops::Range<usize>, [f32; 3])>,
    clip: Option<Rect>,
    /// Les commandes étirées en hauteur, depuis quelle ordonnée et de combien.
    tall: Option<(std::ops::Range<usize>, f32, f32)>,
}

impl DrawList {
    pub fn clear(&mut self) {
        self.commands.clear();
        self.rotations.clear();
        self.elapsed = 0.;
        self.hud = None;
        self.clip = None;
        self.tall = None;
    }

    /// Étire en hauteur ce que `draw` demande, lettres comprises, à partir de l'ordonnée `top`.
    pub fn stretched<T>(&mut self, top: f32, factor: f32, draw: impl FnOnce(&mut Self) -> T) -> T {
        let start = self.commands.len();
        let made = draw(self);
        self.tall = Some((start..self.commands.len(), top, factor));
        made
    }

    /// Le dialogue ou la console qui suivent sont hors de cette plage.
    pub fn with_hud<T>(&mut self, fx: [f32; 3], draw: impl FnOnce(&mut Self) -> T) -> T {
        let start = self.commands.len();
        let result = draw(self);
        self.hud = Some((start..self.commands.len(), fx));
        result
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Les commandes suivantes ne dessineront qu'à l'intérieur de `clip` — une liste qui défile
    /// ne doit pas déborder de son cadre.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }

    pub fn push(&mut self, command: Command) {
        self.commands.push((command, self.clip));
    }

    /// Les commandes, pour les tests.
    #[cfg(test)]
    pub fn commands(&self) -> impl Iterator<Item = &Command> {
        self.commands.iter().map(|(c, _)| c)
    }

    pub fn rect(&mut self, rect: Rect, color: Color) {
        self.push(Command::Rect { rect, color });
    }

    /// Une image du jeu, étirée dans le rectangle. `path` est un chemin du VFS.
    pub fn image(&mut self, rect: Rect, path: &str, color: Color) {
        self.image_part(rect, path, color, [0.0, 0.0, 1.0, 1.0]);
    }

    /// Une portion d'image : `uv` en donne les bords gauche, haut, droit et bas.
    pub fn image_part(&mut self, rect: Rect, path: &str, color: Color, uv: [f32; 4]) {
        self.push(Command::Image { rect, path: path.to_string(), color, uv, angle: 0. });
    }

    /// Le pivot est exprimé dans le même repère que le rectangle. La bille
    /// peut ainsi tourner autour d'un point situé hors de son propre cadre.
    pub fn orbit(&mut self, pivot: [f32; 2], speed: f32, elapsed: f32, rect: Rect, path: &str, color: Color) {
        self.elapsed = elapsed;
        self.rotations.push((self.commands.len(), Rotation { pivot, speed }));
        self.image(rect, path, color);
    }

    /// Une ligne de texte, alignée dans la largeur du rectangle et posée sur son bord haut.
    pub fn text(&mut self, rect: Rect, text: impl Into<String>, font: FontId, color: Color, align: Align) {
        self.push(Command::Text { rect, text: text.into(), font, color, align, wrap: false, scale: 1.0 });
    }
}

/// Une police chargée : ses métriques et son atlas sur le GPU.
struct LoadedFont {
    font: BitmapFont,
    atlas: Arc<wgpu::BindGroup>,
}

/// Les ressources d'interface tirées des données du jeu.
///
/// Elles sont chargées à la demande et gardées : un menu redessine les mêmes images à chaque
/// image, et une texture manquante ne doit être signalée qu'une fois.
pub struct UiAssets {
    vfs: Arc<VirtualFileSystem>,
    fonts: HashMap<usize, LoadedFont>,
    /// `None` mémorise un échec, pour ne pas retenter la lecture soixante fois par seconde.
    images: HashMap<String, Option<Arc<wgpu::BindGroup>>>,
}

impl UiAssets {
    /// Charge les polices de la section `[Fonts]` ou celles de Data seul.
    ///
    /// Le fichier en liste neuf, numérotées : c'est cette numérotation que les écrans du jeu
    /// emploient, et la suivre permet de désigner une police comme eux.
    pub fn load(
        vfs: Arc<VirtualFileSystem>,
        settings: &Ini,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &mut TextureManager,
    ) -> Self {
        let mut fonts = HashMap::new();

        for (index, path) in fnt::files(settings, |p| vfs.exists(p)) {
            let Ok(bytes) = vfs.read(path) else {
                eprintln!("[UI] Police {index} introuvable : {path}");
                continue;
            };
            let Some(font) = fnt::parse(&bytes) else {
                eprintln!("[UI] Police {index} illisible : {path}");
                continue;
            };
            let atlas_path = font.atlas_path();
            // Le DDS, y compris celui d'un mod, reste prioritaire.
            let atlas = load_texture(&vfs, &atlas_path, device, queue, textures).or_else(|| {
                let path = font.raw_atlas_path();
                let key = format!("{}{path}", texture::UI_PREFIX);
                if let Some(cached) = textures.get(&key) {
                    return Some(cached);
                }
                let raw = fnt::RawAtlas::parse(vfs.read(&path).ok()?)?;
                let (width, height) = (raw.width, raw.height);
                if width.max(height) > device.limits().max_texture_dimension_2d {
                    return None;
                }
                let image = texture::PreparedTexture::Rgba8 { width, height, pixels: raw.into_rgba() };
                Some(textures.insert(device, queue, &key, image))
            });
            let Some(atlas) = atlas else {
                eprintln!("[UI] Aucun atlas DDS ou TEX lisible pour la police {index} ({path}).");
                continue;
            };
            fonts.insert(index, LoadedFont { font, atlas });
        }

        if fonts.is_empty() {
            eprintln!("[UI] Aucune police chargée : les menus n'auront pas de texte.");
        } else {
            println!("[UI] {} police(s) chargée(s).", fonts.len());
        }

        Self { vfs, fonts, images: HashMap::new() }
    }

    /// Fait désigner par `key` une image que le moteur produit lui-même, comme celles d'une vidéo.
    pub fn set_image(&mut self, key: &str, bind_group: Arc<wgpu::BindGroup>) {
        self.images.insert(key.to_string(), Some(bind_group));
    }

    /// Le même choix de repli que pour mesurer le texte dans les tuiles.
    fn font(&self, id: FontId) -> Option<&LoadedFont> {
        fnt::select(&self.fonts, id.0)
    }

    fn image(
        &mut self,
        path: &str,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &mut TextureManager,
    ) -> Option<Arc<wgpu::BindGroup>> {
        if let Some(cached) = self.images.get(path) {
            return cached.clone();
        }
        let loaded = load_texture(&self.vfs, path, device, queue, textures);
        if loaded.is_none() {
            eprintln!("[UI] Image d'interface introuvable : {path}");
        }
        self.images.insert(path.to_string(), loaded.clone());
        loaded
    }
}

fn load_texture(
    vfs: &VirtualFileSystem,
    path: &str,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    textures: &mut TextureManager,
) -> Option<Arc<wgpu::BindGroup>> {
    // Les XML peuvent désigner une image hors des dossiers habituels du menu.
    let key = format!("{}{path}", texture::UI_PREFIX);
    if let Some(cached) = textures.get(&key) {
        return Some(cached);
    }
    let bytes = vfs.read_texture(path).ok()?;
    let prepared = texture::prepare(bytes, textures.supports_bc())?;
    Some(textures.insert(device, queue, &key, prepared))
}

/// Une suite de quads partageant la même texture, donc dessinables d'un seul appel.
struct Batch {
    bind_group: Arc<wgpu::BindGroup>,
    indices: std::ops::Range<u32>,
}

#[derive(Clone, Copy)]
struct Rotation {
    pivot: [f32; 2],
    speed: f32,
}

impl Rotation {
    fn apply(self, position: [f32; 2], canvas: [f32; 2], time: f32) -> [f32; 2] {
        let [w, h] = canvas;
        let [x, y] = self.pivot;
        // Revenir aux unités du menu pour préserver les cercles en écran large.
        let dx = (position[0] + 1.) * w * 0.5 - x;
        let dy = (1. - position[1]) * h * 0.5 - y;
        let (s, c) = (self.speed * time).sin_cos();
        [(x + c * dx - s * dy) * 2. / w - 1., 1. - (y + s * dx + c * dy) * 2. / h]
    }
}

pub struct UiRenderer {
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    vertex_capacity: usize,
    index_capacity: usize,

    vertices: Vec<UiVertex>,
    rotations: Vec<(usize, Rotation)>,
    canvas: [f32; 2],
    indices: Vec<u32>,
    batches: Vec<Batch>,
    /// Texture blanche 1x1 : les aplats sont des quads comme les autres, ce qui évite un second
    /// pipeline juste pour eux.
    white: Arc<wgpu::BindGroup>,
    hud_fx: [f32; 4],
    pub(super) pause_blur: f32,
    /// Le découpage de la commande en cours.
    clip: Option<Rect>,
}

impl UiRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, textures: &TextureManager) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shader interface"),
            source: wgpu::ShaderSource::Wgsl(super::shaders::UI_SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("UI Pipeline Layout"),
            bind_group_layouts: &[Some(&textures.layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("UI Pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(UiVertex::desc())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            // L'interface se pose par-dessus la scène : ni test ni écriture de profondeur, c'est
            // l'ordre des commandes qui décide de ce qui recouvre quoi.
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let empty = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("UI Buffer"),
                size: 4,
                usage,
                mapped_at_creation: false,
            })
        };

        Self {
            pipeline,
            vertex_buffer: empty(wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST),
            index_buffer: empty(wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST),
            vertex_capacity: 0,
            index_capacity: 0,
            vertices: Vec::new(),
            rotations: Vec::new(),
            canvas: [1., 1.],
            indices: Vec::new(),
            batches: Vec::new(),
            white: textures.default_bind_group(),
            clip: None,
            hud_fx: [0.; 4],
            pause_blur: 0.,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.batches.is_empty()
    }

    /// Transforme une liste de commandes en sommets, et les envoie au GPU.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        list: &DrawList,
        assets: &mut UiAssets,
        textures: &mut TextureManager,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: (u32, u32),
    ) {
        self.vertices.clear();
        self.rotations.clear();
        self.indices.clear();
        self.batches.clear();
        // Une miniature de sauvegarde fournit une liste vide, sans verre ni flou.
        self.pause_blur = 0.;
        // L'écran de jeu ne pose rien sur l'image : pas de liste, pas de passe d'interface.
        if list.is_empty() {
            return;
        }

        let canvas = canvas_size(screen.0, screen.1);
        self.canvas = canvas;

        for (index, (command, clip)) in list.commands.iter().enumerate() {
            self.hud_fx = match &list.hud {
                Some((range, [intensity, radius, scan])) if range.contains(&index) => {
                    let mode = match command {
                        Command::Image { path, .. } if path.ends_with("comp_direction_strip.dds") => 2.,
                        Command::Image { path, .. } if path.ends_with("hitgradientleft.dds") => 4.,
                        Command::Image { path, .. } if (path.contains(r"\icons\mood\glow_messages_")
                            || path.contains(r"\karma icons\glow_karma_"))
                            && !path.ends_with("seperator_left.dds") => 5.,
                        Command::Image { path, .. } if path.ends_with(r"\hud\hud_tick_mark.dds") => 6.,
                        _ => 1.,
                    };
                    [*intensity, *radius, *scan / screen.1.max(1) as f32, mode]
                }
                _ => [0.; 4],
            };
            if let Command::Image { path, color, uv, rect, .. } = command {
                match path.as_str() {
                    r"textures\interface\pause\pausescreen01.dds" => {
                        self.hud_fx[3] = 7.;
                        self.pause_blur = color.a;
                    }
                    r"textures\interface\pause\pausescreendarken01.dds" => self.hud_fx[3] = 8.,
                    r"textures\interface\loading\loading_glare.dds" if self.pause_blur > 0. => {
                        self.hud_fx = [f32::from(uv[0] > uv[2]), 0., 0., 9.];
                    }
                    r"textures\interface\icons\misc\glow_cursor.dds" => self.hud_fx[3] = 10.,
                    _ if path.starts_with(r"textures\interface\loading\load_roulette_") => {
                        let pixel = canvas[1] / screen.1.max(1) as f32;
                        self.hud_fx = [pixel / rect.width.max(1.), pixel / rect.height.max(1.), 0., 11.];
                    }
                    _ => {}
                }
            }
            self.clip = *clip;
            let first = self.vertices.len();
            match command {
                Command::Rect { rect, color } => {
                    let white = self.white.clone();
                    self.push_quad(white, *rect, [0.0, 0.0], [1.0, 1.0], *color, canvas, false, 0.);
                }
                Command::Image { rect, path, color, uv, angle } => {
                    if let Some(bind_group) = assets.image(path, device, queue, textures) {
                        // Le portrait de notification regarde le texte à sa droite.
                        let (u0, u1) = if self.hud_fx[3] == 5. { (uv[2], uv[0]) } else { (uv[0], uv[2]) };
                        let start = self.vertices.len();
                        self.push_quad(bind_group, *rect, [u0, uv[1]], [u1, uv[3]], *color, canvas, false, *angle);
                        if self.vertices.len() == start + 4
                            && let Some(&(_, rotation)) = list.rotations.iter().find(|(i, _)| *i == index)
                        {
                            self.rotations.push((start, rotation));
                        }
                    }
                }
                Command::Text { rect, text, font, color, align, wrap, scale } => {
                    self.push_text(assets, *rect, text, *font, *color, *align, *wrap, *scale, canvas);
                }
            }
            if let Some((range, top, factor)) = &list.tall
                && range.contains(&index)
            {
                // En coordonnées normalisées, le haut de l'écran est à 1.
                let top = 1.0 - top / canvas[1] * 2.0;
                for vertex in &mut self.vertices[first..] {
                    vertex.position[1] = top + (vertex.position[1] - top) * factor;
                }
            }
        }
        self.clip = None;

        if self.indices.is_empty() {
            return;
        }
        self.upload(device, queue);
        self.animate(queue, list.elapsed);
    }

    /// Seuls les quatre sommets de chaque élément mobile sont réécrits.
    /// Repartir des sommets initiaux évite une dérive du pivot au fil des tours.
    pub(super) fn animate(&self, queue: &wgpu::Queue, time: f32) {
        for &(start, rotation) in &self.rotations {
            let quad: [UiVertex; 4] = std::array::from_fn(|i| {
                let mut v = self.vertices[start + i];
                v.position = rotation.apply(v.position, self.canvas, time);
                v
            });
            let offset = (start * std::mem::size_of::<UiVertex>()) as u64;
            queue.write_buffer(&self.vertex_buffer, offset, bytemuck::cast_slice(&quad));
        }
    }

    /// Enregistre le dessin de l'interface dans une passe déjà ouverte.
    pub fn encode<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) -> u32 {
        if self.batches.is_empty() {
            return 0;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for batch in &self.batches {
            pass.set_bind_group(0, batch.bind_group.as_ref(), &[]);
            pass.draw_indexed(batch.indices.clone(), 0, 0..1);
        }
        self.batches.len() as u32
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        // Les buffers ne grandissent jamais que vers le haut : un menu se redessine à l'identique
        // à chaque image, donc la première alloue et les suivantes se contentent d'écrire.
        if self.vertices.len() > self.vertex_capacity {
            self.vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("UI Vertex Buffer"),
                contents: bytemuck::cast_slice(&self.vertices),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
            self.vertex_capacity = self.vertices.len();
        } else {
            queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&self.vertices));
        }

        if self.indices.len() > self.index_capacity {
            self.index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("UI Index Buffer"),
                contents: bytemuck::cast_slice(&self.indices),
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            });
            self.index_capacity = self.indices.len();
        } else {
            queue.write_buffer(&self.index_buffer, 0, bytemuck::cast_slice(&self.indices));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_quad(
        &mut self,
        bind_group: Arc<wgpu::BindGroup>,
        rect: Rect,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        color: Color,
        canvas: [f32; 2],
        glyph: bool,
        angle: f32,
    ) {
        if rect.width <= 0.0 || rect.height <= 0.0 || color.a <= 0.0 {
            return;
        }
        let turn = angle != 0. && angle.is_finite();
        let (rect, uv_min, uv_max) = match self.clip.filter(|_| !turn) {
            Some(clip) => match clip_quad(rect, uv_min, uv_max, clip) {
                Some(clipped) => clipped,
                None => return,
            },
            None => (rect, uv_min, uv_max),
        };

        let base = self.vertices.len() as u32;
        let linear = color.to_linear();
        // Cadre virtuel -> coordonnées normalisées, l'axe Y descendant du premier vers l'axe
        // montant du second.
        let ndc = |x: f32, y: f32| [x / canvas[0] * 2.0 - 1.0, 1.0 - y / canvas[1] * 2.0];
        let glyph = f32::from(glyph);

        let corners = [
            [rect.x, rect.y, uv_min[0], uv_min[1]],
            [rect.right(), rect.y, uv_max[0], uv_min[1]],
            [rect.right(), rect.bottom(), uv_max[0], uv_max[1]],
            [rect.x, rect.bottom(), uv_min[0], uv_max[1]],
        ];
        // Les rectangles ordinaires, texte compris, ne font aucune allocation.
        let rotated;
        let points = if turn {
            rotated = turn_image(corners, angle, self.clip);
            if rotated.len() < 3 { return; }
            rotated.as_slice()
        } else {
            &corners[..]
        };
        for &[x, y, u, v] in points {
            let mut fx = self.hud_fx;
            if fx[3] == 2.0 {
                // Fraction de la fenêtre indépendante de la couture nord.
                fx[3] += (x - rect.x) / rect.width;
            }
            self.vertices.push(UiVertex { position: ndc(x, y), uv: [u, v], color: linear, glyph, fx });
        }

        let start = self.indices.len() as u32;
        for i in 1..points.len() as u32 - 1 {
            self.indices.extend_from_slice(&[base, base + i, base + i + 1]);
        }
        let end = self.indices.len() as u32;

        // On prolonge le lot en cours tant que la texture ne change pas.
        match self.batches.last_mut() {
            Some(last) if Arc::ptr_eq(&last.bind_group, &bind_group) => last.indices.end = end,
            _ => self.batches.push(Batch { bind_group, indices: start..end }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_text(
        &mut self,
        assets: &UiAssets,
        rect: Rect,
        text: &str,
        font: FontId,
        color: Color,
        align: Align,
        wrap: bool,
        scale: f32,
        canvas: [f32; 2],
    ) {
        let Some(loaded) = assets.font(font) else { return };
        let atlas = loaded.atlas.clone();
        let font = &loaded.font;
        let scale = if scale > 0.0 { scale } else { 1.0 };

        let lines = if wrap { wrap_lines(font, text, rect.width / scale) } else { vec![text.to_string()] };

        for (row, line) in lines.iter().enumerate() {
            let width = font.measure(line) * scale;
            let mut pen_x = match align {
                Align::Left => rect.x,
                Align::Center => rect.x + (rect.width - width) * 0.5,
                Align::Right => rect.right() - width,
            };
            // La ligne de base est posée sous le haut de la ligne, à la hauteur des capitales ;
            // l'ascendante de chaque glyphe le remonte ensuite depuis là.
            let baseline = rect.y + (font.line_height * row as f32 + font.baseline()) * scale;

            for c in line.chars() {
                let Some(glyph) = font.glyph(c) else { continue };
                if glyph.is_drawn() {
                    let quad = Rect::new(
                        pen_x + glyph.bearing * scale,
                        baseline - glyph.ascent * scale,
                        glyph.size[0] * scale,
                        glyph.size[1] * scale,
                    );
                    self.push_quad(atlas.clone(), quad, glyph.uv_min, glyph.uv_max, color, canvas, true, 0.);
                }
                pen_x += glyph.advance * scale;
            }
        }
    }
}

/// Coupe un texte aux espaces pour qu'aucune ligne ne dépasse `width`.
fn wrap_lines(font: &BitmapFont, text: &str, width: f32) -> Vec<String> {
    font.wrap(text, width)
}

/// Le curseur tourne dans le plan du menu, avant la mise à l'échelle de l'écran. Au bord
/// d'une carte il faut couper le polygone après rotation, en interpolant aussi ses UV.
fn turn_image(mut corners: [[f32; 4]; 4], angle: f32, clip: Option<Rect>) -> Vec<[f32; 4]> {
    let x = (corners[0][0] + corners[2][0]) * 0.5;
    let y = (corners[0][1] + corners[2][1]) * 0.5;
    let (s, c) = angle.sin_cos();
    for p in &mut corners {
        let (dx, dy) = (p[0] - x, p[1] - y);
        p[0] = x + dx * c - dy * s;
        p[1] = y + dx * s + dy * c;
    }
    let mut points = corners.to_vec();
    let Some(r) = clip else { return points };
    if points.iter().all(|p| r.contains([p[0], p[1]])) {
        return points;
    }
    let mut next = Vec::with_capacity(8);
    for (axis, edge, sign) in [(0, r.x, 1.), (0, r.right(), -1.), (1, r.y, 1.), (1, r.bottom(), -1.)] {
        let Some(mut a) = points.last().copied() else { break };
        let inside = |p: [f32; 4]| (p[axis] - edge) * sign >= 0.;
        for &b in &points {
            if inside(a) != inside(b) {
                let t = (edge - a[axis]) / (b[axis] - a[axis]);
                next.push(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t));
            }
            if inside(b) {
                next.push(b);
            }
            a = b;
        }
        std::mem::swap(&mut points, &mut next);
        next.clear();
    }
    points
}

/// Rogne un quad à un rectangle, en rognant ses coordonnées de texture dans la même proportion.
fn clip_quad(rect: Rect, uv_min: [f32; 2], uv_max: [f32; 2], clip: Rect) -> Option<(Rect, [f32; 2], [f32; 2])> {
    let left = rect.x.max(clip.x);
    let top = rect.y.max(clip.y);
    let right = rect.right().min(clip.right());
    let bottom = rect.bottom().min(clip.bottom());
    if right <= left || bottom <= top {
        return None;
    }
    let u = |x: f32| uv_min[0] + (uv_max[0] - uv_min[0]) * (x - rect.x) / rect.width;
    let v = |y: f32| uv_min[1] + (uv_max[1] - uv_min[1]) * (y - rect.y) / rect.height;
    Some((Rect::new(left, top, right - left, bottom - top), [u(left), v(top)], [u(right), v(bottom)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une police de test : tous les caractères font 10 x 20 pixels, avance comprise.
    fn uniform_font() -> BitmapFont {
        let mut bytes = vec![0u8; 296 + 256 * 56];
        bytes[0..4].copy_from_slice(&20.0f32.to_le_bytes());
        bytes[12..17].copy_from_slice(b"atlas");
        for code in 33..127usize {
            let base = 296 + code * 56;
            bytes[base + 36..base + 40].copy_from_slice(&10.0f32.to_le_bytes());
            bytes[base + 40..base + 44].copy_from_slice(&20.0f32.to_le_bytes());
        }
        // L'espace n'a pas de dessin, seulement une avance.
        let space = 296 + 32 * 56;
        bytes[space + 48..space + 52].copy_from_slice(&10.0f32.to_le_bytes());
        fnt::parse(&bytes).expect("police de test valide")
    }

    #[test]
    fn loading_orbits_keep_their_radius_on_a_wide_canvas() {
        let canvas = [2304., 960.];
        let rotation = Rotation { pivot: [1152., 480.], speed: std::f32::consts::FRAC_PI_2 };
        let right = [160. / canvas[0], 0.];
        let down = rotation.apply(right, canvas, 1.);
        assert!(down[0].abs() < 1e-5);
        assert!((down[1] + 160. / canvas[1]).abs() < 1e-5);
        let full = rotation.apply(right, canvas, 4.);
        assert!((full[0] - right[0]).abs() < 1e-5 && full[1].abs() < 1e-5);
        assert_eq!(rotation.apply([0., 0.], canvas, 0.7), [0., 0.]);
    }

    #[test]
    fn a_rotated_cursor_keeps_its_center_and_clips_uvs() {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
        let corners = [
            [0., 0., 0., 0.], [4., 0., 1., 0.], [4., 2., 1., 1.], [0., 2., 0., 1.],
        ];
        let points = turn_image(corners, FRAC_PI_2, Some(Rect::new(0., 0., 4., 2.)));
        assert_eq!(points.len(), 4);
        for [x, y, u, v] in points {
            assert!((x - (3. - 2. * v)).abs() < 1e-5);
            assert!((y - (4. * u - 1.)).abs() < 1e-5);
            assert!((0.0..=2.0).contains(&y));
        }
        let off = Rect::new(7., 0., 2., 2.);
        assert!(turn_image(corners, FRAC_PI_4, Some(off)).is_empty());
        let frame = Rect::new(0., 0., 4., 2.);
        let clipped = turn_image(corners, FRAC_PI_4, Some(frame));
        assert!(clipped.len() > 4);
        assert!(clipped.iter().all(|[x, y, _, _]| {
            (-1e-5..=4.00001).contains(x) && (-1e-5..=2.00001).contains(y)
        }));
    }

    #[test]
    fn the_canvas_follows_the_aspect_ratio() {
        assert_eq!(canvas_size(1280, 720), [CANVAS_HEIGHT * 16.0 / 9.0, CANVAS_HEIGHT]);
        // Un écran carré ne déforme rien : la hauteur reste la référence.
        assert_eq!(canvas_size(600, 600), [CANVAS_HEIGHT, CANVAS_HEIGHT]);
        // Une taille dégénérée ne doit pas produire de division par zéro.
        assert!(canvas_size(0, 0).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn wrapping_breaks_between_words() {
        let font = uniform_font();
        // 45 pixels : quatre caractères par ligne au plus.
        let lines = wrap_lines(&font, "abcd ef ghij", 45.0);
        assert_eq!(lines, vec!["abcd", "ef", "ghij"]);
    }

    /// Un mot plus large que la boîte occupe sa ligne entière plutôt que de disparaître.
    #[test]
    fn an_oversized_word_keeps_its_own_line() {
        let font = uniform_font();
        assert_eq!(wrap_lines(&font, "court interminable", 55.0), vec!["court", "interminable"]);
    }

    #[test]
    fn explicit_line_breaks_are_kept() {
        let font = uniform_font();
        assert_eq!(wrap_lines(&font, "ab\ncd", 1000.0), vec!["ab", "cd"]);
    }

    /// Le noir et le blanc sont les mêmes dans les deux espaces ; entre les deux, la conversion
    /// assombrit — c'est tout l'intérêt, une couleur sRGB envoyée telle quelle ressort délavée.
    #[test]
    fn colors_are_converted_to_the_linear_space() {
        assert_eq!(Color::BLACK.to_linear()[..3], [0.0, 0.0, 0.0]);
        assert_eq!(Color::WHITE.to_linear()[..3], [1.0, 1.0, 1.0]);
        let grey = Color::rgb8(128, 128, 128).to_linear();
        assert!(grey[0] < 0.25, "un gris moyen sRGB vaut environ 0,22 en linéaire, pas {}", grey[0]);
        // L'alpha n'est pas une couleur : il ne subit pas la conversion.
        assert_eq!(Color::WHITE.alpha(0.5).to_linear()[3], 0.5);
    }

    /// Une liste qui défile : la ligne à moitié sortie de son cadre n'en montre que la moitié,
    /// texture comprise.
    #[test]
    fn a_clipped_quad_keeps_its_texture_in_place() {
        let rect = Rect::new(0.0, 0.0, 100.0, 20.0);
        let (clipped, uv_min, uv_max) =
            clip_quad(rect, [0.0, 0.0], [1.0, 1.0], Rect::new(50.0, -10.0, 100.0, 100.0)).unwrap();
        assert_eq!(clipped, Rect::new(50.0, 0.0, 50.0, 20.0));
        assert_eq!(uv_min, [0.5, 0.0]);
        assert_eq!(uv_max, [1.0, 1.0]);
        assert!(clip_quad(rect, [0.0, 0.0], [1.0, 1.0], Rect::new(200.0, 0.0, 10.0, 10.0)).is_none());
    }

    #[test]
    fn a_rectangle_knows_what_it_contains() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert!(r.contains([10.0, 20.0]));
        assert!(r.contains([109.0, 69.0]));
        assert!(!r.contains([110.0, 40.0]), "le bord droit est exclu");
        assert!(!r.contains([9.0, 40.0]));
    }
}
