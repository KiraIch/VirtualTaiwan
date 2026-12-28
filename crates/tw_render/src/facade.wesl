// Facades: the standard material, with the windows of every building switched off one after the other as the
// night goes on, and rooms behind the panes. Whole turns of the texture coordinates tell buildings apart, see
// `tile_mesh::buildings`.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::{globals, view},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;
import package::mist::mist_over;

// x = fraction of the windows that still have their lights on, y = 1 with rooms behind the windows.
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> lights: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var<uniform> mist: vec4<f32>;

// Bays and floors per turn of the texture.
const CELLS: f32 = 4.0;

fn cell_hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1130));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x * 7.31);
}

// Follows the line of sight into a box room behind the cell. `f` is the place in the cell from its lower left
// corner, `ray` the direction to the right, upwards and into the house. Returns the color of what is there and,
// in w, how much of the light of the ceiling lamp it gets.
fn room(cell: vec2<f32>, f: vec2<f32>, ray: vec3<f32>) -> vec4<f32> {
    let a = cell_hash(cell + 91.0);
    let b = cell_hash(cell.yx + 37.0);
    let depth = 1.0 + 0.7 * a;
    let safe = select(ray, vec3<f32>(1e-4), abs(ray) < vec3<f32>(1e-4));
    let tx = (select(0.0, 1.0, safe.x > 0.0) - f.x) / safe.x;
    let ty = (select(0.0, 1.0, safe.y > 0.0) - f.y) / safe.y;
    let tz = depth / max(ray.z, 1e-3);
    let t = min(tz, min(tx, ty));
    let hit = vec3<f32>(f, 0.0) + ray * t;

    let paint = mix(vec3<f32>(0.80, 0.78, 0.72), mix(vec3<f32>(0.62, 0.72, 0.70), vec3<f32>(0.82, 0.66, 0.52), b), 0.55 * a);
    var color = paint * 0.72;
    if t == ty {
        color = select(vec3<f32>(0.86), vec3<f32>(0.40, 0.29, 0.20), ray.y < 0.0);
    } else if t == tz {
        color = paint;
        // Cupboard or sofa in front of the wall, and a door or picture beside it.
        let left = 0.08 + 0.35 * b;
        if hit.x > left && hit.x < left + 0.42 && hit.y < 0.26 + 0.4 * step(0.6, a) {
            color = mix(vec3<f32>(0.30, 0.20, 0.13), vec3<f32>(0.24, 0.30, 0.36), step(0.5, b));
        } else if abs(hit.x - 0.86 + 0.2 * a) < 0.09 && hit.y > 0.45 && hit.y < 0.72 {
            color = vec3<f32>(0.20, 0.26, 0.24);
        }
    }
    let lamp = vec3<f32>(0.5, 0.93, depth * 0.5);
    let away = hit - lamp;
    var light = 0.30 + 1.15 / (1.0 + 5.0 * dot(away, away));
    if ray.y > 0.0 && t == ty && max(abs(away.x), abs(away.z)) < 0.12 {
        light = 3.2;
    }

    // Curtains hang right behind the pane, drawn more or less.
    let drawn = 0.42 * b * step(0.35, a);
    let edge = min(f.x - 0.1, 0.8 - f.x);
    if edge < drawn {
        let folds = 0.82 + 0.18 * sin(f.x * 95.0);
        color = mix(vec3<f32>(0.78, 0.74, 0.66), vec3<f32>(0.52, 0.60, 0.66), step(0.7, a)) * folds;
        light = 0.72;
    }
    return vec4<f32>(color, light);
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let p = in.uv * CELLS;
    let size = fwidth(p);
    let texel = max(size.x, size.y);
    let cell = floor(p);
    let lit = lights.x;
    let is_lit = cell_hash(cell + 512.0) < lit;
    let on = select(0.0, 1.0, is_lit);
    // Windows smaller than a pixel share their average instead of flickering.
    let k = mix(on, lit, smoothstep(0.35, 1.0, texel));
    // Varied interior lamp color temperature: warm tungsten, neutral white, cool fluorescent.
    let temp = cell_hash(cell + 17.0);
    let tint = mix(vec3<f32>(1.12, 0.88, 0.66), vec3<f32>(0.84, 0.96, 1.12), smoothstep(0.25, 0.85, temp));
    var glow = pbr_input.material.emissive.rgb * k * tint;

    // Subtle floor-ledge / window-sill ambient occlusion gradient for architectural depth.
    let ledge_ao = mix(0.86, 1.0, smoothstep(0.0, 0.14, fract(p.y)));
    pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb * ledge_ao, pbr_input.material.base_color.a);

    // Occasional flickering cool blue-white TV glow in unlit rooms at night.
    let is_glass = 1.0 - smoothstep(0.155, 0.20, pbr_input.material.perceptual_roughness);
    if !is_lit && lights.x > 0.05 && is_glass > 0.1 {
        let tv_seed = cell_hash(cell + 211.0);
        if tv_seed > 0.86 {
            let flick = 0.65 + 0.35 * sin(globals.time * (3.2 + tv_seed * 4.0) + tv_seed * 31.0);
            let pulse = 0.75 + 0.25 * cos(globals.time * 9.7 + tv_seed * 17.0);
            glow += vec3<f32>(0.22, 0.38, 0.65) * flick * pulse * is_glass * (1.0 - smoothstep(0.35, 1.0, texel)) * 0.55;
        }
    }

    let n = normalize(in.world_normal);
    let sight = normalize(in.world_position.xyz - view.world_position);

    // Rooms appear once a window covers enough pixels; panes are the smooth parts of the texture.
    let pane = lights.y * (1.0 - smoothstep(0.016, 0.05, texel)) * (1.0 - smoothstep(0.155, 0.19, pbr_input.material.perceptual_roughness));
    if pane > 0.0 {
        // Texture coordinates of walls run to the right as seen from outside.
        let right = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), n) + vec3<f32>(1e-5, 0.0, 0.0));
        let ray = vec3<f32>(dot(sight, right), sight.y, -dot(sight, n));
        let inside = room(cell, vec2<f32>(fract(p.x), 1.0 - fract(p.y)), ray);
        // By day little light gets in, and the pane reflects the street.
        pbr_input.material.base_color = vec4<f32>(mix(pbr_input.material.base_color.rgb, inside.rgb * inside.w * 0.30, 0.8 * pane), pbr_input.material.base_color.a);
        glow = mix(glow, glow * inside.rgb * inside.w * 1.9, pane);
    }

    // Grazing Fresnel reflection on glass panes: sky horizon by day, warm/cyan neon sheen at night.
    if is_glass > 0.01 {
        let fresnel = pow(1.0 - clamp(dot(n, -sight), 0.0, 1.0), 3.0) * is_glass;
        let neon_mix = cell_hash(cell + 73.0);
        let night_refl = mix(vec3<f32>(0.16, 0.10, 0.05), vec3<f32>(0.05, 0.14, 0.18), step(0.55, neon_mix));
        let day_refl = vec3<f32>(0.24, 0.34, 0.46);
        let night_k = smoothstep(0.05, 0.55, lights.x);
        pbr_input.material.emissive = vec4<f32>(glow + mix(day_refl * 0.22, night_refl * 0.42, night_k) * fresnel, pbr_input.material.emissive.a);
    } else {
        pbr_input.material.emissive = vec4<f32>(glow, pbr_input.material.emissive.a);
    }

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    out.color = mist_over(out.color, in.world_position.xyz, mist);
    return out;
}
