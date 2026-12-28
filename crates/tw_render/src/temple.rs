//! Neighbourhood temples (廟宇): swallowtail roof, painted porch and red lanterns on a mapped building.

use bevy::prelude::*;
use tw_core::road_graph::polygon_signed_area;
use tw_core::road_surface::on_carriageway;
use tw_core::world_tile::WorldTile;

use crate::cockpit::beam;
use crate::mesh_kit::{rgb, shade, MeshBuf};
use crate::props::swallowtail_roof;
use crate::tile_mesh::{v3, TileGeometry};

const TILE: [u8; 3] = [206, 112, 38];
const RED: [u8; 3] = [168, 40, 30];
const LANTERN: [f32; 4] = [0.95, 0.07, 0.03, 1.0];

/// Roof with coloured dragons on its ridge, front towards +z.
fn roof(w: f32, d: f32, h: f32) -> MeshBuf {
    let mut m = MeshBuf::default();
    swallowtail_roof(&mut m, Vec3::ZERO, Vec3::new(w, h, d), 0.72, rgb(TILE));
    for s in [-1.0f32, 1.0] {
        let end = Vec3::new(s * w * 0.36, h * 1.02, 0.0);
        // Tips of the ridge sweep up, a dragon crawls towards the middle.
        beam(&mut m, end, end + Vec3::new(s * w * 0.09, h * 0.42, 0.0), 0.16, 0.2, rgb([196, 70, 44]));
        let mut p = end;
        for i in 0..5 {
            let q = end - Vec3::X * s * w * 0.05 * (i + 1) as f32 + Vec3::Y * (0.25 + 0.25 * f32::from(i % 2 == 0));
            beam(&mut m, p, q, 0.16, 0.2, rgb([[52, 146, 116], [222, 176, 60]][i % 2]));
            p = q;
        }
    }
    m.dome(Vec3::new(0.0, h * 1.05, 0.0), Vec3::new(0.5, 0.5, 0.5), 0.0, 8, rgb([230, 84, 50]));
    m
}

/// Decorates building `k`.
pub fn front(t: &WorldTile, k: usize, g: &mut TileGeometry) {
    let (b, ex) = (&t.tile.buildings[k], &t.detail.buildings[k]);
    let n = b.footprint.len();
    let [a, c] = [0, 1].map(|i| b.footprint[(ex.front_edge + i) % n].map(|v| v as f32));
    let len = (c[0] - a[0]).hypot(c[1] - a[1]);
    if len < 3.0 {
        return;
    }
    let along = [(c[0] - a[0]) / len, (c[1] - a[1]) / len];
    let out = [along[1], -along[0]];
    let mid = [(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5];
    // The model's front, +z, looks out of the house.
    let yaw = out[0].atan2(-out[1]);
    let at = |u: f32, o: f32, y: f32| v3(mid[0] + along[0] * u + out[0] * o, mid[1] + along[1] * u + out[1] * o, ex.base_z + y);
    let depth = (polygon_signed_area(&b.footprint).abs() as f32 / len).clamp(3.0, 30.0);
    if ex.height_m < 14.0 {
        g.props.append(&roof(len * 1.14, depth * 1.12, (depth * 0.26).clamp(1.8, 4.5)), at(0.0, -depth * 0.5, ex.height_m), yaw, 1.0, [1.0; 3]);
    }
    let eaves = b.floor_height_m.min(ex.height_m) + 0.35;
    let porch = [3.0f32, 1.8].into_iter().find(|d| (-2..=2).all(|i| !on_carriageway(&t.tile.roads, &t.detail.roads, None, mid[0] + along[0] * len * 0.22 * i as f32 + out[0] * d, mid[1] + along[1] * len * 0.22 * i as f32 + out[1] * d, 0.2)));
    let w = len.min(15.0);
    if let Some(d) = porch {
        g.props.append(&roof(w * 1.12, d + 1.0, 1.7), at(0.0, d * 0.5, eaves), yaw, 1.0, [1.0; 3]);
        let posts = ((w / 3.6) as usize).clamp(2, 5);
        for i in 0..posts {
            let u = -w * 0.44 + w * 0.88 * i as f32 / (posts - 1) as f32;
            g.props.column(at(u, d - 0.3, -0.3), [0.42, 0.42], eaves + 0.3, 8, 1.0, rgb(RED));
            // Golden dragons wind around the pillars.
            for y in 0..5 {
                g.deco.column(at(u, d - 0.3, 0.5 + y as f32 * 0.55), [0.5, 0.5], 0.12, 6, 1.0, rgb([214, 168, 62]));
            }
        }
        beam(&mut g.props, at(-w * 0.5, d - 0.3, eaves - 0.2), at(w * 0.5, d - 0.3, eaves - 0.2), 0.2, 0.5, shade(rgb([40, 120, 104]), 1.0));
    }
    // Without room for a porch the lanterns hang from the wall.
    let d = porch.unwrap_or(0.5);
    let lanterns = ((w / 1.3) as usize).clamp(4, 11);
    for i in 0..lanterns {
        let u = -w * 0.46 + w * 0.92 * i as f32 / (lanterns - 1) as f32;
        g.glow.column(at(u, d + 0.25, eaves - 0.95), [0.44, 0.44], 0.24, 8, 1.35, LANTERN);
        g.glow.column(at(u, d + 0.25, eaves - 0.71), [0.6, 0.6], 0.24, 8, 0.74, LANTERN);
        g.deco.block(at(u, d + 0.25, eaves - 0.47), Vec3::new(0.05, 0.3, 0.05), 0.0, 1.0, rgb([214, 168, 62]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roofs_of_temples_are_wide_and_low() {
        let m = roof(12.0, 8.0, 2.5);
        assert!(m.triangles() < 400, "{}", m.triangles());
        let x = m.pos.iter().map(|p| p[0].abs()).fold(0.0, f32::max);
        assert!(x > 5.9 && x < 7.5, "{x}");
        assert!(m.pos.iter().flatten().all(|v| v.is_finite()));
    }
}
