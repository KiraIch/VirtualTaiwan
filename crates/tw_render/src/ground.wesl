// Terrain: the standard material in the mist. Steep slopes take their texture from the side, where the usual
// projection from above would stretch it.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::globals,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;
import package::mist::mist_over;

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> mist: vec4<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var grain_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var grain_sampler: sampler;

// Divides 256 m, the step in which the origin moves.
const REPEAT_M: f32 = 12.8;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let p = in.world_position.xyz / REPEAT_M;
    let dx = dpdx(p);
    let dy = dpdy(p);
    let n = abs(normalize(in.world_normal));
    let steep = 1.0 - smoothstep(0.66, 0.84, n.y);
    if steep > 0.0 {
        let east = textureSampleGrad(grain_texture, grain_sampler, p.zy, dx.zy, dy.zy).rgb;
        let north = textureSampleGrad(grain_texture, grain_sampler, p.xy, dx.xy, dy.xy).rgb;
        let side = mix(north, east, smoothstep(0.35, 0.65, n.x / max(n.x + n.z, 1e-4)));
        pbr_input.material.base_color = vec4<f32>(mix(pbr_input.material.base_color.rgb, in.color.rgb * side, steep), 1.0);
    }

    // Swash on beaches. The sea is a flat plane at 0 without any knowledge of the shore, so the foam that runs up
    // belongs to the ground. Vertex alpha falls towards the sea, see `tile_mesh::ground`.
    let height = in.world_position.y;
    if in.color.a < 0.98 && height < 0.9 && height > -0.3 {
        let wide = textureSampleGrad(grain_texture, grain_sampler, p.xz * 0.25, dx.xz * 0.25, dy.xz * 0.25).g;
        let fine = textureSampleGrad(grain_texture, grain_sampler, p.zx, dx.zx, dy.zx).g;
        let reach = 0.22 + 0.42 * (0.5 + 0.5 * sin(globals.time * 0.7 + wide * 25.0));
        let edge = smoothstep(reach - 0.35, reach - 0.05, height) * (1.0 - smoothstep(reach - 0.04, reach, height));
        let foam = max(edge, 1.0 - smoothstep(0.0, 0.2, height)) * (0.55 + 0.45 * smoothstep(0.3, 0.7, fine)) * smoothstep(0.0, 0.12, 1.0 - in.color.a);
        // Sand stays dark up to the highest waves.
        let wet = (1.0 - smoothstep(0.55, 0.85, height)) * smoothstep(0.0, 0.12, 1.0 - in.color.a);
        let sand = pbr_input.material.base_color.rgb * mix(1.0, 0.6, wet);
        pbr_input.material.base_color = vec4<f32>(mix(sand, vec3<f32>(0.86, 0.89, 0.90), foam), 1.0);
    }

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    out.color = mist_over(out.color, in.world_position.xyz, mist);
    return out;
}
