//! Desktop vs. WebGPU / Mobile performance and physics tier configuration.

use bevy::prelude::*;

/// Runtime hardware/platform tier determining physics fidelity, view distance, and shadows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PerformanceTier {
    Desktop,
    WebGpu,
    Mobile,
}

impl PerformanceTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::WebGpu => "WebGPU",
            Self::Mobile => "Mobile",
        }
    }

    pub fn detect() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            // Touch-first devices get the mobile tier.
            let touch = web_sys::window()
                .and_then(|w| w.match_media("(pointer: coarse)").ok().flatten())
                .is_some_and(|m| m.matches());
            if touch {
                Self::Mobile
            } else {
                Self::WebGpu
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::Desktop
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Desktop => Self::WebGpu,
            Self::WebGpu => Self::Mobile,
            Self::Mobile => Self::Desktop,
        }
    }
}

/// About 58°.
const FOV: f32 = 58.44 * std::f32::consts::PI / 180.0;

/// Active performance and physics policy resource.
#[derive(Debug, Clone, Resource)]
pub struct TierConfig {
    pub tier: PerformanceTier,
    pub enable_small_prop_rigidbodies: bool,
    pub view_distance_m: f32,
    pub shadow_map_size: usize,
    pub physics_sleep_distance_m: f32,
    pub physics_wake_distance_m: f32,
    /// Tiles around the player with full detail (Chebyshev radius).
    pub near_radius: i32,
    /// Tiles with textured facades and main road markings.
    pub detail_radius: i32,
    /// Tiles with plain building volumes and main roads.
    pub mid_radius: i32,
    /// Tiles that carry the road network of traffic and pedestrians.
    pub traffic_radius: i32,
    /// Reach of the terrain quadtree.
    pub terrain_distance_m: f64,
    /// 0 turns shadows off.
    pub shadow_cascades: usize,
    pub shadow_distance_m: f32,
    pub bloom: bool,
    /// Four samples per pixel.
    pub msaa: bool,
    /// Edges smoothed afterwards, which costs far less fill rate.
    pub fxaa: bool,
    /// Most rendered pixels per CSS pixel in browsers.
    pub render_scale: f32,
    /// Vertical field of view.
    pub fov_rad: f32,
    /// Screen-space ambient occlusion, desktop only. It needs an extra depth pass and excludes multisampling.
    pub ssao: bool,
    /// Rooms behind the windows of the facades.
    pub interior_mapping: bool,
    /// Sign atlas edge in texels.
    pub sign_atlas_px: u32,
    pub facade_px: usize,
    pub traffic_count: usize,
    pub walker_count: usize,
    pub street_lights: usize,
    /// Tile builds running at the same time.
    pub build_slots: usize,
    /// Mesh and texture data handed to the GPU per frame while tiles arrive.
    pub upload_bytes: usize,
}

impl TierConfig {
    pub fn for_tier(tier: PerformanceTier) -> Self {
        match tier {
            PerformanceTier::Desktop => Self {
                tier,
                enable_small_prop_rigidbodies: true,
                view_distance_m: 24_000.0,
                shadow_map_size: 2048,
                physics_sleep_distance_m: 50.0,
                physics_wake_distance_m: 45.0,
                near_radius: 1,
                detail_radius: 3,
                mid_radius: 6,
                traffic_radius: 3,
                terrain_distance_m: 60_000.0,
                shadow_cascades: 3,
                shadow_distance_m: 240.0,
                bloom: true,
                msaa: true,
                fxaa: false,
                render_scale: 2.0,
                fov_rad: FOV,
                ssao: false,
                interior_mapping: true,
                sign_atlas_px: 1024,
                facade_px: 512,
                traffic_count: 90,
                walker_count: 70,
                street_lights: 10,
                build_slots: 5,
                upload_bytes: 3 << 20,
            },
            PerformanceTier::WebGpu => Self {
                tier,
                enable_small_prop_rigidbodies: false,
                view_distance_m: 14_000.0,
                shadow_map_size: 1024,
                physics_sleep_distance_m: 35.0,
                physics_wake_distance_m: 30.0,
                near_radius: 1,
                detail_radius: 1,
                mid_radius: 3,
                traffic_radius: 2,
                terrain_distance_m: 32_000.0,
                shadow_cascades: 2,
                shadow_distance_m: 120.0,
                bloom: true,
                msaa: false,
                fxaa: true,
                render_scale: 1.0,
                fov_rad: FOV,
                ssao: false,
                interior_mapping: false,
                sign_atlas_px: 1024,
                facade_px: 256,
                traffic_count: 44,
                walker_count: 30,
                street_lights: 4,
                build_slots: 1,
                upload_bytes: 1 << 20,
            },
            PerformanceTier::Mobile => Self {
                tier,
                enable_small_prop_rigidbodies: false,
                view_distance_m: 8_000.0,
                shadow_map_size: 512,
                physics_sleep_distance_m: 25.0,
                physics_wake_distance_m: 20.0,
                near_radius: 1,
                detail_radius: 1,
                mid_radius: 2,
                traffic_radius: 2,
                terrain_distance_m: 16_000.0,
                shadow_cascades: 1,
                shadow_distance_m: 70.0,
                bloom: false,
                msaa: false,
                fxaa: true,
                render_scale: 1.0,
                fov_rad: FOV,
                ssao: false,
                interior_mapping: false,
                sign_atlas_px: 512,
                facade_px: 128,
                traffic_count: 24,
                walker_count: 14,
                street_lights: 0,
                build_slots: 1,
                upload_bytes: 768 << 10,
            },
        }
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn set_tier(&mut self, tier: PerformanceTier) {
        *self = Self::for_tier(tier);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_tiers_never_cost_more() {
        let t = [PerformanceTier::Desktop, PerformanceTier::WebGpu, PerformanceTier::Mobile].map(TierConfig::for_tier);
        for w in t.windows(2) {
            assert!(w[1].shadow_map_size < w[0].shadow_map_size);
            assert!(w[1].view_distance_m < w[0].view_distance_m);
            assert!(w[1].mid_radius < w[0].mid_radius);
            assert!(w[1].detail_radius <= w[0].detail_radius && w[1].upload_bytes < w[0].upload_bytes);
            assert!(w[1].traffic_count < w[0].traffic_count);
        }
        assert_eq!(t.each_ref().map(|t| t.msaa), [true, false, false]);
        assert_eq!(t.each_ref().map(|t| t.interior_mapping), [true, false, false]);
        assert!(t.iter().all(|t| !t.ssao));
        assert!(t[0].enable_small_prop_rigidbodies && !t[1].enable_small_prop_rigidbodies);
    }
}
