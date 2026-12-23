//! Vérifier que le même périphérique et la même file Vulkan supportent à la fois
//! la compression BC utilisée par le moteur, les requêtes de rayons et FSR 3.
#[allow(dead_code)]
#[path = "fsr_sequence.rs"]
mod fsr;
#[allow(dead_code)]
#[path = "../soleil/soleil.rs"]
mod sun;

use pollster::block_on;
use sp_fidelity::types::FfxEffect;
use sp_fidelity_wgpu as ffx;
use wgpu::*;

fn main() {
    let mut options = InstanceDescriptor::new_without_display_handle();
    options.backends = Backends::VULKAN;
    let instance = Instance::new(options);
    let Ok(adapter) = block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("Repli · Vulkan indisponible. Essai commun non exécuté.");
        return;
    };
    let Some(auto) = ffx::features_for(adapter.features()) else {
        eprintln!("Repli · prérequis FSR absents. Essai commun non exécuté.");
        return;
    };
    let features = auto | Features::TEXTURE_COMPRESSION_BC | Features::EXPERIMENTAL_RAY_QUERY;
    let caps = adapter.limits();
    let mut limits = Limits::default().using_acceleration_structure_values(caps.clone());
    limits.max_storage_textures_per_shader_stage = ffx::storage_textures_per_stage(FfxEffect::Fsr3Upscaler).unwrap();
    if !adapter.features().contains(features)
        || !limits.check_limits(&caps)
        || caps.max_blas_geometry_count == 0
        || caps.max_blas_primitive_count == 0
        || caps.max_tlas_instance_count < 2
        || caps.max_acceleration_structures_per_shader_stage == 0
    {
        eprintln!("Repli · capacités insuffisantes pour l’essai commun.");
        return;
    }
    println!("Vulkan · {} · {features:?}", adapter.get_info().name);
    let request = DeviceDescriptor {
        required_features: features,
        required_limits: limits,
        // SAFETY: cet essai se limite aux requêtes expérimentales sur deux
        // instances synthétiques dont toutes les plages sont connues.
        experimental_features: unsafe { ExperimentalFeatures::enabled() },
        ..Default::default()
    };
    let Ok((device, queue)) = block_on(adapter.request_device(&request)) else {
        eprintln!("Repli · création du périphérique refusée. Essai commun non exécuté.");
        return;
    };
    sun::test(&device, &queue);
    fsr::run(&device, &queue, &[(1.81, "normal"), (1.81, "rcas")]);
    sun::test(&device, &queue);
    println!("Fin · deux passages de rayons et 76 images FSR sur un seul périphérique.");
}
