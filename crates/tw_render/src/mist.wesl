// Mist that lies on low ground and thins out exponentially with height. It is drawn over the distance fog, so
// that valleys fill up while ridges stay clear.

import bevy_pbr::render::mesh_view_bindings::{fog, view};

// The first meters stay clear: nobody notices mist at arm's length.
const CLEAR_M: f32 = 12.0;

// mist: x = density per meter at the bottom, y = height of the bottom, z = height over which it thins out.
fn mist_over(color: vec4<f32>, world: vec3<f32>, mist: vec4<f32>) -> vec4<f32> {
    if mist.x <= 0.0 {
        return color;
    }
    let ray = world - view.world_position;
    let way = max(length(ray) - CLEAR_M, 0.0);
    // Closed form of the density along the ray.
    let start = exp(-clamp((view.world_position.y - mist.y) / mist.z, -0.5, 60.0));
    let rise = clamp(ray.y / mist.z, -40.0, 60.0);
    let mean = select((1.0 - exp(-rise)) / rise, 1.0 - 0.5 * rise, abs(rise) < 0.01);
    let k = 1.0 - exp(-mist.x * way * start * mean);
    // Milky: droplets scatter all colors alike, so the glow of the sky shows only faintly.
    let sky = fog.base_color.rgb;
    let milk = dot(sky, vec3<f32>(0.21, 0.72, 0.07)) * vec3<f32>(1.10, 1.14, 1.20);
    return vec4<f32>(mix(color.rgb, mix(sky, milk, 0.65), 0.94 * k), color.a);
}
