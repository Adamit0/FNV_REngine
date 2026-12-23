// Les voiles : voir `veils.rs`, qui range les angles et les opacités.

fn is_veil(flags: u32) -> bool {
    return (flags >> 16u) != 0u && (flags & FLAG_SKIN) == 0u && (flags & (FLAG_UNLIT | FLAG_PARTICLE)) != 0u;
}

/// Ce qu'il reste d'une nappe vue sous cet angle : `facing` vaut 1 de face et 0 par la tranche.
fn veil_share(flags: u32, facing: f32) -> f32 {
    let start = f32((flags >> 16u) & 31u) / 31.0;
    let stop = f32((flags >> 21u) & 31u) / 31.0;
    let t = clamp((facing - stop) / (start - stop), 0.0, 1.0);
    // Adoucie aux deux bouts : une rampe droite laisse un trait là où elle commence.
    return mix(f32((flags >> 29u) & 7u), f32((flags >> 26u) & 7u), t * t * (3.0 - 2.0 * t)) / 7.0;
}

/// L'effacement d'une nappe contre le décor (`gap`, derrière elle) et contre l'œil (`here`).
fn veil_contact(gap: f32, here: f32, range: f32) -> f32 {
    let behind = clamp(gap / range, 0.0, 1.0);
    let before = clamp(here / (1.5 * range), 0.0, 1.0);
    return behind * behind * (3.0 - 2.0 * behind) * before * before * (3.0 - 2.0 * before);
}
