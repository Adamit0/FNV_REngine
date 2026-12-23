//! Essai autonome sur un triangle opaque, sans images ni données du jeu.
//! Rust 2024, wgpu 30.0.2 et pollster 0.3. Uniquement Vulkan natif.
//! Le dernier plan de chaque passe vérifie l'arrêt au premier obstacle.
use pollster::block_on;
use wgpu::{util::DeviceExt, *};

const W: u32 = 64;
const H: u32 = 48;
const PLANES: u32 = 6;
const RAYS: u32 = W * H * PLANES;
const SHADER: &str = r#"
enable wgpu_ray_query;
@group(0) @binding(0) var world: acceleration_structure;
@group(0) @binding(1) var<storage, read_write> out_hits: array<vec4u>;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) p: vec3u, @builtin(num_workgroups) n: vec3u) {
    // La fraction de pixel évite de placer un rayon sur une arête.
    let origin = vec3f(vec2f(p.xy) + vec2f(0.375, 0.25), 0.);
    let sun = vec3f(3., 4., 12.) / 13.;
    // Tous, A, B, portée courte, départ décalé, puis ombre au premier obstacle.
    let mask = array(3u, 1u, 2u, 3u, 3u, 3u)[p.z];
    let tmin = select(0.01, 9., p.z == 4u);
    let tmax = select(100., 9., p.z == 3u);
    let flags = select(RAY_FLAG_NONE, RAY_FLAG_TERMINATE_ON_FIRST_HIT, p.z == 5u);
    var q: ray_query;
    rayQueryInitialize(&q, world, RayDesc(flags, mask, tmin, tmax, origin, sun));
    while rayQueryProceed(&q) {}
    let hit = rayQueryGetCommittedIntersection(&q);
    let index = p.x + 8u * n.x * (p.y + 8u * n.y * p.z);
    // Le numéro du rayon prouve que toute la grille a été réécrite.
    var result = vec4u(index + 1u, 0u, 0u, 0u);
    if hit.kind == RAY_QUERY_INTERSECTION_TRIANGLE {
        result = vec4u(index + 1u, hit.instance_custom_data, hit.instance_index, bitcast<u32>(hit.t));
    }
    out_hits[index] = result;
}
"#;

#[derive(Clone, Copy)]
struct Phase {
    label: &'static str,
    tx: f32,
    ty: f32,
    mask: u8,
}

// Oracle indépendant. Au niveau z, le rayon oblique passe par (x+z/4, y+z/3).
// Une rotation d'un quart de tour donne au second triangle les axes +Y et −X.
fn verify(bytes: &[u8], phase: Phase) -> [u32; PLANES as usize] {
    assert_eq!(bytes.len(), 16 * RAYS as usize);
    let inside = |u: f32, v: f32| u > 0. && v > 0. && u + v < 16.;
    let mut counts = [0; PLANES as usize];
    let mut max_error = 0.0f32;
    for (i, record) in bytes.as_chunks::<16>().0.iter().enumerate() {
        let words: [[u8; 4]; 4] = record.as_chunks::<4>().0.try_into().unwrap();
        let [ticket, id, instance, t] = words.map(u32::from_le_bytes);
        let i = i as u32;
        assert_eq!(ticket, i + 1);
        let x = (i % W) as f32 + 0.375;
        let y = (i / W % H) as f32 + 0.25;
        let plane = (i / W / H) as usize;
        let near = !matches!(plane, 2 | 4) && inside(x + 1.5 - 13., y + 2. - 11.);
        let far = !matches!(plane, 1 | 3) && phase.mask != 0 && inside(y + 4. - phase.ty, phase.tx - x - 3.);
        // Avec arrêt au premier obstacle, l'ordre de parcours est libre.
        let expected = if near && !(plane == 5 && far && id == 202) {
            (101, 0, 6.5)
        } else if far {
            (202, 1, 13.)
        } else {
            (0, 0, 0.)
        };
        assert_eq!((id, instance), (expected.0, expected.1), "rayon {i}, plan {plane}");
        let error = (f32::from_bits(t) - expected.2).abs();
        assert!(error < 0.0001, "rayon {i}, écart {error}");
        max_error = max_error.max(error);
        counts[plane] += u32::from(id != 0);
    }
    assert_eq!(counts[1], counts[3]);
    assert_eq!(counts[2], counts[4]);
    assert_eq!(counts[0], counts[5]);
    println!("{} · rayons occultés {counts:?} · erreur maximale de distance {max_error:.8}", phase.label);
    counts
}

