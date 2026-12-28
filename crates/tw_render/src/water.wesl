// Rivers, lakes and the sea: the standard material with two ripple layers that drift against each other.
// Texture coordinates come from the world position. The origin only ever moves by whole 256 m tiles and both
// periods divide 256 m, so ripples stay in place when it does.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::globals,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;
import package::mist::mist_over;

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var ripple_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var ripple_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var<uniform> mist: vec4<f32>;

const LONG_PERIOD_M: f32 = 32.0;
const SHORT_PERIOD_M: f32 = 12.8;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let p = in.world_position.xz;
    // The clock wraps after an hour: whole turns per hour keep that seamless.
    let hours = globals.time / 3600.0;
    let uv_long = p / LONG_PERIOD_M + fract(hours * vec2<f32>(43.0, 26.0));
    // The second layer is turned by 90 degrees so that both never line up.
    let uv_short = vec2<f32>(-p.y, p.x) / SHORT_PERIOD_M + fract(hours * vec2<f32>(97.0, -71.0));
    let wide = textureSample(ripple_texture, ripple_sampler, uv_long).xyz * 2.0 - 1.0;
    let fine = textureSample(ripple_texture, ripple_sampler, uv_short).xyz * 2.0 - 1.0;
    let slope = vec2<f32>(wide.x, -wide.y) + 0.6 * vec2<f32>(-fine.y, -fine.x);
    pbr_input.N = normalize(vec3<f32>(slope.x, wide.z, slope.y));

    // Vertex alpha grows with the depth, see `tile_mesh::ground`: waves break where the ground comes up.
    let depth = (in.color.a - 0.55) / 0.4;
    if depth < 0.65 {
        let sea = 1.0 - smoothstep(0.2, 0.8, in.world_position.y);
        // Subtle sunlit caustics on shallow riverbeds and coastal flats.
        let c1 = sin(p.x * 1.15 + globals.time * 0.9 + wide.x * 2.4) * cos(p.y * 1.05 - globals.time * 0.7 + fine.y * 2.0);
        let c2 = sin((p.x + p.y) * 0.82 - globals.time * 0.65 + fine.x * 2.1);
        let caustic_net = pow(clamp(0.5 + 0.5 * (c1 + c2 * 0.65), 0.0, 1.0), 4.0);
        let shallow = smoothstep(0.03, 0.14, depth) * (1.0 - smoothstep(0.28, 0.65, depth));
        let caustic = caustic_net * shallow * mix(0.24, 0.12, sea);
        pbr_input.material.base_color = vec4<f32>(pbr_input.material.base_color.rgb + vec3<f32>(0.36, 0.52, 0.48) * caustic, pbr_input.material.base_color.a);

        if depth < 0.3 {
            let beat = 0.5 + 0.5 * sin(globals.time * 0.9 + depth * 26.0 + wide.x * 5.0);
            let foam = (1.0 - smoothstep(0.04, 0.12 + 0.16 * beat, depth)) * smoothstep(-0.05, 0.22, fine.x + 0.6 * wide.y + 0.25 * beat);
            let white = foam * mix(0.35, 0.9, sea);
            pbr_input.material.base_color = mix(pbr_input.material.base_color, vec4<f32>(0.86, 0.89, 0.90, 0.95), white);
            pbr_input.material.perceptual_roughness = mix(pbr_input.material.perceptual_roughness, 0.8, white);
        }
    }

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    out.color = mist_over(out.color, in.world_position.xyz, mist);
    return out;
}
