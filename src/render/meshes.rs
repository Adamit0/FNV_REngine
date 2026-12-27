//! La géométrie du décor, rangée dans quelques grands tampons.
//!
//! La Mojave entière fait 26 115 lots. Avec deux tampons chacun, wgpu en suivait plus de 50 000, et
//! il dresse à **chaque passe** une table de la longueur du total, dessiné ou non. Au-delà de 512 Kio
//! Windows réserve puis rend cette table page par page : l'encodage d'une image prenait 51 ms à Primm
//! avec les modèles arrondis, 15 sans. Les pages ramènent ce total à quelques dizaines.

use std::sync::Arc;

use super::DrawGroup;
use super::cull::Command;
use super::shaders::ModelVertex;

/// Taille d'une page. Une pièce close n'en remplit pas une, et sa suite sert à la pièce suivante.
const PAGE: u64 = 32 << 20;
const STRIDE: u64 = std::mem::size_of::<ModelVertex>() as u64;
// Ce que wgpu exige de toute écriture.
const _: () = assert!(STRIDE % 4 == 0);

/// Les sommets ou les indices d'un lot : un morceau de page, ou un tampon à lui s'il se déforme.
#[derive(Clone)]
pub(super) struct Piece {
    page: Arc<wgpu::Buffer>,
    start: u64,
}

impl Piece {
    pub fn own(buffer: wgpu::Buffer) -> Self {
        Self { page: Arc::new(buffer), start: 0 }
    }

    /// Pour les passes qui lisent un second tampon par sommet : le décalage d'une page n'y vaudrait
    /// rien, il faut lier le morceau lui-même.
    pub fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.page.slice(self.start..)
    }

    /// Les tampons où vivent ces sommets et ces indices.
    pub fn pages_with<'a>(&'a self, indices: &'a Piece) -> [&'a Arc<wgpu::Buffer>; 2] {
        [&self.page, &indices.page]
    }

    /// Le tampon d'un lot qui se déforme, et qu'il est donc seul à lire.
    pub fn own_mut(&mut self) -> &mut wgpu::Buffer {
        Arc::get_mut(&mut self.page).expect("un lot déformé ne partage pas sa géométrie")
    }
}

struct Page {
    buffer: Arc<wgpu::Buffer>,
    used: u64,
    /// Encore ouverte à l'écriture directe : la carte ne doit pas la lire.
    mapped: bool,
}

struct Shelf {
    label: &'static str,
    usage: wgpu::BufferUsages,
    /// Un morceau commence sur un multiple de la taille d'un élément, pour se désigner par le rang
    /// de son premier, et de huit octets, ce qu'exige l'écriture directe.
    align: u64,
    page: Option<Page>,
}

impl Shelf {
    fn put(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) -> Piece {
        let need = bytes.len() as u64;
        if self.page.as_ref().is_none_or(|page| page.used + need > page.buffer.size()) {
            if self.page.is_some() {
                self.seal();
                // Une page s'écrit d'abord dans une copie, que la carte garde jusqu'à l'envoi suivant.
                queue.submit([]);
                let _ = device.poll(wgpu::PollType::Poll);
            }
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: PAGE.max(need).next_multiple_of(8),
                usage: self.usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: true,
            });
            self.page = Some(Page { buffer: Arc::new(buffer), used: 0, mapped: true });
        }
        let page = self.page.as_mut().expect("ouverte à l'instant");
        let start = page.used;
        if need > 0 {
            match page.mapped {
                true => page.buffer.get_mapped_range_mut(start..start + need)
                    .expect("plage de la page de géométrie en écriture").copy_from_slice(bytes),
                false => queue.write_buffer(&page.buffer, start, bytes),
            }
        }
        page.used = (start + need).next_multiple_of(self.align);
        Piece { page: page.buffer.clone(), start }
    }

    fn seal(&mut self) {
        if let Some(page) = self.page.as_mut().filter(|page| page.mapped) {
            page.buffer.unmap();
            page.mapped = false;
        }
    }
}

/// Où se range la géométrie de ce qui se charge. Une page disparaît avec le dernier lot qui la lit.
pub(super) struct Meshes {
    vertices: Shelf,
    indices: Shelf,
}