pub(crate) fn test(device: &Device, queue: &Queue) {
    // Un seul triangle indexé, partagé par deux instances. Une seule construction.
    let vertices = [0f32, 0., 0., 16., 0., 0., 0., 16., 0.];
    let input = |contents: &[u8]| {
        device.create_buffer_init(&util::BufferInitDescriptor {
            label: None,
            contents,
            usage: BufferUsages::BLAS_INPUT,
        })
    };
    let positions = input(vertices.map(f32::to_le_bytes).as_flattened());
    let indices = input([0u32, 1, 2].map(u32::to_le_bytes).as_flattened());
    let size = BlasTriangleGeometrySizeDescriptor {
        vertex_format: VertexFormat::Float32x3,
        vertex_count: 3,
        index_format: Some(IndexFormat::Uint32),
        index_count: Some(3),
        flags: AccelerationStructureGeometryFlags::OPAQUE,
    };
    let blas = device.create_blas(
        &CreateBlasDescriptor {
            label: Some("triangle"),
            flags: AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: AccelerationStructureUpdateMode::Build,
        },
        BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
    );
    let entry = BlasBuildEntry {
        blas: &blas,
        geometry: BlasGeometries::TriangleGeometries(vec![BlasTriangleGeometry {
            size: &size,
            vertex_buffer: &positions,
            first_vertex: 0,
            vertex_stride: 12,
            index_buffer: Some(&indices),
            first_index: Some(0),
            transform_buffer: None,
            transform_buffer_offset: None,
        }]),
    };
    let mut tlas = device.create_tlas(&CreateTlasDescriptor {
        label: Some("deux instances"),
        max_instances: 2,
        flags: AccelerationStructureFlags::PREFER_FAST_BUILD,
        update_mode: AccelerationStructureUpdateMode::Build,
    });
    // Matrices 3 × 4 par lignes. Les translations se trouvent aux indices 3, 7, 11.
    tlas[0] = Some(TlasInstance::new(&blas, [1., 0., 0., 13., 0., 1., 0., 11., 0., 0., 1., 6.], 101, 1));
    let module =
        device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(SHADER.into()) });
    let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: None,
        module: &module,
        layout: None,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let buffer = |usage| {
        device.create_buffer(&BufferDescriptor {
            label: None,
            size: u64::from(RAYS) * 16,
            usage,
            mapped_at_creation: false,
        })
    };
    let hits = buffer(BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST);
    let read = buffer(BufferUsages::COPY_DST | BufferUsages::MAP_READ);
    let group = device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            BindGroupEntry { binding: 0, resource: tlas.as_binding() },
            BindGroupEntry { binding: 1, resource: hits.as_entire_binding() },
        ],
    });
    let phases = [
        Phase { label: "séparées", tx: 52., ty: 25., mask: 2 },
        Phase { label: "déplacée", tx: 25., ty: 14., mask: 2 },
        Phase { label: "masquée", tx: 25., ty: 14., mask: 0 },
    ];
    let mut previous = 0;
    for (pass, phase) in phases.into_iter().enumerate() {
        let transform = [0., -1., 0., phase.tx, 1., 0., 0., phase.ty, 0., 0., 1., 12.];
        tlas[1] = Some(TlasInstance::new(&blas, transform, 202, phase.mask));
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.build_acceleration_structures((pass == 0).then_some(&entry), [&tlas]);
        encoder.clear_buffer(&hits, 0, None);
        {
            let mut compute = encoder.begin_compute_pass(&Default::default());
            compute.set_pipeline(&pipeline);
            compute.set_bind_group(0, &group, &[]);
            compute.dispatch_workgroups(W / 8, H / 8, PLANES);
        }
        encoder.copy_buffer_to_buffer(&hits, 0, &read, 0, hits.size());
        queue.submit([encoder.finish()]);
        read.slice(..).map_async(MapMode::Read, |r| r.expect("lecture Vulkan"));
        device.poll(PollType::wait_indefinitely()).expect("fin des calculs");
        let counts = verify(&read.slice(..).get_mapped_range().unwrap(), phase);
        read.unmap();
        match pass {
            0 => assert_eq!(counts[0], counts[1] + counts[2]),
            1 => assert!(counts[0] < previous && counts[0] > counts[1]),
            _ => assert!(counts[2] == 0 && counts[0] == counts[1] && counts[0] < previous),
        }
        previous = counts[0];
    }
    println!("{} rayons vérifiés · 1 BLAS · 3 constructions TLAS · 0 désaccord", RAYS as usize * phases.len());
}

fn main() {
    if std::env::args().skip(1).any(|a| a == "--sans-rayons") {
        println!("Repli · option désactivée, aucun périphérique demandé.");
        return;
    }
    let mut options = InstanceDescriptor::new_without_display_handle();
    options.backends = Backends::VULKAN;
    let instance = Instance::new(options);
    let Ok(adapter) = block_on(instance.request_adapter(&Default::default())) else {
        println!("Repli · aucun adaptateur Vulkan.");
        return;
    };
    let feature = Features::EXPERIMENTAL_RAY_QUERY;
    let limits = adapter.limits();
    println!("Vulkan · {} · maximum {} primitives par BLAS", adapter.get_info().name, limits.max_blas_primitive_count);
    if !adapter.features().contains(feature)
        || limits.max_blas_geometry_count == 0
        || limits.max_blas_primitive_count == 0
        || limits.max_tlas_instance_count < 2
        || limits.max_acceleration_structures_per_shader_stage == 0
    {
        println!("Repli · requêtes de rayons indisponibles.");
        return;
    }
    let request = DeviceDescriptor {
        required_features: feature,
        required_limits: Limits::default().using_acceleration_structure_values(limits),
        // SAFETY: option expérimentale explicite, strictement limitée à cet essai
        // sur une géométrie synthétique. Les défauts de cette API sont à signaler à wgpu.
        experimental_features: unsafe { ExperimentalFeatures::enabled() },
        ..Default::default()
    };
    let (device, queue) = match block_on(adapter.request_device(&request)) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("Repli · périphérique Vulkan refusé, essai non exécuté. {err}");
            std::process::exit(1);
        }
    };
    test(&device, &queue);
}
