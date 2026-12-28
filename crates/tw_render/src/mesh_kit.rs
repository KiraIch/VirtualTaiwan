//! CPU mesh builder used by every procedural model: merged, vertex-coloured, indexed geometry.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{AttributeQuantization, Indices, MeshAttributeCompressionFlags, MeshCompressionArgs, PrimitiveTopology};
use bevy::prelude::*;

/// Linear RGBA vertex color from 8-bit sRGB.
pub fn rgb(c: [u8; 3]) -> [f32; 4] {
    let l = Color::srgb_u8(c[0], c[1], c[2]).to_linear();
    [l.red, l.green, l.blue, 1.0]
}

pub fn shade(c: [f32; 4], k: f32) -> [f32; 4] {
    [c[0] * k, c[1] * k, c[2] * k, c[3]]
}

#[derive(Default, Clone, Debug)]
pub struct MeshBuf {
    pub pos: Vec<[f32; 3]>,
    pub nor: Vec<[f32; 3]>,
    pub uv: Vec<[f32; 2]>,
    pub col: Vec<[f32; 4]>,
    /// Filled only by [`MeshBuf::quad_uv`]; meshes mixing both must not use normal maps.
    pub tan: Vec<[f32; 4]>,
    pub idx: Vec<u32>,
}

impl MeshBuf {
    pub fn is_empty(&self) -> bool {
        self.idx.is_empty()
    }

    pub fn triangles(&self) -> usize {
        self.idx.len() / 3
    }

    pub fn vertex(&mut self, p: Vec3, n: Vec3, uv: [f32; 2], c: [f32; 4]) -> u32 {
        self.pos.push(p.to_array());
        self.nor.push(n.to_array());
        self.uv.push(uv);
        self.col.push(c);
        (self.pos.len() - 1) as u32
    }

    pub fn tri(&mut self, a: u32, b: u32, c: u32) {
        self.idx.extend_from_slice(&[a, b, c]);
    }

    /// Flat triangle, counter-clockwise seen from outside.
    pub fn flat_tri(&mut self, a: Vec3, b: Vec3, c: Vec3, col: [f32; 4]) {
        let n = (b - a).cross(c - a).normalize_or(Vec3::Y);
        let i = self.vertex(a, n, [a.x, a.z], col);
        self.vertex(b, n, [b.x, b.z], col);
        self.vertex(c, n, [c.x, c.z], col);
        self.tri(i, i + 1, i + 2);
    }

    /// Flat quad `a b c d` counter-clockwise seen from outside.
    pub fn quad(&mut self, q: [Vec3; 4], col: [f32; 4]) {
        let n = (q[1] - q[0]).cross(q[3] - q[0]).try_normalize().unwrap_or_else(|| (q[2] - q[1]).cross(q[0] - q[1]).normalize_or(Vec3::Y));
        let i = self.pos.len() as u32;
        for p in q {
            self.vertex(p, n, [p.x, p.z], col);
        }
        self.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    }

    /// Textured quad with a tangent along `q[0] -> q[1]` and per-corner colors.
    pub fn quad_uv(&mut self, q: [Vec3; 4], uv: [[f32; 2]; 4], col: [[f32; 4]; 4]) {
        let u = (q[1] - q[0]).normalize_or(Vec3::X);
        let n = u.cross(q[3] - q[0]).normalize_or(Vec3::Y);
        let i = self.pos.len() as u32;
        self.tan.resize(self.pos.len(), [1.0, 0.0, 0.0, 1.0]);
        for k in 0..4 {
            self.vertex(q[k], n, uv[k], col[k]);
            // Texture v grows downwards, hence the flipped bitangent.
            self.tan.push([u.x, u.y, u.z, -1.0]);
        }
        self.idx.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    }

