// Lamps of all traffic lights of a tile in one mesh. Texture coordinates name a lamp: x is the offset group of
// the junction, y the bit that says whether it is lit; see `signal_lamps.rs`.

import bevy_pbr::render::forward_io::VertexOutput;
@if(VISIBILITY_RANGE_DITHER)
import bevy_pbr::render::pbr_functions::visibility_range_dither;

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> lit: array<vec4<u32>, 16>;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
@if(VISIBILITY_RANGE_DITHER)
    visibility_range_dither(in.position, in.visibility_range_dither);
    let group = min(u32(in.uv.x + 0.5), 15u);
    let bit = u32(in.uv.y + 0.5);
    let word = lit[group][min(bit / 32u, 3u)];
    if ((word >> (bit % 32u)) & 1u) == 0u {
        discard;
    }
    return vec4<f32>(in.color.rgb * 7.5, 1.0);
}
