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

// Drifting cloud shadows matching `ground.wesl`; integer multiples of 2*pi/256 keep origin shifts seamless.
fn cloud_shadow(p: vec2<f32>, t: f32) -> f32 {
    let q = p * (6.2831853 / 256.0) + t * vec2<f32>(0.042, 0.018);
    let c1 = sin(q.x + cos(q.y + 0.7)) * cos(q.y - sin(q.x));
    let c2 = sin(q.x * 2.0 - q.y + 1.3) * 0.45;
    let cover = smoothstep(0.10, 0.85, 0.5 + 0.5 * (c1 * 0.75 + c2 * 0.45));
    return mix(1.0, 0.84, cover);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let p = in.world_position.xz;
    // Subtle asphalt repair patches and surface wear visible even on dry sunny days.
    let patch_macro = hollows(p / 16.0, 16.0);
    let patch_detail = hollows(p / 4.0, 64.0);
    let patch_mask = smoothstep(0.62, 0.70, patch_macro) * smoothstep(0.32, 0.65, patch_detail);
    let wear = mix(0.95, 1.04, patch_detail) * mix(1.0, 0.88, patch_mask);
    let c_shade = cloud_shadow(p, globals.time);
    pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * wear * c_shade, pbr_input.material.base_color.a);
    pbr_input.material.perceptual_roughness = clamp(pbr_input.material.perceptual_roughness + mix(-0.06, 0.06, patch_detail) - 0.05 * patch_mask, 0.08, 1.0);

    if water.x > 0.0 {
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
        // Grazing-angle Fresnel sheen boosts wet road / puddle reflections at zero extra draw calls.
        let view_dir = normalize(view.world_position - in.world_position.xyz);
        let fresnel = pow(1.0 - clamp(dot(pbr_input.N, view_dir), 0.0, 1.0), 4.0);
        let sheen = fresnel * (0.14 * water.x + 0.45 * puddle);
        pbr_input.material.reflectance = min(pbr_input.material.reflectance + vec3<f32>(0.35 * puddle), vec3<f32>(1.0));
        pbr_input.material.emissive = vec4<f32>(pbr_input.material.emissive.rgb + vec3<f32>(0.09, 0.11, 0.15) * sheen, pbr_input.material.emissive.a);
    }

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    out.color = mist_over(out.color, in.world_position.xyz, mist);
    return out;
}
