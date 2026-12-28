//! Procedural texture set: albedo, normal, roughness/metal and night-window emission, with mip chains.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use tw_core::pcg_interior::SplitMix64;
use tw_core::world_tile::FacadeStyle;

/// Facade textures show this many window bays and floors before repeating.
pub const FACADE_BAYS: f32 = 4.0;
pub const FACADE_FLOORS: f32 = 4.0;

fn to_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Millions of texels go through this while the program starts, and `powf` is slow in browsers.
fn to_srgb(v: f32) -> u8 {
    const LAST: usize = 8191;
    static TABLE: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| (0..=LAST).map(|i| exact_srgb(i as f32 / LAST as f32)).collect());
    TABLE[((v * LAST as f32 + 0.5) as usize).min(LAST)]
}

fn exact_srgb(v: f32) -> u8 {
    let c = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0 + 0.5) as u8
}

/// Upload RGBA8 texels with a box-filtered mip chain.
pub fn image_with_mips(mut texels: Vec<u8>, w: u32, h: u32, srgb: bool, repeat: bool) -> Image {
    let lut: Vec<f32> = (0..=255u8).map(|v| if srgb { to_linear(v) } else { f32::from(v) / 255.0 }).collect();
    let (mut lw, mut lh, mut start, mut levels) = (w as usize, h as usize, 0usize, 1u32);
    while lw > 1 || lh > 1 {
        let (nw, nh) = ((lw / 2).max(1), (lh / 2).max(1));
        let next = texels.len();
        for y in 0..nh {
            for x in 0..nw {
                let (x1, y1) = ((x * 2 + 1).min(lw - 1), (y * 2 + 1).min(lh - 1));
                let at = |px: usize, py: usize| start + (py * lw + px) * 4;
                let src = [at(x * 2, y * 2), at(x1, y * 2), at(x * 2, y1), at(x1, y1)];
                let mut out = [0u8; 4];
                for (c, o) in out.iter_mut().enumerate() {
                    *o = if c < 3 {
                        let m = src.iter().map(|i| lut[texels[i + c] as usize]).sum::<f32>() * 0.25;
                        if srgb {
                            to_srgb(m)
                        } else {
                            (m * 255.0 + 0.5) as u8
                        }
                    } else {
                        (src.iter().map(|i| u32::from(texels[i + c])).sum::<u32>() / 4) as u8
                    };
                }
                texels.extend_from_slice(&out);
            }
        }
        (lw, lh, start) = (nw, nh, next);
        levels += 1;
    }
    let size = Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
    let mut img = Image::new_fill(size, TextureDimension::D2, &[0; 4], format, RenderAssetUsages::RENDER_WORLD);
    img.texture_descriptor.mip_level_count = levels;
    img.data = Some(texels);
    let mode = if repeat { ImageAddressMode::Repeat } else { ImageAddressMode::ClampToEdge };
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: mode,
        address_mode_v: mode,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    img
}

/// Tileable value noise in 0..1.
pub struct Noise {
    grid: Vec<f32>,
    n: usize,
}

impl Noise {
    pub fn new(n: usize, seed: u64) -> Self {
        let mut rng = SplitMix64::new(seed);
        Self {
            grid: (0..n * n).map(|_| rng.next_f32()).collect(),
            n,
        }
    }

    /// `u`, `v` in texture space (period 1).
    pub fn at(&self, u: f32, v: f32) -> f32 {
        let n = self.n as f32;
        let (x, y) = (u.rem_euclid(1.0) * n, v.rem_euclid(1.0) * n);
        let (x0, y0) = (x as usize % self.n, y as usize % self.n);
        let (x1, y1) = ((x0 + 1) % self.n, (y0 + 1) % self.n);
        let s = |t: f32| t * t * (3.0 - 2.0 * t);
        let (tx, ty) = (s(x.fract()), s(y.fract()));
        let g = |a: usize, b: usize| self.grid[b * self.n + a];
        let a = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * tx;
        let b = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * tx;
        a + (b - a) * ty
    }
}

