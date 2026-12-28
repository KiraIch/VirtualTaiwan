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
    // Dual-component Mie solar aureole, tight core glare, and faint chromatic scattering ring.
    let aureole = vec3<f32>(1.0, 0.86, 0.66) * pow(near, 10.0) * 0.16 * sky.sun.w;
    let core_glare = vec3<f32>(1.0, 0.96, 0.88) * pow(near, 96.0) * 1.10 * sky.sun.w;
    let ring = exp(-pow((near - 0.96) * 48.0, 2.0)) * vec3<f32>(1.0, 0.72, 0.45) * 0.08 * sky.sun.w;
    // Faint Milky Way band visible only in clear dark night skies.
    var milky = vec3<f32>(0.0);
    let dark_sky = (1.0 - smoothstep(0.0, 0.01, sky.sun.w)) * (1.0 - smoothstep(0.035, 0.06, dot(sky.horizon.rgb, vec3<f32>(0.21, 0.72, 0.07))));
    if dark_sky > 0.01 && up > 0.18 {
        let band_coord = dir.x * 0.74 - dir.z * 0.48 + (dir.y - 0.62) * 0.47;
        let band = exp(-band_coord * band_coord * 28.0) * smoothstep(0.18, 0.42, up);
        let rift = 0.65 + 0.35 * sin(dir.x * 11.0 + dir.z * 9.0 + sin(dir.y * 14.0) * 1.5);
        let dust = 0.78 + 0.22 * cos(dir.z * 23.0 - dir.x * 19.0 + dir.y * 17.0);
        milky = vec3<f32>(0.010, 0.012, 0.020) * band * rift * dust * dark_sky;
    }
    return vec4<f32>(gradient + glow + aureole + core_glare + ring + milky, 1.0);
}