impl Meshes {
    /// `more` : ce que les rayons demandent en plus aux deux sortes de pages.
    pub fn new(more: wgpu::BufferUsages) -> Self {
        let align = if STRIDE % 8 == 0 { STRIDE } else { 2 * STRIDE };
        Self {
            vertices: Shelf { label: "Sommets du décor", usage: wgpu::BufferUsages::VERTEX | more, align, page: None },
            indices: Shelf { label: "Indices du décor", usage: wgpu::BufferUsages::INDEX | more, align: 8, page: None },
        }
    }

    pub fn vertices(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, vertices: &[ModelVertex]) -> Piece {
        self.vertices.put(device, queue, bytemuck::cast_slice(vertices))
    }

    pub fn indices(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, indices: &[u32]) -> Piece {
        self.indices.put(device, queue, bytemuck::cast_slice(indices))
    }

    /// À appeler avant tout dessin : ce qui vient d'être écrit devient lisible par la carte.
    pub fn seal(&mut self) {
        self.vertices.seal();
        self.indices.seal();
    }

    /// La scène s'en va, ses pages avec elle.
    pub fn clear(&mut self) {
        self.seal();
        (self.vertices.page, self.indices.page) = (None, None);
    }
}

/// Les pages liées dans une passe. Des lots voisins partagent presque toujours les leurs.
#[derive(Default)]
pub(super) struct Bound<'a> {
    vertices: Option<&'a wgpu::Buffer>,
    indices: Option<&'a wgpu::Buffer>,
}

/// Quelle liste de triangles d'un lot dessiner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Detail {
    Whole,
    /// Les mêmes à rebours, pour un feuillage posé d'avance.
    Backwards,
    /// Une version allégée, de la plus fidèle à la plus grossière. Voir [`super::coarse`].
    Slim(usize),
}

impl DrawGroup {
    pub(super) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, bound: &mut Bound<'a>, instances: std::ops::Range<u32>) {
        self.bind(pass, bound, Detail::Whole);
        let command = self.command(instances.clone(), Detail::Whole);
        pass.draw_indexed(command.first_index..command.first_index + command.indices, command.base_vertex, instances);
    }

    /// Les triangles à dessiner, et leur nombre d'indices.
    pub(super) fn indices(&self, detail: Detail) -> (&Piece, u32) {
        match detail {
            Detail::Whole => (&self.index_buffer, self.num_indices),
            Detail::Backwards => (self.leaves.as_ref().unwrap_or(&self.index_buffer), self.num_indices),
            Detail::Slim(version) => self.coarse.levels.get(version).map_or((&self.index_buffer, self.num_indices), |(piece, count)| (piece, *count)),
        }
    }

    /// Lie les pages du lot, si elles ne le sont pas déjà.
    pub(super) fn bind<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, bound: &mut Bound<'a>, detail: Detail) {
        let (vertices, indices): (&'a wgpu::Buffer, &'a wgpu::Buffer) = (&self.vertex_buffer.page, &self.indices(detail).0.page);
        if !bound.vertices.is_some_and(|old| std::ptr::eq(old, vertices)) {
            pass.set_vertex_buffer(0, vertices.slice(..));
            bound.vertices = Some(vertices);
        }
        if !bound.indices.is_some_and(|old| std::ptr::eq(old, indices)) {
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            bound.indices = Some(indices);
        }
    }

    pub(super) fn command(&self, instances: std::ops::Range<u32>, detail: Detail) -> Command {
        let (indices, count) = self.indices(detail);
        Command {
            indices: count,
            instances: instances.len() as u32,
            first_index: (indices.start / 4) as u32,
            base_vertex: (self.vertex_buffer.start / STRIDE) as i32,
            first_instance: instances.start,
        }
    }

    /// Ce qui dit que deux lots partagent leurs deux pages.
    pub(super) fn pages(&self, detail: Detail) -> (usize, usize) {
        (Arc::as_ptr(&self.vertex_buffer.page) as usize, Arc::as_ptr(&self.indices(detail).0.page) as usize)
    }
}