/// Light that arrives from the six directions +x, -x, +y, -y, +z, -z as a cube map of single texels, 0..=1.
pub fn light_cube(faces: [[f32; 3]; 6]) -> Image {
    use bevy::render::render_resource::{TextureViewDescriptor, TextureViewDimension};
    let texels = faces.iter().flat_map(|c| [to_srgb(c[0].clamp(0.0, 1.0)), to_srgb(c[1].clamp(0.0, 1.0)), to_srgb(c[2].clamp(0.0, 1.0)), 255]).collect();
    let size = Extent3d { width: 1, height: 1, depth_or_array_layers: 6 };
    let mut img = Image::new(size, TextureDimension::D2, texels, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    img.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
    img
}

pub struct TextureSet {
    pub albedo: Image,
    pub normal: Image,
    /// G = roughness, B = metallic.
    pub orm: Image,
    pub emissive: Option<Image>,
}

struct Canvas {
    n: usize,
    albedo: Vec<[f32; 3]>,
    height: Vec<f32>,
    rough: Vec<f32>,
    metal: Vec<f32>,
    glow: Vec<[f32; 3]>,
}

impl Canvas {
    fn new(n: usize, base: [f32; 3], rough: f32) -> Self {
        Self {
            n,
            albedo: vec![base; n * n],
            height: vec![0.0; n * n],
            rough: vec![rough; n * n],
            metal: vec![0.0; n * n],
            glow: vec![[0.0; 3]; n * n],
        }
    }

    /// Rectangle in 0..1 texture space, `v` measured from the bottom.
    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, u0: f32, v0: f32, u1: f32, v1: f32, c: [f32; 3], h: f32, rough: f32, metal: f32, glow: [f32; 3]) {
        let n = self.n as f32;
        let px = |v: f32| (v * n).round().clamp(0.0, n) as usize;
        for y in px(1.0 - v1)..px(1.0 - v0) {
            for x in px(u0)..px(u1) {
                let i = y * self.n + x;
                self.albedo[i] = c;
                self.height[i] = h;
                self.rough[i] = rough;
                self.metal[i] = metal;
                self.glow[i] = glow;
            }
        }
    }

    fn finish(self, strength: f32, glows: bool) -> TextureSet {
        let n = self.n;
        let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let mut albedo = Vec::with_capacity(n * n * 16 / 3);
        let mut normal = Vec::with_capacity(n * n * 16 / 3);
        let mut orm = Vec::with_capacity(n * n * 16 / 3);
        let mut glow = Vec::with_capacity(n * n * 16 / 3);
        for y in 0..n {
            for x in 0..n {
                let i = y * n + x;
                let h = |dx: usize, dy: usize| self.height[((y + dy) % n) * n + (x + dx) % n];
                let v = Vec3::new((h(n - 1, 0) - h(1, 0)) * strength, (h(0, 1) - h(0, n - 1)) * strength, 1.0).normalize();
                // Bevy expects OpenGL-style maps (+y up).
                normal.extend_from_slice(&[b(v.x * 0.5 + 0.5), b(v.y * 0.5 + 0.5), b(v.z * 0.5 + 0.5), 255]);
                let c = self.albedo[i];
                albedo.extend_from_slice(&[b(c[0]), b(c[1]), b(c[2]), 255]);
                orm.extend_from_slice(&[255, b(self.rough[i]), b(self.metal[i]), 255]);
                let g = self.glow[i];
                glow.extend_from_slice(&[b(g[0]), b(g[1]), b(g[2]), 255]);
            }
        }
        let n = n as u32;
        TextureSet {
            albedo: image_with_mips(albedo, n, n, true, true),
            normal: image_with_mips(normal, n, n, false, true),
            orm: image_with_mips(orm, n, n, false, true),
            emissive: glows.then(|| image_with_mips(glow, n, n, true, true)),
        }
    }
}