    /// Box centered on `c` in x/z with its base at `c.y`; `rot` turns around y. The bottom is left out.
    pub fn block(&mut self, c: Vec3, size: Vec3, rot: f32, top: f32, col: [f32; 4]) {
        let r = Quat::from_rotation_y(rot);
        let (hx, hz) = (size.x * 0.5, size.z * 0.5);
        let p = |x: f32, y: f32, z: f32, k: f32| c + r * Vec3::new(x * hx * k, y * size.y, z * hz * k);
        let b = [p(-1., 0., 1., 1.), p(1., 0., 1., 1.), p(1., 0., -1., 1.), p(-1., 0., -1., 1.)];
        let t = [p(-1., 1., 1., top), p(1., 1., 1., top), p(1., 1., -1., top), p(-1., 1., -1., top)];
        for i in 0..4 {
            let j = (i + 1) % 4;
            self.quad([b[i], b[j], t[j], t[i]], col);
        }
        self.quad([t[0], t[1], t[2], t[3]], col);
    }

    /// Prism with `sides` faces; smooth normals from 8 sides upwards.
    pub fn column(&mut self, c: Vec3, d: [f32; 2], h: f32, sides: usize, top: f32, col: [f32; 4]) {
        let ring = |k: f32, y: f32, i: usize| {
            let a = (i as f32 + 0.5) / sides as f32 * std::f32::consts::TAU;
            c + Vec3::new(a.sin() * d[0] * 0.5 * k, y, a.cos() * d[1] * 0.5 * k)
        };
        for i in 0..sides {
            let q = [ring(1.0, 0.0, i), ring(1.0, 0.0, i + 1), ring(top, h, i + 1), ring(top, h, i)];
            if sides >= 8 {
                let s = self.pos.len() as u32;
                for p in q {
                    let n = Vec3::new(p.x - c.x, (1.0 - top) * d[0] * 0.5 * (d[0] * 0.5 / h.max(0.01)), p.z - c.z).normalize_or(Vec3::Y);
                    self.vertex(p, n, [p.x, p.z], col);
                }
                self.idx.extend_from_slice(&[s, s + 1, s + 2, s, s + 2, s + 3]);
            } else {
                self.quad(q, col);
            }
            if top > 0.02 {
                self.flat_tri(c + Vec3::Y * h, ring(top, h, i), ring(top, h, i + 1), col);
            }
        }
    }

    /// Ellipsoid cap: `from`/`to` are latitudes in -1..=1 of a quarter turn (0..1 = upper half).
    pub fn dome(&mut self, c: Vec3, size: Vec3, from: f32, seg: usize, col: [f32; 4]) {
        let rows = (seg / 2).max(2);
        let base = self.pos.len() as u32;
        for r in 0..=rows {
            let lat = (from + (1.0 - from) * r as f32 / rows as f32) * std::f32::consts::FRAC_PI_2;
            for s in 0..=seg {
                let a = s as f32 / seg as f32 * std::f32::consts::TAU;
                let n = Vec3::new(lat.cos() * a.sin(), lat.sin(), lat.cos() * a.cos());
                let p = c + n * Vec3::new(size.x * 0.5, size.y, size.z * 0.5);
                self.vertex(p, n, [p.x, p.z], shade(col, 0.82 + 0.18 * n.y.max(0.0)));
            }
        }
        let w = seg as u32 + 1;
        for r in 0..rows as u32 {
            for s in 0..seg as u32 {
                let i = base + r * w + s;
                self.idx.extend_from_slice(&[i, i + 1, i + w + 1, i, i + w + 1, i + w]);
            }
        }
    }

    /// Darkens what is close to the ground, down to `k` at its base: a standing object keeps light off its own foot.
    pub fn ground_occlusion(&mut self, height: f32, k: f32) {
        for (p, c) in self.pos.iter().zip(&mut self.col) {
            let t = (p[1] / height).clamp(0.0, 1.0);
            *c = shade(*c, k + (1.0 - k) * t);
        }
    }

    /// Append `other` transformed.
    pub fn append(&mut self, other: &MeshBuf, at: Vec3, rot: f32, scale: f32, tint: [f32; 3]) {
        let base = self.pos.len() as u32;
        let (s, c) = rot.sin_cos();
        let turn = |p: [f32; 3]| [p[0] * c + p[2] * s, p[1], p[2] * c - p[0] * s];
        for p in &other.pos {
            let q = turn([p[0] * scale, p[1] * scale, p[2] * scale]);
            self.pos.push([q[0] + at.x, q[1] + at.y, q[2] + at.z]);
        }
        self.nor.extend(other.nor.iter().map(|n| turn(*n)));
        self.uv.extend_from_slice(&other.uv);
        self.col.extend(other.col.iter().map(|k| [k[0] * tint[0], k[1] * tint[1], k[2] * tint[2], k[3]]));
        self.idx.extend(other.idx.iter().map(|i| i + base));
    }

