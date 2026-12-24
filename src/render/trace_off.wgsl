// Le même shader sans rayons : ces noms existent, et rien ne les appelle.
const RAYS: bool = false;
fn seed_rays(pixel: vec2<f32>) {}
fn sun_ray(world: vec3<f32>, n: vec3<f32>) -> f32 { return 1.0; }
fn lamp_ray(lamp: vec3<f32>, world: vec3<f32>, n: vec3<f32>, lift: f32) -> f32 { return 1.0; }
fn polished(world: vec3<f32>, n: vec3<f32>, way: vec3<f32>, rough: f32, dull: vec3<f32>) -> vec3<f32> { return dull; }
fn seen_along(start: vec3<f32>, way: vec3<f32>, spread: f32, room: vec3<f32>) -> vec4<f32> { return vec4<f32>(room, 0.0); }