/// Facade of four bays by four floors. Wall texels stay near white so vertex colors tint them.
pub fn facade(style: FacadeStyle, n: usize) -> TextureSet {
    let mut rng = SplitMix64::new(0x7a11 + style as u64 * 97);
    let noise = Noise::new(32, 5 + style as u64);
    let fine = Noise::new(96, 9);
    let mut c = Canvas::new(n, [0.9; 3], 0.82);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let i = y * n + x;
            // Weathering: vertical streaks plus grain.
            let streak = noise.at(u * 3.0, v * 0.4) * 0.5 + noise.at(u, v) * 0.5;
            let mut k = 0.80 + 0.14 * streak + 0.06 * fine.at(u * 2.0, v * 2.0);
            let (tu, tv, depth) = match style {
                FacadeStyle::Apartment => (64.0, 96.0, 0.35),
                FacadeStyle::Tower => (24.0, 32.0, 0.25),
                FacadeStyle::Brick => (32.0, 88.0, 0.6),
                FacadeStyle::Metal => (56.0, 1.0, 0.0),
                _ => (8.0, 8.0, 0.5),
            };
            let row = (v * tv).floor();
            let shift = if style == FacadeStyle::Brick { (row % 2.0) * 0.5 } else { 0.0 };
            let (fu, fv) = ((u * tu + shift).fract(), (v * tv).fract());
            let texel = tu / n as f32 * 1.2;
            if style == FacadeStyle::Metal {
                // Corrugated sheet.
                c.height[i] = (fu * std::f32::consts::TAU).sin() * 0.5;
                c.metal[i] = 0.35;
                c.rough[i] = 0.5;
                k *= 0.92 + 0.08 * (fu * std::f32::consts::TAU).sin();
            } else if fu < texel.max(0.05) || fv < (tv / n as f32 * 1.2).max(0.05) {
                k *= 1.0 - depth * 0.35;
                c.height[i] = -0.25;
            } else if style == FacadeStyle::Brick {
                let id = ((u * tu + shift).floor() * 31.0 + row * 17.0).sin() * 43_758.547;
                k *= 0.86 + 0.18 * id.fract().abs();
            }
            c.albedo[i] = [k, k * 0.985, k * 0.965];
        }
    }
    let lit = |rng: &mut SplitMix64, p: f32| -> [f32; 3] {
        if rng.next_f32() > p {
            return [0.0; 3];
        }
        let w = 0.55 + rng.next_f32() * 0.45;
        match rng.gen_range_usize(4) {
            0 => [0.80 * w, 0.90 * w, w],
            1 => [w, 0.86 * w, 0.60 * w],
            _ => [w, 0.74 * w, 0.42 * w],
        }
    };
    let glass = |rng: &mut SplitMix64| {
        let g = 0.07 + rng.next_f32() * 0.09;
        [g * 0.8, g, g * 1.18]
    };
    let frame = [0.42, 0.43, 0.44];
    for fl in 0..4 {
        for bay in 0..4 {
            let (u, v, w, h) = (bay as f32 * 0.25, fl as f32 * 0.25, 0.25, 0.25);
            let p = |a: f32| u + w * a;
            let q = |a: f32| v + h * a;
            match style {
                FacadeStyle::Apartment => {
                    let wide = (bay + fl) % 4 != 1;
                    let (a, b) = if wide { (0.12, 0.72) } else { (0.24, 0.58) };
                    c.rect(p(a - 0.03), q(0.27), p(b + 0.03), q(0.80), frame, 0.3, 0.5, 0.4, [0.0; 3]);
                    let g = lit(&mut rng, 0.42);
                    let col = glass(&mut rng);
                    let mid = (a + b) * 0.5;
                    c.rect(p(a), q(0.30), p(mid - 0.012), q(0.77), col, -0.8, 0.12, 0.0, g);
                    c.rect(p(mid + 0.012), q(0.30), p(b), q(0.77), col, -0.8, 0.12, 0.0, g);
                    if rng.next_f32() < 0.45 {
                        // Security grille.
                        for k in 0..7 {
                            let x = a + (b - a) * (k as f32 + 0.5) / 7.0;
                            c.rect(p(x - 0.006), q(0.28), p(x + 0.006), q(0.79), [0.62; 3], 0.9, 0.4, 0.6, [0.0; 3]);
                        }
                        c.rect(p(a), q(0.52), p(b), q(0.54), [0.62; 3], 0.9, 0.4, 0.6, [0.0; 3]);
                    }
                    // Rain stain under the sill.
                    c.rect(p(a), q(0.22), p(b), q(0.27), [0.62, 0.61, 0.58], 0.35, 0.9, 0.0, [0.0; 3]);
                    if wide && rng.next_f32() < 0.5 {
                        c.rect(p(0.78), q(0.34), p(0.96), q(0.56), [0.78, 0.78, 0.75], 1.0, 0.55, 0.1, [0.0; 3]);
                        c.rect(p(0.80), q(0.37), p(0.94), q(0.53), [0.34; 3], 0.7, 0.6, 0.1, [0.0; 3]);
                    }
                }
                FacadeStyle::Tower => {
                    let g = lit(&mut rng, 0.45);
                    if bay % 2 == 0 {
                        // Recessed balcony with a glass balustrade.
                        c.rect(p(0.06), q(0.04), p(0.94), q(0.88), [0.30, 0.30, 0.31], -1.0, 0.8, 0.0, [0.0; 3]);
                        c.rect(p(0.14), q(0.06), p(0.86), q(0.78), glass(&mut rng), -1.2, 0.12, 0.0, g);
                        c.rect(p(0.05), q(0.04), p(0.95), q(0.34), [0.42, 0.50, 0.52], 0.6, 0.15, 0.1, [0.0; 3]);
                        c.rect(p(0.05), q(0.33), p(0.95), q(0.37), [0.75; 3], 0.9, 0.35, 0.6, [0.0; 3]);
                    } else {
                        c.rect(p(0.22), q(0.22), p(0.78), q(0.82), frame, 0.2, 0.5, 0.4, [0.0; 3]);
                        c.rect(p(0.25), q(0.25), p(0.75), q(0.79), glass(&mut rng), -0.7, 0.1, 0.0, g);
                    }
                    c.rect(p(0.0), q(0.94), p(1.0), q(1.0), [0.82; 3], 0.8, 0.8, 0.0, [0.0; 3]);
                }
                FacadeStyle::Glass => {
                    c.rect(p(0.0), q(0.0), p(1.0), q(1.0), [0.36, 0.38, 0.40], 0.4, 0.4, 0.7, [0.0; 3]);
                    for k in 0..2 {
                        let a = k as f32 * 0.5;
                        let g = lit(&mut rng, 0.55);
                        let t = 0.16 + rng.next_f32() * 0.08;
                        c.rect(p(a + 0.02), q(0.24), p(a + 0.48), q(0.98), [t * 0.78, t * 1.02, t * 1.16], -0.2, 0.06, 0.25, g);
                        c.rect(p(a + 0.02), q(0.02), p(a + 0.48), q(0.22), [0.20, 0.25, 0.28], 0.0, 0.12, 0.3, [0.0; 3]);
                    }
                }
                FacadeStyle::Office => {
                    let g = lit(&mut rng, 0.5);
                    c.rect(p(0.0), q(0.32), p(1.0), q(0.80), [0.35; 3], 0.0, 0.5, 0.4, [0.0; 3]);
                    c.rect(p(0.02), q(0.35), p(0.49), q(0.77), glass(&mut rng), -0.9, 0.1, 0.0, g);
                    c.rect(p(0.51), q(0.35), p(0.98), q(0.77), glass(&mut rng), -0.9, 0.1, 0.0, g);
                    c.rect(p(0.0), q(0.80), p(1.0), q(0.84), [0.7; 3], 0.8, 0.85, 0.0, [0.0; 3]);
                }
                FacadeStyle::Brick => {
                    let g = lit(&mut rng, 0.35);
                    c.rect(p(0.24), q(0.20), p(0.76), q(0.84), [0.80, 0.78, 0.72], 0.6, 0.8, 0.0, [0.0; 3]);
                    c.rect(p(0.29), q(0.26), p(0.49), q(0.79), glass(&mut rng), -0.8, 0.15, 0.0, g);
                    c.rect(p(0.51), q(0.26), p(0.71), q(0.79), glass(&mut rng), -0.8, 0.15, 0.0, g);
                }
                FacadeStyle::Metal => {
                    if fl % 2 == 1 {
                        c.rect(p(0.1), q(0.45), p(0.9), q(0.80), frame, 0.6, 0.5, 0.4, [0.0; 3]);
                        let g = lit(&mut rng, 0.2);
                        c.rect(p(0.13), q(0.48), p(0.87), q(0.77), glass(&mut rng), -0.4, 0.2, 0.0, g);
                    }
                }
            }
        }
    }
    c.finish(1.6, true)
}