    /// Without texture coordinates, for untextured materials.
    pub fn build_plain(mut self) -> Mesh {
        self.uv.clear();
        self.tan.clear();
        self.build()
    }

    /// Normals, tangents and colors are stored compactly: 32 to 36 bytes per vertex instead of 64.
    pub fn build(self) -> Mesh {
        let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        let n = self.pos.len();
        if n > 0 && self.tan.len() == n {
            m.insert_attribute(Mesh::ATTRIBUTE_TANGENT, self.tan);
        }
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.nor);
        if self.uv.len() == n {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uv);
        }
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.col);
        m.insert_indices(if n < 65_536 {
            Indices::U16(self.idx.iter().map(|i| *i as u16).collect())
        } else {
            Indices::U32(self.idx)
        });
        let args = MeshCompressionArgs {
            compress_indices: false,
            // Half floats because tints go beyond 1.
            quantize_attributes: vec![(Mesh::ATTRIBUTE_COLOR.id, AttributeQuantization::Float16)].into(),
            compress_attributes: MeshAttributeCompressionFlags::COMPRESS_NORMAL | MeshAttributeCompressionFlags::COMPRESS_TANGENT,
        };
        // On an error the mesh comes back uncompressed and still draws.
        m.compressed_mesh(&args).unwrap_or_else(|(mesh, _)| mesh)
    }
}

/// Ear-clipping triangulation of a simple counter-clockwise polygon.
pub fn triangulate(poly: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let mut left: Vec<usize> = (0..poly.len()).collect();
    let mut out = Vec::with_capacity(poly.len().saturating_sub(2));
    let cross = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut guard = 0;
    while left.len() > 3 && guard < 4096 {
        guard += 1;
        let n = left.len();
        let ear = (0..n).find(|&i| {
            let (a, b, c) = (left[(i + n - 1) % n], left[i], left[(i + 1) % n]);
            cross(poly[a], poly[b], poly[c]) > 1e-6
                && !left.iter().any(|&k| {
                    k != a
                        && k != b
                        && k != c
                        && cross(poly[a], poly[b], poly[k]) >= 0.0
                        && cross(poly[b], poly[c], poly[k]) >= 0.0
                        && cross(poly[c], poly[a], poly[k]) >= 0.0
                })
        });
        // Degenerate leftovers: clip anything so the loop always ends.
        let i = ear.unwrap_or(0);
        out.push([left[(i + n - 1) % n], left[i], left[(i + 1) % n]]);
        left.remove(i);
    }
    if left.len() == 3 {
        out.push([left[0], left[1], left[2]]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concave_polygons_triangulate_to_their_area() {
        let l = [[0., 0.], [4., 0.], [4., 1.], [1., 1.], [1., 3.], [0., 3.]];
        let area: f32 = triangulate(&l)
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| l[i]);
                0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]))
            })
            .sum();
        assert!((area - 6.0).abs() < 1e-4);
    }

    #[test]
    fn solids_face_outwards() {
        let mut m = MeshBuf::default();
        m.block(Vec3::ZERO, Vec3::splat(2.0), 0.3, 0.8, [1.0; 4]);
        m.column(Vec3::ZERO, [2.0, 2.0], 2.0, 6, 0.9, [1.0; 4]);
        m.dome(Vec3::ZERO, Vec3::splat(2.0), 0.0, 8, [1.0; 4]);
        let center = Vec3::Y * 0.6;
        for t in m.idx.as_chunks::<3>().0 {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(m.pos[i as usize]));
            let n = (b - a).cross(c - a);
            if n.length() > 1e-4 {
                assert!(n.dot((a + b + c) / 3.0 - center) > -1e-3);
            }
        }
    }
}
