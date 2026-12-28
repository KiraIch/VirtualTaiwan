// Movement of plain vertex-coloured geometry. The alpha of the vertex color says what a vertex does, because
// all of it is opaque:
//   1            stands still
//   below 1      sways in the wind, the more the lower
//   4 + x        belongs to a wheel around x that rolls
//   14 + x       belongs to a wheel around x that rolls and steers
// The texture coordinates of a wheel are the z of its axle and its radius; see `props::wheel`.

const SWAY_M: f32 = 0.55;

fn sway(world: vec3<f32>, code: f32, time: f32) -> vec3<f32> {
    if code >= 1.0 {
        return world;
    }
    let phase = dot(world.xz, vec2<f32>(0.13, 0.09));
    let gust = 0.6 + 0.4 * sin(time * 0.43 - phase * 0.4);
    let swing = 0.35 + 0.5 * sin(time * 1.6 - phase) + 0.2 * sin(time * 4.1 - phase * 3.1 + world.y);
    return world + vec3<f32>(0.85, -0.12, 0.45) * (swing * gust * (1.0 - code) * SWAY_M);
}

// tag: distance rolled in centimeters in the lower 16 bits, then the steering angle in steps of 0.005 rad as a
// signed byte.
fn rolled(position: vec3<f32>, axle: vec2<f32>, code: f32, tag: u32) -> vec3<f32> {
    if code < 2.0 || tag == 0u {
        return position;
    }
    let steers = code > 9.0;
    let center = vec3<f32>(code - select(4.0, 14.0, steers), axle.y, axle.x);
    return center + turned(position - center, axle.y, steers, tag);
}

fn turned(d: vec3<f32>, radius: f32, steers: bool, tag: u32) -> vec3<f32> {
    let a = -f32(tag & 0xffffu) * 0.01 / max(radius, 0.05);
    var q = vec3<f32>(d.x, d.y * cos(a) - d.z * sin(a), d.y * sin(a) + d.z * cos(a));
    if steers {
        let byte = f32((tag >> 16u) & 0xffu);
        let s = (byte - select(0.0, 256.0, byte > 127.0)) * 0.005;
        q = vec3<f32>(q.x * cos(s) + q.z * sin(s), q.y, q.z * cos(s) - q.x * sin(s));
    }
    return q;
}

fn turned_normal(normal: vec3<f32>, axle: vec2<f32>, code: f32, tag: u32) -> vec3<f32> {
    if code < 2.0 || tag == 0u {
        return normal;
    }
    return turned(normal, axle.y, code > 9.0, tag);
}