/// Asphalt with aggregate, patches and hairline cracks. One repeat covers 8 m.
pub fn asphalt(n: usize) -> TextureSet {
    let (big, grain) = (Noise::new(6, 21), Noise::new(n / 2, 22));
    let warp = Noise::new(12, 23);
    let mut c = Canvas::new(n, [0.2; 3], 0.9);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let g = grain.at(u, v);
            let ridge = (warp.at(u, v) - 0.5).abs();
            let crack = if ridge < 0.006 && big.at(u + 0.3, v) > 0.55 { 0.5 } else { 1.0 };
            let k = (0.235 + 0.055 * big.at(u, v) + 0.075 * (g - 0.5)) * crack;
            let i = y * n + x;
            c.albedo[i] = [k, k * 1.005, k * 1.02];
            c.height[i] = g * 0.5 * crack;
            c.rough[i] = 0.84 + 0.1 * g;
        }
    }
    c.finish(0.35, false)
}

/// Interlocking sidewalk pavers; one repeat covers 2.4 m.
pub fn pavers(n: usize) -> TextureSet {
    let noise = Noise::new(24, 31);
    let mut c = Canvas::new(n, [0.6; 3], 0.88);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let row = (v * 8.0).floor();
            let (fu, fv) = ((u * 4.0 + (row % 2.0) * 0.5).fract(), (v * 8.0).fract());
            let id = (((u * 4.0 + (row % 2.0) * 0.5).floor().rem_euclid(4.0) * 7.0 + row * 13.0).sin() * 9_631.7).fract().abs();
            let joint = fu < 0.03 || fv < 0.06;
            let k = if joint { 0.36 } else { 0.55 + 0.12 * id + 0.08 * noise.at(u, v) };
            let i = y * n + x;
            c.albedo[i] = [k, k * 0.97, k * 0.93];
            c.height[i] = if joint { 0.0 } else { 1.0 };
        }
    }
    c.finish(1.2, false)
}

