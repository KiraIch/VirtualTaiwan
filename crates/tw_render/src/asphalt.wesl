// Carriageways: the standard material with puddles that fill the hollows of the road in the rain.
// Positions repeat every 256 m, the step in which the origin moves.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::{globals, view},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;
import package::mist::mist_over;

// x = fill level of the puddles, y = strength of the falling rain.
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> water: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var<uniform> mist: vec4<f32>;

fn lattice(c: vec2<f32>, period: f32) -> f32 {
    let q = c - period * floor(c / period);
    let r = fract(q * vec2<f32>(0.1031, 0.1130));
    let s = r + dot(r, r.yx + 33.33);
    return fract((s.x + s.y) * s.x * 7.31);
}

fn hollows(p: vec2<f32>, period: f32) -> f32 {
    let c = floor(p);
    let f = p - c;
    let u = f * f * (3.0 - 2.0 * f);
    let south = mix(lattice(c, period), lattice(c + vec2<f32>(1.0, 0.0), period), u.x);
    let north = mix(lattice(c + vec2<f32>(0.0, 1.0), period), lattice(c + vec2<f32>(1.0, 1.0), period), u.x);
    return mix(south, north, u.y);
}

// Slope of the ring that a drop leaves in its half-meter cell.
fn ring(p: vec2<f32>) -> vec2<f32> {
    let c = floor(p * 2.0);
    let h = lattice(c, 512.0);
    let age = fract(globals.time * 1.4 + h);
    let d = fract(p * 2.0) - vec2<f32>(0.35 + 0.3 * h, 0.65 - 0.3 * h);
    let r = max(length(d), 1e-3);
    let off = (r - age * 0.34) * 26.0;
    return d / r * sin(off * 2.2) * exp(-off * off) * (1.0 - age);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    if water.x > 0.0 {
        let p = in.world_position.xz;
        let depth = 0.68 * hollows(p / 8.0, 32.0) + 0.32 * hollows(p / 2.0, 128.0);
        let level = 1.0 - 0.58 * water.x;
        // Slopes drain, and so does the crown of the road.
        let flat_ground = smoothstep(0.985, 0.998, normalize(in.world_normal).y);
        let puddle = smoothstep(level, level + 0.07, depth) * flat_ground;
        pbr_input.material.perceptual_roughness = mix(pbr_input.material.perceptual_roughness, 0.07, puddle);
        pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * mix(1.0, 0.5, puddle), pbr_input.material.base_color.a);
        let near = 1.0 - smoothstep(12.0, 30.0, distance(in.world_position.xyz, view.world_position));
        let drops = ring(p) * water.y * 0.35 * near;
        pbr_input.N = normalize(mix(pbr_input.N, normalize(vec3<f32>(drops.x, 1.0, drops.y)), puddle));
    }

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    out.color = mist_over(out.color, in.world_position.xyz, mist);
    return out;
}
