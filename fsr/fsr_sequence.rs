//! FSR 3.1.4 sur 38 vues synthétiques avec lecture des couleurs, profondeurs
//! et mouvements après traitement. Pas d'interpolation d'images.
use pollster::block_on;
use sp_fidelity::{fsr3upscaler::*, types::*};
use sp_fidelity_wgpu::{self as ffx, readback::Readback};
use wgpu::{TextureFormat as Format, TextureUsages as Usage, *};

const IN: FfxDimensions2D = FfxDimensions2D { width: 128, height: 80 };
const OUT: FfxDimensions2D = FfxDimensions2D { width: 192, height: 120 };
const NEAR: f32 = 8.;
const FAR: f32 = 8192.;
const SCALE: f32 = OUT.width as f32 / IN.width as f32;
const FRAMES: i32 = 38;

// Profondeur non inversée, bornée, en convention WebGPU de 0 à 1.
fn raw_depth(distance: f32) -> f32 {
    FAR / (FAR - NEAR) * (1. - NEAR / distance)
}

struct Frame {
    n: i32,
    frequency: f32,
    jitter: (f32, f32),
    x: f32,
    y: f32,
    velocity: [f32; 2],
}

impl Frame {
    fn stripe(&self, x: f32) -> f32 {
        0.36 + 0.17 * (x * self.frequency).sin() + 0.07 * (x * 0.3).cos()
    }

    fn new(n: i32, phases: i32, frequency: f32) -> Self {
        let steps = (n - 17).clamp(0, 18) as f32;
        let index = if n == 37 { 0 } else { n };
        Self {
            n,
            frequency,
            jitter: ffx_fsr3_upscaler_get_jitter_offset(index, phases).unwrap(),
            x: 18. + if n == 37 { 0. } else { 2. * steps },
            y: 28. + if n == 37 { 0. } else { 0.75 * steps },
            // Comme travel dans temporal.wgsl, UV actuels moins UV précédents, sans décalage.
            velocity: if (18..36).contains(&n) { [2. / IN.width as f32, 0.75 / IN.height as f32] } else { [0.; 2] },
        }
    }

    fn foreground(&self, x: f32, y: f32) -> bool {
        self.n != 36 && (0.0..38.).contains(&(x - self.x)) && (0.0..22.).contains(&(y - self.y))
    }
}

// La passe ci-dessous produit les trois formats réels du moteur. Le motif,
// le déplacement et la profondeur restent synthétiques. Aucun arrêt GPU
// entre cette passe et le FSR.
const DRAW: &str = r#"
struct Frame {
    origin: vec2f, jitter: vec2f, motion: vec2f, frequency: f32, cut: f32
}
@group(0) @binding(0) var<uniform> f: Frame;
struct Targets {
    @location(0) color: vec4f,
    @location(1) velocity: vec2f,
    @builtin(frag_depth) depth: f32,
}
@vertex fn triangle(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let xy = array(vec2f(-1.,-1.), vec2f(3.,-1.), vec2f(-1.,3.))[i];
    return vec4f(xy, 0., 1.);
}
@fragment fn draw(@builtin(position) pos: vec4f) -> Targets {
    let p = pos.xy - f.jitter;
    let uv = p - f.origin;
    let front = f.cut == 0. && all(uv >= vec2f(0.)) && all(uv < vec2f(38.,22.));
    let distance = select(1400., 140., front);
    let depth = (8192. / (8192. - 8.)) * (1. - 8./distance);
    let movement = select(vec2f(0.), f.motion, front);
    var rgb = vec3f(0.08,0.17,0.25);
    if f.cut > 0. { rgb = vec3f(0.02,0.22,0.86); }
    else if front { rgb = vec3f(1.75,0.12,0.04); }
    else if p.y < 21. {
        let wave = 0.36 + 0.17*sin(p.x*f.frequency) + 0.07*cos(p.x*0.3);
        rgb = vec3f(0.07,wave,0.24);
    }
    return Targets(vec4f(rgb,1.), movement, depth);
}
"#;

struct Scene {
    pipeline: RenderPipeline,
    parameters: Buffer,
    group: BindGroup,
    color: Texture,
    depth: Texture,
    motion: Texture,
}