/// Neutral ground detail multiplied with vertex colors; one repeat covers 12 m.
pub fn ground(n: usize) -> Image {
    let (a, b, d) = (Noise::new(10, 41), Noise::new(48, 42), Noise::new(n / 2, 43));
    let mut out = Vec::with_capacity(n * n * 16 / 3);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let k = 0.70 + 0.12 * a.at(u, v) + 0.12 * b.at(u, v) + 0.12 * d.at(u, v);
            out.extend_from_slice(&[(k * 250.0) as u8, (k * 252.0) as u8, (k * 244.0) as u8, 255]);
        }
    }
    image_with_mips(out, n as u32, n as u32, true, true)
}

/// Two octaves of ripples as a tileable normal map.
pub fn water_normal(n: usize) -> Image {
    let (a, b) = (Noise::new(14, 51), Noise::new(40, 52));
    let h = |x: usize, y: usize| {
        let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
        a.at(u, v) * 0.7 + b.at(u, v) * 0.3
    };
    let mut out = Vec::with_capacity(n * n * 16 / 3);
    for y in 0..n {
        for x in 0..n {
            let v = Vec3::new((h((x + n - 1) % n, y) - h((x + 1) % n, y)) * 3.0, (h(x, (y + 1) % n) - h(x, (y + n - 1) % n)) * 3.0, 1.0).normalize();
            out.extend_from_slice(&[((v.x * 0.5 + 0.5) * 255.0) as u8, ((v.y * 0.5 + 0.5) * 255.0) as u8, ((v.z * 0.5 + 0.5) * 255.0) as u8, 255]);
        }
    }
    image_with_mips(out, n as u32, n as u32, false, true)
}

/// Soft cloud alpha map.
pub fn clouds(n: usize) -> Image {
    let layers = [Noise::new(5, 61), Noise::new(11, 62), Noise::new(24, 63), Noise::new(52, 64)];
    let mut out = Vec::with_capacity(n * n * 16 / 3);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let d = layers.iter().zip([0.5, 0.27, 0.15, 0.08]).map(|(l, w)| l.at(u, v) * w).sum::<f32>();
            let a = ((d - 0.50) / 0.22).clamp(0.0, 1.0);
            let s = 255.0 - 40.0 * a;
            out.extend_from_slice(&[s as u8, s as u8, (s + 6.0).min(255.0) as u8, (a * a * (3.0 - 2.0 * a) * 230.0) as u8]);
        }
    }
    image_with_mips(out, n as u32, n as u32, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_chain_has_every_level() {
        let img = image_with_mips(vec![128; 16 * 8 * 4], 16, 8, true, true);
        assert_eq!(img.texture_descriptor.mip_level_count, 5);
        let texels: usize = [(16, 8), (8, 4), (4, 2), (2, 1), (1, 1)].iter().map(|(w, h)| w * h).sum();
        assert_eq!(img.data.unwrap().len(), texels * 4);
    }

    #[test]
    fn facades_have_windows_that_light_up() {
        let t = facade(FacadeStyle::Apartment, 64);
        let glow = t.emissive.unwrap().data.unwrap();
        let lit = glow[..64 * 64 * 4].as_chunks::<4>().0.iter().filter(|p| p[0] > 60).count();
        assert!(lit > 40 && lit < 64 * 64 / 2, "{lit}");
    }

    #[test]
    fn the_srgb_table_agrees_with_the_formula() {
        assert!((0..=255u8).all(|v| to_srgb(to_linear(v)) == v));
        assert!((0..=100_000).map(|i| i as f32 / 100_000.0).all(|v| to_srgb(v).abs_diff(exact_srgb(v)) <= 1));
        assert_eq!((to_srgb(-0.1), to_srgb(1.2)), (0, 255));
    }
}
