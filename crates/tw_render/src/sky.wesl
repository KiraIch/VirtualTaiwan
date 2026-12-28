// Sky dome: gradient from horizon to zenith, dusk glow around the sun and a halo, evaluated per pixel.

import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_view_bindings::view,
};

struct Sky {
    zenith: vec4<f32>,
    horizon: vec4<f32>,
    glow: vec4<f32>,
    // Direction to the sun; w is the strength of the halo.
    sun: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> sky: Sky;

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let dir = normalize(in.world_position.xyz - view.world_position);
    let up = clamp(dir.y, 0.0, 1.0);
    let near = max(dot(dir, sky.sun.xyz), 0.0);
    let gradient = mix(sky.horizon.rgb, sky.zenith.rgb, 1.0 - pow(1.0 - up, 3.2));
    let glow = sky.glow.rgb * pow(near, 5.0) * pow(1.0 - up, 3.0);
    let halo = pow(near, 60.0) * sky.sun.w;
    return vec4<f32>(gradient + glow + halo, 1.0);
}