impl Scene {
    fn new(device: &Device) -> Self {
        let texture = |format| {
            device.create_texture(&TextureDescriptor {
                label: None,
                size: Extent3d { width: IN.width, height: IN.height, depth_or_array_layers: 1 },
                dimension: TextureDimension::D2,
                format,
                view_formats: &[],
                mip_level_count: 1,
                sample_count: 1,
                usage: Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING,
            })
        };
        let shader = device
            .create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(DRAW.into()) });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("motif, mouvement et profondeur"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("triangle"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("draw"),
                compilation_options: Default::default(),
                targets: &[Some(Format::Rgba16Float.into()), Some(Format::Rg16Float.into())],
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            depth_stencil: Some(DepthStencilState {
                format: Format::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            cache: None,
            multiview_mask: None,
        });
        let parameters = device.create_buffer(&BufferDescriptor {
            label: None,
            size: 32,
            usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry { binding: 0, resource: parameters.as_entire_binding() }],
        });
        Self {
            pipeline,
            parameters,
            group,
            color: texture(Format::Rgba16Float),
            depth: texture(Format::Depth32Float),
            motion: texture(Format::Rg16Float),
        }
    }

    fn draw(&self, encoder: &mut CommandEncoder, queue: &Queue, frame: &Frame) {
        let values = [
            frame.x,
            frame.y,
            frame.jitter.0,
            frame.jitter.1,
            frame.velocity[0],
            frame.velocity[1],
            frame.frequency,
            if frame.n == 36 { 1.0 } else { 0.0 },
        ];
        queue.write_buffer(&self.parameters, 0, values.map(f32::to_le_bytes).as_flattened());
        let [color, motion, depth] =
            [&self.color, &self.motion, &self.depth].map(|texture| texture.create_view(&Default::default()));
        let attachments = [&color, &motion].map(|view| {
            Some(RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: Operations { load: LoadOp::Clear(Color::TRANSPARENT), store: StoreOp::Store },
            })
        });
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &attachments,
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(Operations { load: LoadOp::Clear(1.), store: StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}
fn half(bytes: &[u8]) -> f32 {
    let bits = u16::from_le_bytes(bytes[..2].try_into().unwrap());
    let exp = (bits >> 10) & 31;
    let mantissa = f32::from(bits & 1023);
    assert!(exp < 31, "NaN ou infini dans le tampon HDR");
    let value = if exp == 0 { mantissa / 16_777_216. } else { (1024. + mantissa) * 2f32.powi(i32::from(exp) - 25) };
    if bits & 0x8000 == 0 { value } else { -value }
}

// Les deux textures sorties de la première passe doivent décrire, pour chaque
// pixel, le plus proche des neuf points échantillonnés dans son voisinage.
fn check_inputs(frame: &Frame, z: &[u8], mv: &[u8], format: Format) {
    let stride = format.block_copy_size(None).unwrap() as usize;
    let len = (IN.width * IN.height) as usize;
    assert_eq!(z.len(), len * 4);
    assert_eq!(mv.len(), len * stride);
    for i in 0..len {
        let x = (i as u32 % IN.width) as f32 + 0.5 - frame.jitter.0;
        let y = (i as u32 / IN.width) as f32 + 0.5 - frame.jitter.1;
        let fg = (-1..=1).any(|dy| (-1..=1).any(|dx| frame.foreground(x + dx as f32, y + dy as f32)));
        let depth = f32::from_le_bytes(z[i * 4..][..4].try_into().unwrap());
        let near = raw_depth(if fg { 140. } else { 1400. });
        assert!((near - depth).abs() < 1e-6, "profondeur image {} pixel {i} attendue {near} lue {depth}", frame.n);
        let data = &mv[i * stride..];
        for axis in 0..2 {
            let value = match format {
                Format::Rg16Float | Format::Rgba16Float => half(&data[2 * axis..]),
                Format::Rg32Float | Format::Rgba32Float => {
                    f32::from_le_bytes(data[4 * axis..][..4].try_into().unwrap())
                }
                _ => panic!("mouvement au format {format:?} inattendu"),
            };
            let expected = if fg { -frame.velocity[axis] } else { 0. };
            assert!(
                (value - expected).abs() < 1e-5,
                "mouvement image {} pixel {i} axe {axis} attendu {expected} lu {value}",
                frame.n
            );
        }
    }
}

#[derive(Default)]
struct Stats {
    initial: Vec<u8>,
    max_center_delta: f32,
    max_wrong: usize,
    max_ghost: f32,
    worst_cut: f32,
    worst_reset: f32,
    accumulated: Vec<f64>,
    linear: Vec<f64>,
    previous: Vec<[f32; 2]>,
    variation: [f64; 2],
    pairs: usize,
}

impl Stats {
    fn measure(&mut self, frame: &Frame, data: &[u8]) {
        assert_eq!(data.len(), (OUT.width * OUT.height * 8) as usize);
        let (mut area, mut sx, mut sy) = (0usize, 0., 0.);
        let (mut wrong, mut max_ghost, mut error, mut linear, mut samples) = (0, 0f32, 0f64, 0f64, 0.);
        for (i, pixel) in data.as_chunks::<8>().0.iter().enumerate() {
            let [r, g, b, a] = [0, 2, 4, 6].map(|k| half(&pixel[k..]));
            assert!([r, g, b].iter().all(|v| (-0.05..=3.0).contains(v)), "HDR hors plage [{r}, {g}, {b}]");
            assert!((a - 1.).abs() < 0.0001, "alpha {a}");
            if frame.n == 36 {
                self.worst_cut = self.worst_cut.max((r - 0.02).abs()).max((g - 0.22).abs()).max((b - 0.86).abs());
                continue;
            }
            let x = (i as u32 % OUT.width) as f32 + 0.5;
            let y = (i as u32 / OUT.width) as f32 + 0.5;
            let (u, v) = (x / SCALE, y / SCALE);
            if r > 0.85 {
                area += 1;
                sx += x;
                sy += y;
            }
            wrong += usize::from((r > 0.85) != frame.foreground(u, v));
            if v > 24. && ((u - frame.x - 19.).abs() > 21. || (v - frame.y - 11.).abs() > 13.) {
                max_ghost = max_ghost.max((r - 0.08).abs());
            }
            // Bande fixe connue. Le bilinéaire témoin compense aussi le décalage.
            if (4.0..15.).contains(&v) && (5.0..123.).contains(&u) {
                let truth = frame.stripe(u);
                let t = u + frame.jitter.0 - 0.5;
                let x0 = t.floor() + 0.5 - frame.jitter.0;
                let estimate = frame.stripe(x0) * (1. - t.fract()) + frame.stripe(x0 + 1.) * t.fract();
                linear += f64::from((estimate - truth).powi(2));
                error += f64::from((g - truth).powi(2));
                // Écart quadratique entre vues consécutives, sur le motif fixe.
                if frame.n == 17 {
                    self.previous.push([g, estimate]);
                } else if (18..36).contains(&frame.n) {
                    let last = &mut self.previous[samples as usize];
                    self.variation[0] += f64::from((g - last[0]).powi(2));
                    self.variation[1] += f64::from((estimate - last[1]).powi(2));
                    *last = [g, estimate];
                    self.pairs += 1;
                }
                samples += 1.;
            }
        }
        if frame.n == 36 {
            return;
        }
        assert!(area > 0);
        let pos = (sx / area as f32 - SCALE * (frame.x + 19.)).hypot(sy / area as f32 - SCALE * (frame.y + 11.));
        self.max_center_delta = self.max_center_delta.max(pos);
        self.max_wrong = self.max_wrong.max(wrong);
        self.max_ghost = self.max_ghost.max(max_ghost);
        if frame.n == 0 {
            self.initial.extend(data);
        }
        if frame.n == 37 {
            for (a, b) in data.as_chunks::<2>().0.iter().zip(self.initial.as_chunks::<2>().0.iter()) {
                self.worst_reset = self.worst_reset.max((half(a) - half(b)).abs());
            }
        }
        if (18..36).contains(&frame.n) {
            self.accumulated.push((error / samples).sqrt());
            self.linear.push((linear / samples).sqrt());
        }
        if matches!(frame.n, 0 | 17 | 18 | 35 | 37) {
            println!(
                "vue {} centre Δ {pos:.3} px · désaccords {wrong} · fond Δ {max_ghost:.5} · RMSE {:.6} (bil. {:.6})",
                frame.n,
                (error / samples).sqrt(),
                (linear / samples).sqrt()
            );
        }
    }

    fn finish(&self) {
        let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
        println!(
            "Centre Δ max {:.4} px · masque {}/{} au pire · fond Δ max {:.6}",
            self.max_center_delta,
            self.max_wrong,
            OUT.width * OUT.height,
            self.max_ghost
        );
        println!("Coupure Δ max {:.6} · retour après reset Δ max {:.6}", self.worst_cut, self.worst_reset);
        println!(
            "Bande fixe sur 18 vues · RMSE moyenne {:.6} · bilinéaire {:.6}",
            mean(&self.accumulated),
            mean(&self.linear)
        );
        let delta = self.variation.map(|e| (e / self.pairs as f64).sqrt());
        println!("Bande fixe · variation temporelle RMS {:.6} · bilinéaire {:.6}", delta[0], delta[1]);
        assert!(self.max_center_delta < 1.7 && self.max_wrong < 320);
        assert!(self.max_ghost < 0.1 && self.worst_cut < 0.01 && self.worst_reset < 0.01);
        println!(
            "FSR 3.1.4 · {FRAMES} sorties HDR · {} profondeurs et couples de mouvements relus",
            IN.width * IN.height * FRAMES as u32
        );
    }
}

pub(crate) fn run(device: &Device, queue: &Queue, cases: &[(f32, &str)]) {
    let (bridge, backend_interface) = ffx::ffx_get_interface_wgpu(device);
    let mut context = FfxFsr3UpscalerContext::default();
    let desc = FfxFsr3UpscalerContextDescription {
        max_render_size: IN,
        max_upscale_size: OUT,
        flags: FFX_FSR3UPSCALER_ENABLE_HIGH_DYNAMIC_RANGE | FFX_FSR3UPSCALER_ENABLE_AUTO_EXPOSURE,
        fp_message: None,
        backend_interface,
    };
    ffx_fsr3_upscaler_context_create(&mut context, &desc).unwrap();
    let shared = ffx_fsr3_upscaler_get_shared_resource_descriptions(&context).unwrap();
    let alloc = |spec: FfxCreateResourceDescription| {
        bridge.borrow().ffx_create_texture_wgpu(FfxEffect::Fsr3Upscaler, &spec).unwrap()
    };
    let dz = alloc(shared.dilated_depth.clone());
    let dm = alloc(shared.dilated_motion_vectors.clone());
    let prev = alloc(shared.reconstructed_prev_nearest_depth.clone());
    let scene = Scene::new(device);
    let output = device.create_texture(&TextureDescriptor {
        label: Some("FSR 3.1.4"),
        size: Extent3d { width: OUT.width, height: OUT.height, depth_or_array_layers: 1 },
        dimension: TextureDimension::D2,
        format: Format::Rgba16Float,
        view_formats: &[],
        mip_level_count: 1,
        sample_count: 1,
        usage: Usage::STORAGE_BINDING | Usage::COPY_SRC | Usage::COPY_DST | Usage::TEXTURE_BINDING,
    });
    let phases = ffx_fsr3_upscaler_get_jitter_phase_count(IN.width as i32, OUT.width as i32);
    assert_eq!(phases, 18);
    println!(
        "Entrée {}×{} · sortie {}×{} · {phases} phases · mouvement {:?}",
        IN.width,
        IN.height,
        OUT.width,
        OUT.height,
        dm.format()
    );
    for &(frequency, option) in cases {
        println!("Fréquence {frequency} rad/px · {option}");
        let mut stats = Stats::default();
        for n in 0..FRAMES {
            let frame = Frame::new(n, phases, frequency);
            let mut encoder = device.create_command_encoder(&Default::default());
            scene.draw(&mut encoder, queue, &frame);
            let mut args = FfxFsr3UpscalerDispatchDescription {
                render_size: IN,
                upscale_size: OUT,
                frame_time_delta: 1000. / 60.,
                pre_exposure: 1.,
                camera_near: NEAR,
                camera_far: FAR,
                camera_fov_angle_vertical: 1.,
                view_space_to_meters_factor: 1. / 69.99,
                jitter_offset: FfxFloatCoords2D { x: frame.jitter.0, y: frame.jitter.1 },
                motion_vector_scale: FfxFloatCoords2D { x: -(IN.width as f32), y: -(IN.height as f32) },
                reset: option == "sans-historique" || matches!(n, 0 | 36 | 37),
                enable_sharpening: option == "rcas",
                sharpness: 0.25,
                ..Default::default()
            };
            {
                let mut b = bridge.borrow_mut();
                let rd = FFX_RESOURCE_STATE_COMPUTE_READ;
                let wr = FFX_RESOURCE_STATE_UNORDERED_ACCESS;
                args.command_list = b.ffx_get_command_list_wgpu(encoder);
                args.color = b.ffx_get_resource_wgpu(&scene.color, "couleur", rd);
                args.depth = b.ffx_get_resource_wgpu(&scene.depth, "profondeur", rd);
                args.motion_vectors = b.ffx_get_resource_wgpu(&scene.motion, "mouvement", rd);
                args.output = b.ffx_get_resource_wgpu(&output, "sortie", wr);
                let mut register = |texture, desc: &FfxCreateResourceDescription| {
                    b.ffx_get_described_resource_wgpu(texture, desc.resource_description, desc.name, wr)
                };
                args.dilated_depth = register(&dz, &shared.dilated_depth);
                args.dilated_motion_vectors = register(&dm, &shared.dilated_motion_vectors);
                args.reconstructed_prev_nearest_depth = register(&prev, &shared.reconstructed_prev_nearest_depth);
            }
            let result = ffx_fsr3_upscaler_context_dispatch(&mut context, &args);
            if let Some(err) = bridge.borrow_mut().take_job_error() {
                panic!("vue {n} · {err:?}");
            }
            result.unwrap();
            let mut encoder = bridge.borrow_mut().ffx_take_command_list_wgpu(args.command_list).unwrap();
            let reads = [&output, &dz, &dm].map(|t| Readback::texture(device, &mut encoder, t, 0));
            queue.submit([encoder.finish()]);
            let data = Readback::read_all(device, reads.into());
            check_inputs(&frame, &data[1], &data[2], dm.format());
            stats.measure(&frame, &data[0]);
        }
        stats.finish();
    }
    ffx_fsr3_upscaler_context_destroy(&mut context).unwrap();
}

fn main() {
    let mut options = InstanceDescriptor::new_without_display_handle();
    options.backends = Backends::VULKAN;
    let instance = Instance::new(options);
    let Ok(adapter) = block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("Repli · essai non exécuté, Vulkan indisponible");
        return;
    };
    let Some(auto) = ffx::features_for(adapter.features()) else {
        eprintln!("Repli · essai non exécuté, données flottantes non filtrables");
        return;
    };
    let features = match std::env::args().nth(1).as_deref() {
        Some("core") => ffx::core_required_features(),
        Some("formats") => ffx::sdk_formats_required_features(),
        Some("fp16") => ffx::required_features() | Features::SHADER_F16,
        Some("sansgroupe") => ffx::required_features() - Features::SUBGROUP,
        None | Some("auto") => auto,
        Some(other) => panic!("option inconnue {other}"),
    };
    let count = ffx::storage_textures_per_stage(FfxEffect::Fsr3Upscaler).unwrap();
    if !adapter.features().contains(features) || count > adapter.limits().max_storage_textures_per_shader_stage {
        eprintln!("Repli · essai non exécuté, prérequis FSR indisponibles");
        return;
    }
    println!("{} · {:?} · {features:?}", adapter.get_info().name, ffx::resource_set(features));
    let desc = DeviceDescriptor {
        required_features: features,
        required_limits: Limits { max_storage_textures_per_shader_stage: count, ..Default::default() },
        ..Default::default()
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&desc)) else {
        eprintln!("Repli · essai non exécuté, création du périphérique refusée");
        return;
    };
    match std::env::args().nth(2).as_deref() {
        Some("banc") => {
            let mut cases = Vec::new();
            for mode in ["normal", "rcas"] {
                cases.extend([0.72, 1.23, 1.81, 2.42, 2.94].map(|f| (f, mode)));
            }
            cases.push((1.81, "sans-historique"));
            run(&device, &queue, &cases);
        }
        None => run(&device, &queue, &[(1.81, "normal")]),
        Some(other) => panic!("option inconnue {other}"),
    }
}
