//! Hand-modelled landmarks, described as lists of parametric parts.
//!
//! The simulation only knows where a landmark stands and which OpenStreetMap footprints it replaces;
//! the renderer turns [`Part`]s into one merged mesh per landmark. Shapes are simplified likenesses
//! built from published overall dimensions, not surveyed models.

use std::sync::OnceLock;

use crate::contracts::TILE_SIZE_M;
use crate::world_region::latlon_to_world_region;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PartShape {
    /// Box; the top face is scaled by `top` (1 = straight, >1 = flaring outwards).
    Block { top: f32 },
    /// Regular prism or cylinder with `sides` faces; `size[0]`/`size[2]` are diameters.
    Column { sides: u8, top: f32 },
    /// Upper half of an ellipsoid.
    Dome,
    /// Traditional roof: hipped, with upturned eaves. `ridge` is the ridge length relative to the width.
    Roof { ridge: f32 },
    /// Upright ring in the x/y plane (Ferris wheel, arch); `size[2]` is the thickness.
    Ring,
    /// Straight beam from the part's base point to `to`; `size[0]` and `size[1]` are its cross section.
    Beam { to: [f32; 3] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Matte,
    /// Reflective glass; glows in a window pattern at night.
    Glass,
    Metal,
    /// Always glows at night.
    Lit,
}

/// Model space: `x` right, `y` up from the ground, `z` towards the front of the landmark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub shape: PartShape,
    /// Center of the part's base.
    pub at: [f32; 3],
    pub size: [f32; 3],
    pub yaw_deg: f32,
    pub color: [u8; 3],
    pub finish: Finish,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Landmark {
    pub name: &'static str,
    pub name_en: &'static str,
    /// World-region meters.
    pub pos: [f64; 2],
    /// Compass direction the front faces, degrees clockwise from north.
    pub heading_deg: f32,
    /// OpenStreetMap footprints centered within this radius are replaced by the model.
    pub clear_radius_m: f64,
    pub parts: Vec<Part>,
}

impl Landmark {
    pub fn tile(&self) -> [i32; 2] {
        [
            (self.pos[0] / TILE_SIZE_M).floor() as i32,
            (self.pos[1] / TILE_SIZE_M).floor() as i32,
        ]
    }

    pub fn height_m(&self) -> f32 {
        let top = |p: &Part| match p.shape {
            PartShape::Beam { to } => p.at[1].max(to[1]),
            _ => p.at[1] + p.size[1],
        };
        self.parts.iter().map(top).fold(0.0, f32::max)
    }
}

/// True when a footprint centered here is superseded by a landmark model.
pub fn is_reserved(east_m: f64, north_m: f64) -> bool {
    all().iter().any(|l| {
        let (dx, dy) = (l.pos[0] - east_m, l.pos[1] - north_m);
        dx * dx + dy * dy < l.clear_radius_m * l.clear_radius_m
    })
}

/// Every landmark, built once.
pub fn all() -> &'static [Landmark] {
    static CELL: OnceLock<Vec<Landmark>> = OnceLock::new();
    CELL.get_or_init(build)
}

type Rgb = [u8; 3];
const WHITE: Rgb = [236, 234, 226];
const STONE: Rgb = [186, 178, 164];
const CONCRETE: Rgb = [170, 170, 168];
const RED: Rgb = [176, 44, 34];
const BRICK: Rgb = [158, 84, 62];
const BLUE_TILE: Rgb = [34, 74, 138];
const ORANGE_TILE: Rgb = [206, 112, 38];
const GOLD: Rgb = [214, 168, 62];
const GREEN_GLASS: Rgb = [92, 146, 132];
const BLUE_GLASS: Rgb = [96, 132, 168];
const STEEL: Rgb = [178, 184, 190];
const BRONZE: Rgb = [126, 102, 70];

#[derive(Default)]
struct Model(Vec<Part>);

impl Model {
    fn add(&mut self, shape: PartShape, at: [f32; 3], size: [f32; 3], color: Rgb, finish: Finish) -> &mut Self {
        self.0.push(Part {
            shape,
            at,
            size,
            yaw_deg: 0.0,
            color,
            finish,
        });
        self
    }

    fn block(&mut self, at: [f32; 3], size: [f32; 3], color: Rgb) -> &mut Self {
        self.add(PartShape::Block { top: 1.0 }, at, size, color, Finish::Matte)
    }

    fn glass(&mut self, at: [f32; 3], size: [f32; 3], top: f32, color: Rgb) -> &mut Self {
        self.add(PartShape::Block { top }, at, size, color, Finish::Glass)
    }

    fn column(&mut self, at: [f32; 3], d: f32, h: f32, sides: u8, top: f32, color: Rgb) -> &mut Self {
        self.add(PartShape::Column { sides, top }, at, [d, h, d], color, Finish::Matte)
    }

    fn roof(&mut self, at: [f32; 3], size: [f32; 3], ridge: f32, color: Rgb) -> &mut Self {
        self.add(PartShape::Roof { ridge }, at, size, color, Finish::Matte)
    }

    fn beam(&mut self, from: [f32; 3], to: [f32; 3], w: f32, h: f32, color: Rgb, finish: Finish) -> &mut Self {
        self.add(PartShape::Beam { to }, from, [w, h, 1.0], color, finish)
    }

    /// Row of columns along x.
    #[allow(clippy::too_many_arguments)]
    fn colonnade(&mut self, y: f32, z: f32, width: f32, count: usize, d: f32, h: f32, color: Rgb) -> &mut Self {
        for i in 0..count {
            let x = -width * 0.5 + width * i as f32 / (count - 1).max(1) as f32;
            self.column([x, y, z], d, h, 10, 1.0, color);
        }
        self
    }

    /// Multi-storey pagoda.
    #[allow(clippy::too_many_arguments)]
    fn pagoda(&mut self, center: [f32; 2], sides: u8, d: f32, floors: usize, floor_h: f32, wall: Rgb, tile: Rgb) -> &mut Self {
        for i in 0..floors {
            let k = 1.0 - 0.45 * i as f32 / floors as f32;
            let y = i as f32 * floor_h;
            self.column([center[0], y, center[1]], d * k, floor_h, sides, 0.96, wall);
            self.add(
                PartShape::Column { sides, top: 0.62 },
                [center[0], y + floor_h * 0.78, center[1]],
                [d * k * 1.5, floor_h * 0.3, d * k * 1.5],
                tile,
                Finish::Matte,
            );
        }
        let y = floors as f32 * floor_h;
        self.column([center[0], y, center[1]], d * 0.7, floor_h * 1.1, sides, 0.05, tile);
        self.add(
            PartShape::Column { sides: 6, top: 0.1 },
            [center[0], y + floor_h, center[1]],
            [0.8, floor_h, 0.8],
            GOLD,
            Finish::Metal,
        )
    }

    /// Traditional hall: plinth, colonnade, walls and one or two roofs.
    fn hall(&mut self, at: [f32; 3], size: [f32; 3], wall: Rgb, tile: Rgb, double: bool) -> &mut Self {
        let [x, y, z] = at;
        let [w, h, d] = size;
        self.block([x, y, z], [w * 1.12, h * 0.12, d * 1.16], STONE);
        self.block([x, y + h * 0.12, z], [w * 0.9, h * 0.5, d * 0.8], wall);
        let n = (w / 5.0).clamp(4.0, 12.0) as usize;
        for i in 0..n {
            let cx = x - w * 0.48 + w * 0.96 * i as f32 / (n - 1) as f32;
            for s in [-1.0, 1.0] {
                self.column([cx, y + h * 0.12, z + s * d * 0.46], w * 0.018 + 0.35, h * 0.5, 8, 1.0, RED);
            }
        }
        if double {
            self.roof([x, y + h * 0.6, z], [w * 1.2, h * 0.16, d * 1.3], 0.86, tile);
            self.block([x, y + h * 0.68, z], [w * 0.74, h * 0.12, d * 0.62], wall);
            self.roof([x, y + h * 0.78, z], [w * 0.96, h * 0.24, d * 0.96], 0.6, tile);
        } else {
            self.roof([x, y + h * 0.6, z], [w * 1.18, h * 0.4, d * 1.3], 0.7, tile);
        }
        self
    }

    fn build(&mut self) -> Vec<Part> {
        std::mem::take(&mut self.0)
    }
}

fn taipei_101() -> Vec<Part> {
    let mut m = Model::default();
    m.block([40.0, 0.0, 6.0], [78.0, 26.0, 92.0], [150, 160, 154]);
    m.glass([40.0, 26.0, 6.0], [64.0, 8.0, 74.0], 0.9, GREEN_GLASS);
    // Tapered base up to the 26th floor, then eight flaring modules of eight storeys.
    m.glass([0.0, 0.0, 0.0], [63.0, 117.0, 63.0], 0.77, GREEN_GLASS);
    for i in 0..8 {
        let y = 117.0 + i as f32 * 33.6;
        m.glass([0.0, y, 0.0], [44.0, 32.4, 44.0], 1.17, GREEN_GLASS);
        m.block([0.0, y + 32.4, 0.0], [48.0, 1.2, 48.0], STEEL);
        for s in [-1.0f32, 1.0] {
            m.add(PartShape::Block { top: 0.6 }, [0.0, y + 28.0, s * 26.2], [5.0, 5.0, 1.2], GOLD, Finish::Metal);
            m.add(PartShape::Block { top: 0.6 }, [s * 26.2, y + 28.0, 0.0], [1.2, 5.0, 5.0], GOLD, Finish::Metal);
        }
    }
    m.glass([0.0, 386.0, 0.0], [32.0, 24.0, 32.0], 0.92, GREEN_GLASS);
    m.block([0.0, 410.0, 0.0], [22.0, 16.0, 22.0], STEEL);
    m.glass([0.0, 426.0, 0.0], [15.0, 22.0, 15.0], 0.8, GREEN_GLASS);
    m.column([0.0, 448.0, 0.0], 6.0, 24.0, 12, 0.6, STEEL);
    m.add(PartShape::Column { sides: 8, top: 0.2 }, [0.0, 472.0, 0.0], [2.8, 36.0, 2.8], STEEL, Finish::Lit);
    m.build()
}

fn cks_memorial() -> Vec<Part> {
    let mut m = Model::default();
    m.add(PartShape::Block { top: 0.9 }, [0.0, 0.0, 0.0], [110.0, 8.0, 110.0], WHITE, Finish::Matte);
    m.add(PartShape::Block { top: 0.92 }, [0.0, 8.0, 0.0], [84.0, 8.0, 84.0], WHITE, Finish::Matte);
    // Grand staircase.
    for i in 0..8 {
        m.block([0.0, 0.0, 60.0 - i as f32 * 3.0], [30.0, 2.0 + i as f32 * 2.0, 6.0], STONE);
    }
    m.add(PartShape::Block { top: 0.94 }, [0.0, 16.0, 0.0], [52.0, 26.0, 52.0], WHITE, Finish::Matte);
    m.block([0.0, 16.0, 25.8], [13.0, 17.0, 1.6], [84, 58, 40]);
    m.add(PartShape::Column { sides: 8, top: 0.86 }, [0.0, 41.0, 0.0], [72.0, 7.0, 72.0], BLUE_TILE, Finish::Matte);
    m.column([0.0, 47.0, 0.0], 48.0, 6.0, 8, 0.98, WHITE);
    m.add(PartShape::Column { sides: 8, top: 0.08 }, [0.0, 52.5, 0.0], [62.0, 16.0, 62.0], BLUE_TILE, Finish::Matte);
    m.add(PartShape::Column { sides: 8, top: 0.2 }, [0.0, 67.0, 0.0], [4.0, 5.0, 4.0], GOLD, Finish::Metal);
    // Ribs along the edges of both blue roofs and a lit cornice below them.
    for i in 0..8 {
        let a = (i as f32 + 0.5) / 8.0 * std::f32::consts::TAU;
        let at = |r: f32, y: f32| [a.sin() * r, y, a.cos() * r];
        m.beam(at(31.4, 52.4), at(3.0, 68.4), 0.9, 0.9, [22, 52, 104], Finish::Matte);
        m.beam(at(36.6, 41.0), at(31.0, 48.2), 0.9, 0.9, [22, 52, 104], Finish::Matte);
        m.beam(at(31.0, 52.6), at(33.6, 53.8), 0.8, 0.8, BLUE_TILE, Finish::Matte);
        m.beam(at(36.0, 41.2), at(38.8, 42.4), 0.8, 0.8, BLUE_TILE, Finish::Matte);
    }
    m.add(PartShape::Column { sides: 8, top: 1.0 }, [0.0, 40.2, 0.0], [57.0, 0.8, 57.0], [250, 226, 170], Finish::Lit);
    m.add(PartShape::Column { sides: 8, top: 1.0 }, [0.0, 51.6, 0.0], [49.0, 0.8, 49.0], [250, 226, 170], Finish::Lit);
    // Arch above the bronze door, balustrades along the stairs and the red carpet of the central ramp.
    m.add(PartShape::Column { sides: 16, top: 1.0 }, [0.0, 27.0, 24.6], [13.0, 6.0, 3.6], [84, 58, 40], Finish::Matte);
    for s in [-1.0, 1.0] {
        m.beam([s * 15.4, 1.6, 63.0], [s * 15.4, 17.2, 38.0], 0.9, 1.6, WHITE, Finish::Matte);
        m.beam([s * 4.0, 1.4, 63.0], [s * 4.0, 17.0, 38.0], 0.7, 1.0, WHITE, Finish::Matte);
        for z in [70.0, 82.0, 94.0] {
            m.column([s * 20.0, 0.0, z], 0.5, 4.2, 6, 1.0, STONE);
            m.add(PartShape::Dome, [s * 20.0, 4.2, z], [1.0, 0.9, 1.0], [250, 236, 196], Finish::Lit);
        }
    }
    m.build()
}

fn liberty_square_gate() -> Vec<Part> {
    let mut m = Model::default();
    for (x, h) in [(-34.0, 17.0), (-21.0, 20.0), (-8.0, 23.0), (8.0, 23.0), (21.0, 20.0), (34.0, 17.0)] {
        m.block([x, 0.0, 0.0], [3.4, h, 5.0], WHITE);
    }
    for (x, w, y) in [(0.0, 20.0, 20.0), (-14.5, 15.0, 17.0), (14.5, 15.0, 17.0), (-27.5, 15.0, 14.0), (27.5, 15.0, 14.0)] {
        m.block([x, y - 1.0, 0.0], [w, 4.4, 3.4], WHITE);
        m.roof([x, y + 3.4, 0.0], [w + 3.0, 4.6, 9.0], 0.8, BLUE_TILE);
    }
    m.build()
}

fn national_theater(tile: Rgb) -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [110.0, 5.0, 84.0], STONE);
    m.hall([0.0, 5.0, 0.0], [92.0, 44.0, 64.0], WHITE, tile, true);
    m.build()
}

fn presidential_office() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [130.0, 22.0, 24.0], BRICK);
    m.block([0.0, 0.0, -62.0], [130.0, 22.0, 20.0], BRICK);
    for x in [-56.0, 56.0, 0.0] {
        m.block([x, 0.0, -31.0], [18.0, 22.0, 62.0], BRICK);
    }
    for y in [6.0, 13.0, 20.0] {
        m.block([0.0, y, 0.0], [131.0, 0.9, 25.0], WHITE);
    }
    for x in [-60.0, 60.0] {
        m.block([x, 0.0, 2.0], [14.0, 28.0, 24.0], BRICK);
        m.add(PartShape::Block { top: 0.4 }, [x, 28.0, 2.0], [13.0, 6.0, 18.0], [96, 110, 104], Finish::Matte);
    }
    m.block([0.0, 0.0, 8.0], [30.0, 26.0, 18.0], BRICK);
    m.colonnade(0.0, 18.4, 24.0, 6, 1.6, 12.0, WHITE);
    m.block([0.0, 12.0, 17.0], [28.0, 1.6, 5.0], WHITE);
    m.block([0.0, 26.0, 4.0], [12.0, 26.0, 12.0], BRICK);
    for y in [32.0, 40.0, 48.0] {
        m.block([0.0, y, 4.0], [12.8, 1.2, 12.8], WHITE);
    }
    m.add(PartShape::Block { top: 0.5 }, [0.0, 52.0, 4.0], [11.0, 8.0, 11.0], [96, 110, 104], Finish::Matte);
    m.build()
}

fn grand_hotel() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [128.0, 12.0, 60.0], STONE);
    m.block([0.0, 12.0, 0.0], [104.0, 52.0, 34.0], [196, 86, 58]);
    for y in 0..9 {
        m.block([0.0, 16.0 + y as f32 * 5.2, 0.0], [108.0, 0.9, 39.0], GOLD);
    }
    for i in 0..12 {
        let x = -51.0 + i as f32 * 9.27;
        for z in [-18.6, 18.6] {
            m.column([x, 12.0, z], 1.5, 52.0, 8, 1.0, RED);
        }
    }
    m.roof([0.0, 62.0, 0.0], [122.0, 8.0, 54.0], 0.86, ORANGE_TILE);
    m.block([0.0, 66.0, 0.0], [80.0, 7.0, 24.0], RED);
    m.roof([0.0, 72.0, 0.0], [98.0, 15.0, 42.0], 0.62, ORANGE_TILE);
    // Lit rooms behind the balconies, red railings, and golden light under the eaves.
    for f in 0..9 {
        let y = 16.9 + f as f32 * 5.2;
        for z in [-17.3, 17.3] {
            m.glass([0.0, y + 0.8, z], [100.0, 2.8, 0.5], 1.0, [150, 110, 70]);
            m.block([0.0, y, z * 1.12], [107.0, 1.0, 0.25], RED);
        }
    }
    for z in [-20.4, 20.4] {
        m.add(PartShape::Block { top: 1.0 }, [0.0, 61.0, z], [106.0, 0.6, 0.6], [255, 206, 120], Finish::Lit);
        m.add(PartShape::Block { top: 1.0 }, [0.0, 71.6, z * 0.6], [80.0, 0.5, 0.5], [255, 206, 120], Finish::Lit);
    }
    // Dragon ornaments on the ridge and the porch with its own roof.
    for s in [-1.0, 1.0] {
        m.beam([s * 29.0, 86.4, 0.0], [s * 32.5, 90.0, 0.0], 1.0, 1.0, GOLD, Finish::Metal);
    }
    m.colonnade(12.0, 40.0, 44.0, 6, 1.8, 11.0, RED);
    m.block([0.0, 22.6, 33.0], [48.0, 1.6, 16.0], GOLD);
    m.roof([0.0, 24.2, 33.0], [54.0, 8.0, 20.0], 0.7, ORANGE_TILE);
    for i in 0..6 {
        let x = -18.0 + i as f32 * 7.2;
        m.add(PartShape::Column { sides: 8, top: 0.7 }, [x, 19.6, 40.0], [1.5, 1.9, 1.5], [236, 60, 30], Finish::Lit);
    }
    m.build()
}

fn temple(w: f32, d: f32, tile: Rgb) -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [w * 1.15, 0.6, d * 1.15], STONE);
    m.hall([0.0, 0.6, d * 0.42], [w, 10.0, d * 0.18], [150, 60, 46], tile, false);
    m.hall([0.0, 0.6, -d * 0.02], [w * 0.62, 15.0, d * 0.26], [150, 60, 46], tile, true);
    m.hall([0.0, 0.6, -d * 0.42], [w, 11.0, d * 0.16], [150, 60, 46], tile, false);
    for s in [-1.0, 1.0] {
        m.block([s * w * 0.46, 0.6, 0.0], [w * 0.1, 5.0, d * 0.72], [150, 60, 46]);
        m.roof([s * w * 0.46, 5.6, 0.0], [w * 0.17, 2.4, d * 0.78], 0.3, tile);
        // Bell and drum towers.
        m.pagoda([s * w * 0.33, d * 0.14], 6, 5.2, 2, 4.4, [150, 60, 46], tile);
    }
    m.add(PartShape::Column { sides: 12, top: 1.3 }, [0.0, 0.6, d * 0.24], [2.2, 1.8, 2.2], BRONZE, Finish::Metal);
    // Lanterns under the front eaves and across the court, dragons on the ridge, lions at the gate.
    let front = d * 0.42 + d * 0.09;
    for i in 0..12 {
        let x = -w * 0.44 + w * 0.08 * i as f32;
        m.add(PartShape::Column { sides: 8, top: 0.75 }, [x, 5.0, front], [0.8, 1.0, 0.8], [240, 52, 28], Finish::Lit);
        if i % 2 == 0 {
            m.add(PartShape::Column { sides: 6, top: 0.75 }, [x * 0.66, 5.6, d * 0.2], [0.6, 0.8, 0.6], [250, 170, 40], Finish::Lit);
        }
    }
    m.beam([-w * 0.3, 6.5, d * 0.2], [w * 0.3, 6.5, d * 0.2], 0.05, 0.05, [40, 40, 42], Finish::Matte);
    for s in [-1.0, 1.0] {
        for (y, z, k) in [(10.4, d * 0.42, 0.36), (15.4, -d * 0.02, 0.2)] {
            let c = if z > 1.0 { [66, 150, 120] } else { [220, 120, 60] };
            m.beam([s * w * k, y, z], [s * (w * k - 2.6), y + 0.9, z], 0.5, 0.6, c, Finish::Matte);
            m.beam([s * w * k, y, z], [s * (w * k + 0.9), y + 1.7, z], 0.4, 0.5, c, Finish::Matte);
        }
        m.block([s * 3.6, 0.0, front + 3.0], [1.1, 0.9, 1.5], STONE);
        m.add(PartShape::Dome, [s * 3.6, 0.9, front + 2.8], [0.95, 1.0, 1.3], [166, 160, 150], Finish::Matte);
        m.add(PartShape::Dome, [s * 3.6, 1.6, front + 3.3], [0.8, 0.7, 0.8], [166, 160, 150], Finish::Matte);
    }
    m.add(PartShape::Column { sides: 6, top: 0.8 }, [w * 0.42, 0.0, front + 2.0], [2.0, 3.2, 2.0], GOLD, Finish::Metal);
    m.add(PartShape::Column { sides: 6, top: 0.1 }, [w * 0.42, 3.2, front + 2.0], [2.8, 1.5, 2.8], ORANGE_TILE, Finish::Matte);
    m.build()
}

fn ferris_wheel(d: f32, base: f32) -> Vec<Part> {
    let mut m = Model::default();
    m.glass([0.0, 0.0, 0.0], [d * 1.5, base, d * 0.9], 1.0, BLUE_GLASS);
    m.add(PartShape::Ring, [0.0, base + 3.0, 0.0], [d, d, 2.4], WHITE, Finish::Lit);
    m.add(PartShape::Ring, [0.0, base + 3.0 + d * 0.42, 0.0], [d * 0.16, d * 0.16, 4.0], RED, Finish::Matte);
    for i in 0..24 {
        let a = i as f32 / 24.0 * std::f32::consts::TAU;
        let (x, y) = (a.cos() * d * 0.5, a.sin() * d * 0.5);
        m.block([x, base + 3.0 + d * 0.5 + y - 1.4, 0.0], [2.2, 2.6, 2.6], if i % 2 == 0 { RED } else { GOLD });
    }
    for s in [-1.0, 1.0] {
        m.add(PartShape::Block { top: 0.2 }, [0.0, base, s * 5.0], [d * 0.44, d * 0.54, 1.6], WHITE, Finish::Metal);
    }
    m.build()
}

fn taichung_theater() -> Vec<Part> {
    let mut m = Model::default();
    m.glass([0.0, 0.0, 0.0], [76.0, 31.0, 56.0], 1.0, [120, 146, 160]);
    // Curved "sound cave" walls between the glazing, approximated by hourglass piers.
    for i in 0..6 {
        let x = -34.0 + i as f32 * 13.6;
        for s in [-1.0, 1.0] {
            for y in [0.0, 15.5] {
                m.add(PartShape::Block { top: 0.45 }, [x, y, s * 28.2], [12.0, 7.8, 1.6], WHITE, Finish::Matte);
                m.add(PartShape::Block { top: 2.2 }, [x, y + 7.8, s * 28.2], [5.4, 7.7, 1.6], WHITE, Finish::Matte);
            }
        }
    }
    m.block([0.0, 31.0, 0.0], [78.0, 1.0, 58.0], WHITE);
    for (x, z) in [(-20.0, 8.0), (6.0, -10.0), (24.0, 10.0)] {
        m.column([x, 32.0, z], 10.0, 5.0, 16, 0.7, WHITE);
    }
    m.build()
}

fn sitting_buddha(h: f32, body: Rgb, base_h: f32) -> Vec<Part> {
    let mut m = Model::default();
    let u = h / 10.0;
    m.add(PartShape::Column { sides: 8, top: 0.9 }, [0.0, 0.0, 0.0], [h * 1.0, base_h, h * 1.0], STONE, Finish::Matte);
    // Lotus seat, crossed legs, torso, head.
    m.add(PartShape::Column { sides: 16, top: 1.12 }, [0.0, base_h, 0.0], [h * 0.86, u * 1.2, h * 0.7], body, Finish::Matte);
    m.add(PartShape::Dome, [0.0, base_h + u * 1.2, u * 0.6], [h * 0.8, u * 2.2, h * 0.56], body, Finish::Matte);
    m.add(PartShape::Block { top: 0.72 }, [0.0, base_h + u * 2.0, -u * 0.4], [h * 0.46, u * 4.0, h * 0.3], body, Finish::Matte);
    for s in [-1.0, 1.0] {
        m.add(PartShape::Column { sides: 10, top: 0.8 }, [s * u * 2.3, base_h + u * 2.0, 0.0], [u * 1.3, u * 3.4, u * 1.4], body, Finish::Matte);
    }
    m.add(PartShape::Column { sides: 10, top: 1.0 }, [0.0, base_h + u * 5.9, -u * 0.3], [u * 1.1, u * 0.6, u * 1.1], body, Finish::Matte);
    m.add(PartShape::Column { sides: 14, top: 1.05 }, [0.0, base_h + u * 6.4, -u * 0.2], [u * 1.7, u * 1.5, u * 1.8], body, Finish::Matte);
    m.add(PartShape::Dome, [0.0, base_h + u * 7.9, -u * 0.2], [u * 1.9, u * 1.2, u * 1.9], [70, 64, 60], Finish::Matte);
    m.add(PartShape::Dome, [0.0, base_h + u * 8.9, -u * 0.2], [u * 0.8, u * 0.6, u * 0.8], [70, 64, 60], Finish::Matte);
    m.build()
}

fn chihkan_tower() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [66.0, 2.4, 40.0], BRICK);
    m.hall([-16.0, 2.4, 0.0], [22.0, 15.0, 16.0], [206, 190, 164], RED, true);
    m.hall([17.0, 2.4, 0.0], [20.0, 14.0, 15.0], [206, 190, 164], RED, true);
    m.build()
}

fn anping_fort() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [76.0, 4.0, 66.0], BRICK);
    m.block([0.0, 4.0, 0.0], [54.0, 3.6, 44.0], BRICK);
    m.block([0.0, 7.6, -4.0], [26.0, 5.0, 16.0], WHITE);
    m.roof([0.0, 12.6, -4.0], [30.0, 4.4, 20.0], 0.6, RED);
    m.column([20.0, 7.6, 8.0], 5.4, 15.0, 12, 0.92, WHITE);
    m.add(PartShape::Column { sides: 12, top: 0.05 }, [20.0, 22.6, 8.0], [7.4, 5.0, 7.4], RED, Finish::Matte);
    m.build()
}

fn sky_tower_85() -> Vec<Part> {
    let mut m = Model::default();
    let c = [120, 138, 150];
    m.glass([0.0, 0.0, 0.0], [92.0, 24.0, 76.0], 1.0, c);
    // Two lower legs carry the central shaft, leaving the famous gap in the middle.
    for s in [-1.0, 1.0] {
        m.glass([s * 27.0, 24.0, 0.0], [26.0, 122.0, 44.0], 0.94, c);
        m.add(PartShape::Block { top: 0.4 }, [s * 27.0, 146.0, 0.0], [24.0, 14.0, 40.0], [66, 104, 104], Finish::Matte);
    }
    m.glass([0.0, 128.0, 0.0], [32.0, 178.0, 40.0], 0.94, c);
    for y in [150.0, 196.0, 242.0, 288.0] {
        m.block([0.0, y, 0.0], [33.0, 2.0, 41.0], STEEL);
    }
    m.glass([0.0, 306.0, 0.0], [26.0, 24.0, 32.0], 0.7, c);
    m.add(PartShape::Block { top: 0.2 }, [0.0, 330.0, 0.0], [18.0, 18.0, 22.0], [66, 104, 104], Finish::Matte);
    m.add(PartShape::Column { sides: 8, top: 0.2 }, [0.0, 348.0, 0.0], [2.6, 30.0, 2.6], STEEL, Finish::Lit);
    m.build()
}

fn dragon_tiger_pagodas() -> Vec<Part> {
    let mut m = Model::default();
    for s in [-1.0f32, 1.0] {
        m.pagoda([s * 22.0, 0.0], 8, 13.0, 7, 4.6, [226, 196, 120], ORANGE_TILE);
        // Dragon (green) and tiger (yellow) gates facing the shore.
        let body = if s < 0.0 { [62, 132, 84] } else { [222, 168, 52] };
        for k in 0..7 {
            let t = k as f32;
            m.column([s * (20.0 - t * 1.8), 0.0, 16.0 + t * 3.2], 3.8 - t * 0.15, 2.8 + (t * 1.3).sin() * 0.8, 10, 0.9, body);
        }
        m.add(PartShape::Dome, [s * 8.0, 0.0, 40.0], [8.0, 7.0, 9.0], body, Finish::Matte);
        m.block([s * 8.0, 0.4, 44.2], [3.0, 3.6, 2.0], RED);
    }
    m.block([0.0, 0.0, 26.0], [6.0, 0.8, 54.0], STONE);
    m.build()
}

fn kaohsiung_music_center() -> Vec<Part> {
    let mut m = Model::default();
    for (x, z, h, d) in [(-24.0, 0.0, 82.0, 44.0), (26.0, -12.0, 66.0, 40.0)] {
        let mut y = 0.0;
        let mut k = 0.85f32;
        // Stacked hexagonal foam cells.
        for i in 0..6 {
            let step = h / 6.0;
            let top = if i < 3 { 1.12 } else { 0.86 };
            m.add(PartShape::Column { sides: 6, top }, [x, y, z], [d * k, step, d * k], [214, 226, 232], Finish::Glass);
            k *= top;
            y += step;
        }
    }
    for i in 0..5 {
        m.add(PartShape::Column { sides: 6, top: 0.7 }, [-70.0 + i as f32 * 26.0, 0.0, 46.0], [22.0, 10.0, 18.0], WHITE, Finish::Matte);
    }
    m.build()
}

/// Lighthouse whose tower carries bands of `band` in every other section.
fn banded_lighthouse(h: f32, sides: u8, band: Rgb, bands: usize) -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [12.0, 1.0, 12.0], CONCRETE);
    let (step, top) = (h * 0.72 / bands as f32, 0.74f32);
    for i in 0..bands {
        let k = |i: usize| 1.0 - (1.0 - top) * i as f32 / bands as f32;
        m.column([0.0, 1.0 + i as f32 * step, 0.0], 5.6 * k(i), step, sides, k(i + 1) / k(i), if i % 2 == 0 { WHITE } else { band });
    }
    let y = 1.0 + h * 0.72;
    m.column([0.0, y, 0.0], 5.8, 0.6, 16, 1.0, [50, 50, 54]);
    m.add(PartShape::Column { sides: 10, top: 1.0 }, [0.0, y + 0.6, 0.0], [2.8, 2.6, 2.8], [240, 226, 170], Finish::Lit);
    m.add(PartShape::Dome, [0.0, y + 3.2, 0.0], [3.6, 1.8, 3.6], [50, 50, 54], Finish::Matte);
    m.block([8.5, 0.0, 0.0], [7.0, 4.0, 9.0], WHITE);
    m.build()
}

fn lighthouse(h: f32) -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [16.0, 3.4, 16.0], WHITE);
    m.column([0.0, 3.4, 0.0], 6.4, h * 0.72, 20, 0.78, WHITE);
    m.column([0.0, 3.4 + h * 0.72, 0.0], 7.0, 0.7, 20, 1.0, [50, 50, 54]);
    m.add(PartShape::Column { sides: 12, top: 1.0 }, [0.0, 4.1 + h * 0.72, 0.0], [3.6, 3.2, 3.6], [240, 226, 170], Finish::Lit);
    m.add(PartShape::Dome, [0.0, 7.3 + h * 0.72, 0.0], [4.4, 2.2, 4.4], [50, 50, 54], Finish::Matte);
    m.build()
}

fn sanxiantai_bridge() -> Vec<Part> {
    let mut m = Model::default();
    // Eight waves of a footbridge, running along z.
    for span in 0..8 {
        for k in 0..8 {
            let t = (k as f32 + 0.5) / 8.0;
            let y = 2.2 + (t * std::f32::consts::PI).sin() * 6.0;
            let z = (span as f32 - 4.0) * 40.0 + t * 40.0;
            m.block([0.0, y, z], [3.4, 0.9, 5.6], [198, 176, 140]);
            for s in [-1.0, 1.0] {
                m.block([s * 1.6, y + 0.9, z], [0.2, 1.1, 5.6], RED);
            }
        }
        m.block([0.0, -4.0, (span as f32 - 4.0) * 40.0], [4.4, 7.2, 3.0], CONCRETE);
    }
    m.build()
}

fn wenwu_temple() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [70.0, 3.0, 110.0], STONE);
    m.hall([0.0, 3.0, 40.0], [44.0, 14.0, 14.0], RED, ORANGE_TILE, true);
    m.hall([0.0, 5.0, 4.0], [48.0, 19.0, 22.0], RED, ORANGE_TILE, true);
    m.hall([0.0, 8.0, -38.0], [50.0, 22.0, 22.0], RED, ORANGE_TILE, true);
    m.build()
}

fn guanyin_statue() -> Vec<Part> {
    let mut m = Model::default();
    m.column([0.0, 0.0, 0.0], 16.0, 4.0, 8, 0.9, STONE);
    m.column([0.0, 4.0, 0.0], 9.0, 1.6, 14, 1.2, WHITE);
    m.column([0.0, 5.6, 0.0], 6.6, 13.0, 14, 0.72, WHITE);
    m.column([0.0, 18.6, 0.0], 5.2, 3.4, 12, 0.5, WHITE);
    m.column([0.0, 21.6, 0.0], 2.5, 2.8, 12, 0.96, WHITE);
    m.add(PartShape::Dome, [0.0, 24.2, 0.0], [2.9, 2.2, 2.9], WHITE, Finish::Matte);
    m.build()
}

fn taipei_station() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [148.0, 27.0, 108.0], [178, 128, 96]);
    for y in [5.0, 11.0, 17.0, 23.0] {
        m.glass([0.0, y, 0.0], [149.0, 2.6, 109.0], 1.0, [70, 84, 92]);
    }
    m.block([0.0, 27.0, 0.0], [156.0, 2.0, 116.0], STONE);
    // The great hipped roof with its ribs, lit eaves and the skylight above the hall.
    let tile = [150, 88, 58];
    m.add(PartShape::Block { top: 1.0 }, [0.0, 28.0, 0.0], [150.0, 0.8, 110.0], [255, 220, 160], Finish::Lit);
    m.roof([0.0, 29.0, 0.0], [164.0, 17.0, 124.0], 0.52, tile);
    for (sx, sz) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        m.beam([sx * 82.0, 31.0, sz * 62.0], [sx * 60.0, 34.0, sz * 45.0], 1.6, 1.6, [116, 62, 42], Finish::Matte);
        m.beam([sx * 60.0, 34.0, sz * 45.0], [sx * 43.0, 46.0, 0.0], 1.6, 1.6, [116, 62, 42], Finish::Matte);
    }
    m.add(PartShape::Block { top: 0.86 }, [0.0, 38.0, 0.0], [46.0, 7.4, 40.0], [120, 150, 164], Finish::Glass);
    for i in 0..15 {
        let x = -70.0 + i as f32 * 10.0;
        for s in [-1.0, 1.0] {
            m.block([x, 0.0, s * 54.8], [1.4, 27.0, 1.0], [194, 146, 112]);
        }
    }
    m.colonnade(0.0, 57.0, 130.0, 14, 2.2, 7.0, STONE);
    m.block([0.0, 7.0, 57.0], [136.0, 1.2, 7.0], STONE);
    m.add(PartShape::Block { top: 1.0 }, [0.0, 23.4, 55.6], [26.0, 3.0, 0.8], [246, 246, 240], Finish::Lit);
    m.build()
}

fn sun_yat_sen_hall() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [112.0, 3.0, 112.0], STONE);
    m.block([0.0, 3.0, 0.0], [78.0, 14.0, 78.0], [214, 204, 186]);
    for i in 0..14 {
        let t = -48.0 + i as f32 * 7.38;
        for s in [-1.0, 1.0] {
            m.column([t, 3.0, s * 48.0], 1.8, 14.0, 8, 1.0, STONE);
            m.column([s * 48.0, 3.0, t], 1.8, 14.0, 8, 1.0, STONE);
        }
    }
    m.roof([0.0, 16.5, 0.0], [118.0, 14.0, 118.0], 0.34, [212, 150, 52]);
    m.build()
}

fn taipei_dome() -> Vec<Part> {
    let mut m = Model::default();
    m.add(PartShape::Column { sides: 32, top: 1.04 }, [0.0, 0.0, 0.0], [190.0, 24.0, 230.0], [150, 146, 140], Finish::Glass);
    m.add(PartShape::Dome, [0.0, 24.0, 0.0], [198.0, 38.0, 240.0], [196, 170, 128], Finish::Metal);
    // Seams of the bronze shell run from the rim to the crown and cross in a ring.
    let shell = |a: f32, lat: f32| [99.6 * lat.cos() * a.sin(), 24.0 + 38.4 * lat.sin(), 120.8 * lat.cos() * a.cos()];
    for i in 0..18 {
        let turn = |k: f32| k / 18.0 * std::f32::consts::TAU;
        for k in 0..5 {
            let lat = |k: i32| k as f32 * 0.27;
            // Petals: neighbouring seams lean towards each other.
            let lean = if i % 2 == 0 { 0.16 } else { -0.16 };
            m.beam(shell(turn(i as f32 + lean * k as f32), lat(k)), shell(turn(i as f32 + lean * (k + 1) as f32), lat(k + 1)), 1.0, 0.8, [142, 116, 78], Finish::Metal);
        }
        m.beam(shell(turn(i as f32), 0.02), shell(turn(i as f32 + 1.0), 0.02), 2.0, 1.4, [222, 206, 170], Finish::Lit);
    }
    // Entrance canopy and the towers beside the arena.
    m.block([0.0, 9.0, 112.0], [70.0, 1.6, 22.0], WHITE);
    m.colonnade(0.0, 121.0, 62.0, 6, 1.4, 9.0, WHITE);
    m.glass([128.0, 0.0, -70.0], [44.0, 62.0, 40.0], 1.0, BLUE_GLASS);
    m.glass([128.0, 0.0, -10.0], [40.0, 40.0, 60.0], 1.0, [150, 146, 140]);
    m.build()
}

/// Fisherman's Wharf footbridge: a curved deck hung from one leaning, sail-shaped mast. Runs along x.
fn lovers_bridge() -> Vec<Part> {
    let mut m = Model::default();
    let deck = |x: f32| [x, 6.0 + 4.0 * (1.0 - (x / 82.0).powi(2)), 0.0];
    for i in 0..20 {
        let x = |k: i32| -82.0 + k as f32 * 8.2;
        let (a, b) = (deck(x(i)), deck(x(i + 1)));
        m.beam(a, b, 5.0, 0.8, WHITE, Finish::Matte);
        for s in [-2.4, 2.4] {
            m.beam([a[0], a[1] + 1.3, s], [b[0], b[1] + 1.3, s], 0.14, 0.14, WHITE, Finish::Lit);
        }
    }
    let foot = -26.0;
    for s in [-3.4, 3.4] {
        // The mast bends back like a sail.
        let bend = [[foot, 0.0, s], [foot - 3.0, 16.0, s * 0.9], [foot - 9.0, 31.0, s * 0.55], [foot - 19.0, 46.0, 0.0]];
        for w in bend.windows(2) {
            m.beam(w[0], w[1], 1.5, 1.5, WHITE, Finish::Matte);
        }
        for i in 0..11 {
            let k = i as f32 / 10.0;
            let hang = [foot - 9.0 - 10.0 * k, 31.0 + 15.0 * k, s * 0.55 * (1.0 - k)];
            let d = deck(foot + 14.0 + k * 84.0);
            m.beam([d[0], d[1], s * 0.7], hang, 0.16, 0.16, WHITE, Finish::Metal);
            if i % 3 == 0 {
                let d = deck(foot - 20.0 - k * 32.0);
                m.beam([d[0], d[1], s * 0.7], hang, 0.16, 0.16, WHITE, Finish::Metal);
            }
        }
    }
    for x in [-82.0, 82.0] {
        m.block([x, -3.0, 0.0], [5.0, 9.0, 7.0], CONCRETE);
    }
    m.build()
}

/// Suspension footbridge over the Xindian river, running along x.
fn bitan_bridge() -> Vec<Part> {
    let mut m = Model::default();
    let (tower, y) = (78.0, 10.0);
    for i in 0..20 {
        let x = -100.0 + i as f32 * 10.0;
        m.block([x + 5.0, y, 0.0], [10.0, 0.5, 3.6], [170, 158, 140]);
        for s in [-1.75, 1.75] {
            m.beam([x, y + 1.5, s], [x + 10.0, y + 1.5, s], 0.1, 0.1, [70, 120, 160], Finish::Matte);
        }
    }
    for t in [-tower, tower] {
        for s in [-2.6, 2.6] {
            m.block([t, -4.0, s], [2.2, 32.0, 1.6], WHITE);
        }
        for h in [17.0, 26.0] {
            m.block([t, h, 0.0], [1.8, 1.8, 6.8], WHITE);
        }
    }
    let cable = |x: f32| y + 1.6 + 15.5 * (x / tower).powi(2);
    for s in [-2.4, 2.4] {
        for i in 0..24 {
            let x = |k: i32| -tower + k as f32 * tower / 12.0;
            m.beam([x(i), cable(x(i)), s], [x(i + 1), cable(x(i + 1)), s], 0.3, 0.3, [70, 120, 160], Finish::Matte);
            if i > 0 {
                m.beam([x(i), y, s * 0.75], [x(i), cable(x(i)), s], 0.07, 0.07, STEEL, Finish::Metal);
            }
        }
        for t in [-1.0, 1.0] {
            m.beam([t * tower, cable(tower), s], [t * 108.0, y - 2.0, s], 0.3, 0.3, [70, 120, 160], Finish::Matte);
        }
    }
    m.build()
}

/// White letters on the hill above Keelung harbour.
fn keelung_letters() -> Vec<Part> {
    let mut m = Model::default();
    // Strokes on a grid of 2 by 4 units.
    type Strokes = &'static [[f32; 4]];
    const K: Strokes = &[[0.0, 0.0, 0.0, 4.0], [0.0, 1.8, 2.0, 4.0], [0.7, 2.4, 2.0, 0.0]];
    const E: Strokes = &[[0.0, 0.0, 0.0, 4.0], [0.0, 4.0, 2.0, 4.0], [0.0, 2.0, 1.6, 2.0], [0.0, 0.0, 2.0, 0.0]];
    const L: Strokes = &[[0.0, 0.0, 0.0, 4.0], [0.0, 0.0, 2.0, 0.0]];
    const U: Strokes = &[[0.0, 0.6, 0.0, 4.0], [2.0, 0.6, 2.0, 4.0], [0.0, 0.6, 0.6, 0.0], [0.6, 0.0, 1.4, 0.0], [1.4, 0.0, 2.0, 0.6]];
    const N: Strokes = &[[0.0, 0.0, 0.0, 4.0], [0.0, 4.0, 2.0, 0.0], [2.0, 0.0, 2.0, 4.0]];
    const G: Strokes = &[[2.0, 3.4, 1.4, 4.0], [1.4, 4.0, 0.5, 4.0], [0.5, 4.0, 0.0, 3.3], [0.0, 3.3, 0.0, 0.7], [0.0, 0.7, 0.5, 0.0], [0.5, 0.0, 2.0, 0.0], [2.0, 0.0, 2.0, 1.8], [2.0, 1.8, 1.1, 1.8]];
    let unit = 2.9;
    for (i, letter) in [K, E, E, L, U, N, G].into_iter().enumerate() {
        let x = (i as f32 - 3.0) * 9.0 - unit;
        for s in letter {
            m.beam([x + s[0] * unit, 15.0 + s[1] * unit, 0.0], [x + s[2] * unit, 15.0 + s[3] * unit, 0.0], 1.0, 1.3, WHITE, Finish::Lit);
        }
        for dx in [0.4, 5.4] {
            m.beam([x + dx, -9.0, -0.5], [x + dx, 15.0, -0.5], 0.4, 0.4, STEEL, Finish::Metal);
            m.beam([x + dx, -5.0, -7.0], [x + dx, 20.0, -0.6], 0.3, 0.3, STEEL, Finish::Metal);
        }
    }
    m.build()
}

/// Row of ship-to-shore container cranes, booms towards the front.
fn container_cranes(count: i32) -> Vec<Part> {
    let mut m = Model::default();
    let paint = [[212, 72, 44], [44, 96, 164], [212, 72, 44]];
    for i in 0..count {
        let (x, c) = ((i as f32 - (count - 1) as f32 * 0.5) * 42.0, paint[i as usize % 3]);
        for sx in [-9.0, 9.0] {
            for z in [-10.0, 10.0] {
                m.beam([x + sx, 0.0, z], [x + sx * 0.8, 46.0, z], 1.5, 1.5, c, Finish::Matte);
            }
            m.beam([x + sx, 12.0, -10.0], [x + sx, 12.0, 10.0], 1.2, 1.2, c, Finish::Matte);
            m.beam([x + sx * 0.8, 44.0, -10.0], [x + sx, 12.0, 10.0], 0.8, 0.8, c, Finish::Matte);
            m.beam([x + sx * 0.4, 44.0, -26.0], [x + sx * 0.4, 44.0, 52.0], 1.4, 1.8, c, Finish::Matte);
            m.beam([x + sx * 0.8, 46.0, 10.0], [x, 64.0, 8.0], 1.0, 1.0, c, Finish::Matte);
            m.beam([x, 64.0, 8.0], [x + sx * 0.4, 45.0, 46.0], 0.4, 0.4, c, Finish::Matte);
            m.beam([x, 64.0, 8.0], [x + sx * 0.4, 45.0, -24.0], 0.4, 0.4, c, Finish::Matte);
        }
        m.block([x, 45.0, -16.0], [8.0, 6.0, 14.0], [224, 226, 224]);
        m.block([x + 4.0, 39.0, 24.0], [3.0, 3.4, 3.4], [224, 226, 224]);
    }
    // Stacks behind them.
    for i in 0..10 {
        for h in 0..1 + (i * 7 % 4) {
            let c = [[176, 60, 48], [40, 92, 140], [60, 124, 92], [206, 140, 44], [140, 144, 148]][((i * 3 + h * 2) % 5) as usize];
            m.block([(i as f32 - 4.5) * 13.0, h as f32 * 2.6, -30.0], [12.2, 2.5, 7.4], c);
        }
    }
    m.build()
}

fn taoyuan_tower() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [44.0, 9.0, 30.0], [206, 208, 206]);
    m.glass([0.0, 3.0, 0.3], [40.0, 3.4, 30.2], 1.0, BLUE_GLASS);
    m.add(PartShape::Column { sides: 12, top: 0.72 }, [0.0, 9.0, 0.0], [13.0, 37.0, 13.0], WHITE, Finish::Matte);
    m.add(PartShape::Column { sides: 12, top: 1.7 }, [0.0, 46.0, 0.0], [9.6, 7.0, 9.6], WHITE, Finish::Matte);
    m.add(PartShape::Column { sides: 12, top: 1.16 }, [0.0, 53.0, 0.0], [15.0, 6.0, 15.0], BLUE_GLASS, Finish::Glass);
    m.column([0.0, 59.0, 0.0], 18.4, 1.2, 12, 0.94, WHITE);
    m.column([0.0, 60.2, 0.0], 6.0, 2.4, 10, 0.8, [150, 154, 158]);
    m.add(PartShape::Column { sides: 6, top: 0.4 }, [0.0, 62.0, 0.0], [0.5, 9.0, 0.5], RED, Finish::Lit);
    m.build()
}

/// Twin-engined airliner parked with its nose towards `yaw` (0 = front).
fn airliner(m: &mut Model, x: f32, z: f32, yaw: f32, tail: Rgb) {
    let (s, c) = yaw.sin_cos();
    let p = |u: f32, y: f32, v: f32| [x + u * c + v * s, y, z + v * c - u * s];
    m.beam(p(0.0, 5.0, -24.0), p(0.0, 5.0, 26.0), 5.2, 5.2, WHITE, Finish::Metal);
    m.beam(p(0.0, 5.0, 26.0), p(0.0, 4.2, 31.0), 3.4, 3.4, WHITE, Finish::Metal);
    m.beam(p(0.0, 5.6, -24.0), p(0.0, 7.0, -33.0), 3.0, 3.0, WHITE, Finish::Metal);
    m.beam(p(0.0, 7.6, -27.0), p(0.0, 18.0, -34.0), 0.8, 7.0, tail, Finish::Matte);
    for k in [-1.0, 1.0] {
        m.beam(p(k * 2.0, 4.4, 3.0), p(k * 29.0, 6.4, -9.0), 7.0, 0.8, STEEL, Finish::Metal);
        m.beam(p(k * 1.0, 7.0, -30.0), p(k * 10.0, 7.6, -34.0), 3.4, 0.5, STEEL, Finish::Metal);
        m.beam(p(k * 10.0, 2.6, 4.0), p(k * 10.0, 2.6, -1.5), 2.9, 2.9, tail, Finish::Metal);
        m.beam(p(k * 3.2, 0.0, -3.0), p(k * 3.2, 3.2, -3.0), 1.2, 1.4, [30, 30, 32], Finish::Matte);
    }
    m.beam(p(0.0, 0.0, 22.0), p(0.0, 3.0, 22.0), 0.8, 1.0, [30, 30, 32], Finish::Matte);
}

/// Terminal with a curved roof hall and aircraft at its gates. The first terminal has walls that lean outwards.
fn taoyuan_terminal(first: bool) -> Vec<Part> {
    let mut m = Model::default();
    let (w, d) = if first { (210.0, 70.0) } else { (260.0, 84.0) };
    m.add(PartShape::Block { top: if first { 1.1 } else { 1.0 } }, [0.0, 0.0, 0.0], [w, 19.0, d], [150, 172, 184], Finish::Glass);
    m.block([0.0, 7.0, d * 0.5 + 8.0], [w * 1.02, 1.2, 18.0], CONCRETE);
    // Roof as an arch of slabs from the curb to the apron.
    let arch = |t: f32| {
        let v = d * (0.66 - 1.32 * t);
        let rise = if first { (t * std::f32::consts::PI).sin() * 11.0 } else { (t * std::f32::consts::PI).sin().sqrt() * 9.0 };
        [0.0, 19.5 + rise, v]
    };
    for i in 0..10 {
        let (a, b) = (arch(i as f32 / 10.0), arch((i + 1) as f32 / 10.0));
        let (dy, dz) = (b[1] - a[1], b[2] - a[2]);
        // A beam's width lies across its direction, here along the building.
        m.beam([0.0, a[1] - dy * 0.03, a[2] - dz * 0.03], b, w * 1.05, 1.0, if first { [214, 206, 190] } else { WHITE }, Finish::Matte);
    }
    let ribs = if first { 14 } else { 18 };
    for i in 0..ribs {
        let x = -w * 0.5 + w * (i as f32 + 0.5) / ribs as f32;
        m.beam([x, 0.0, d * 0.5 + 14.0], [x, 20.5, d * 0.62], 1.2, 1.6, WHITE, Finish::Matte);
        if !first {
            m.add(PartShape::Block { top: 0.7 }, [x, 26.6, 0.0], [5.0, 3.0, d * 0.7], [170, 196, 206], Finish::Glass);
        }
    }
    m.add(PartShape::Block { top: 1.0 }, [0.0, 16.0, d * 0.5 + 1.6], [w * 0.4, 2.6, 0.6], [250, 250, 244], Finish::Lit);
    // Concourse with jet bridges.
    m.glass([0.0, 3.0, -d * 0.5 - 14.0], [w * 1.5, 10.0, 26.0], 1.0, [150, 172, 184]);
    m.block([0.0, 13.0, -d * 0.5 - 14.0], [w * 1.52, 1.2, 28.0], WHITE);
    for i in 0..5 {
        let x = (i as f32 - 2.0) * w * 0.3;
        let tail = [[196, 96, 140], [30, 110, 76], [232, 170, 50], [40, 80, 160], [200, 50, 44]][i];
        airliner(&mut m, x, -d * 0.5 - 64.0, 0.0, tail);
        m.beam([x + 9.0, 5.4, -d * 0.5 - 26.0], [x + 4.6, 5.0, -d * 0.5 - 40.0], 3.4, 3.4, STEEL, Finish::Metal);
    }
    m.build()
}

/// Harbour below the turtle's tail of Guishan Island: jetty, temple, tunnel mouth and the lagoon's beacon.
fn guishan_harbour() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, -5.0, 60.0], [9.0, 6.6, 90.0], CONCRETE);
    m.block([24.0, -5.0, 100.0], [56.0, 6.6, 8.0], CONCRETE);
    for i in 0..9 {
        m.block([-3.6, 1.6, 22.0 + i as f32 * 10.0], [0.5, 0.7, 0.5], [230, 180, 40]);
    }
    m.column([50.0, 1.6, 100.0], 2.4, 7.0, 10, 0.8, RED);
    m.add(PartShape::Column { sides: 8, top: 0.8 }, [50.0, 8.6, 100.0], [1.4, 1.4, 1.4], [255, 90, 60], Finish::Lit);
    m.hall([-26.0, 1.0, 2.0], [16.0, 9.0, 10.0], [170, 66, 48], ORANGE_TILE, false);
    m.block([22.0, 0.0, 0.0], [26.0, 5.0, 9.0], [196, 190, 176]);
    m.block([22.0, 5.0, 0.0], [27.0, 0.6, 10.0], [120, 128, 120]);
    // White Guanyin on her pedestal beside the lagoon.
    m.column([-48.0, 0.0, 6.0], 5.0, 2.4, 8, 0.9, STONE);
    m.column([-48.0, 2.4, 6.0], 2.2, 5.4, 12, 0.6, WHITE);
    m.add(PartShape::Dome, [-48.0, 7.6, 6.0], [1.3, 1.4, 1.3], WHITE, Finish::Matte);
    m.build()
}

/// Lanyang Museum: a tilted cuesta of stone layers rising out of the wetland.
fn lanyang_museum() -> Vec<Part> {
    let mut m = Model::default();
    let layers = 28;
    for i in 0..layers {
        let y = i as f32 * 1.1;
        // The long side climbs at 20 degrees, the short one leans over at 70.
        let (left, right) = (-46.0 + y * 2.75, 42.0 + y * 0.36);
        if right - left < 1.0 {
            break;
        }
        let k = [0, 14, -10, 6, -16, 20, 2][i as usize % 7];
        let c = [138, 132, 122].map(|v: i32| (v + k) as u8);
        let depth = 38.0 + (i % 3) as f32 * 0.5;
        if i % 9 == 4 {
            m.glass([(left + right) * 0.5, y, 0.0], [right - left - 1.0, 1.15, depth - 1.0], 1.0, [70, 84, 92]);
        } else {
            m.block([(left + right) * 0.5, y, 0.0], [right - left, 1.15, depth], c);
        }
    }
    m.block([-30.0, 0.0, 24.0], [34.0, 6.0, 14.0], [120, 116, 108]);
    m.glass([-30.0, 1.0, 24.4], [30.0, 4.0, 14.0], 1.0, [70, 84, 92]);
    m.build()
}

/// Teahouse with rows of lanterns beside the steps of Shuqi Road in Jiufen; the steps descend to the front.
fn jiufen_teahouse() -> Vec<Part> {
    let mut m = Model::default();
    let (timber, dark) = ([92, 58, 40], [44, 58, 50]);
    let stone = [138, 134, 126];
    for i in 0..56 {
        let z = 8.0 - 0.36 * 28.0 + i as f32 * 0.36;
        m.block([0.0, -10.0, z], [3.4, 13.0 - i as f32 * 0.17, 0.36], stone);
    }
    m.block([9.0, -8.0, 0.0], [13.0, 11.0, 12.0], stone);
    for f in 0..3 {
        let y = 3.0 + f as f32 * 3.3;
        m.block([9.0, y, 0.0], [12.0, 3.0, 11.0], timber);
        for z in [-3.6, 0.0, 3.6] {
            m.add(PartShape::Block { top: 1.0 }, [9.0, y + 0.7, z], [12.1, 1.5, 2.6], [255, 196, 110], Finish::Lit);
        }
        for x in [4.6, 7.5, 10.5, 13.4] {
            m.add(PartShape::Block { top: 1.0 }, [x, y + 0.7, 0.0], [2.0, 1.5, 11.1], [255, 196, 110], Finish::Lit);
        }
        m.block([9.0, y + 3.0, 0.0], [13.8, 0.3, 13.0], dark);
        for i in 0..8 {
            let t = -5.4 + i as f32 * 1.55;
            m.add(PartShape::Column { sides: 8, top: 0.7 }, [2.3, y + 2.2, t], [0.5, 0.62, 0.5], [236, 40, 24], Finish::Lit);
            m.add(PartShape::Column { sides: 8, top: 0.7 }, [9.0 + t, y + 2.2, 6.4], [0.5, 0.62, 0.5], [236, 40, 24], Finish::Lit);
        }
    }
    m.roof([9.0, 13.2, 0.0], [15.0, 3.0, 14.0], 0.7, dark);
    // Houses on the other side and lanterns strung across the steps.
    m.block([-8.0, -8.0, 0.0], [11.0, 18.0, 15.0], [150, 144, 132]);
    m.roof([-8.0, 10.0, 0.0], [12.6, 2.4, 16.6], 0.7, [60, 62, 66]);
    for k in 0..4 {
        let (y, z) = (7.4 - k as f32 * 0.5, -5.0 + k as f32 * 3.6);
        m.beam([-2.6, y, z], [2.8, y, z], 0.05, 0.05, [40, 40, 42], Finish::Matte);
        for i in 0..5 {
            m.add(PartShape::Column { sides: 8, top: 0.7 }, [-2.0 + i as f32, y - 0.7, z], [0.48, 0.6, 0.48], [236, 40, 24], Finish::Lit);
        }
    }
    m.build()
}

fn tropic_monument() -> Vec<Part> {
    let mut m = Model::default();
    m.column([0.0, 0.0, 0.0], 14.0, 3.0, 8, 0.8, STONE);
    m.add(PartShape::Block { top: 0.5 }, [0.0, 3.0, 0.0], [6.0, 13.0, 6.0], WHITE, Finish::Matte);
    m.add(PartShape::Ring, [0.0, 15.0, 0.0], [7.0, 7.0, 0.8], GOLD, Finish::Metal);
    m.build()
}

fn ntu_library() -> Vec<Part> {
    let mut m = Model::default();
    m.block([0.0, 0.0, 0.0], [96.0, 18.0, 62.0], BRICK);
    m.block([0.0, 0.0, 6.0], [44.0, 25.0, 60.0], [172, 98, 72]);
    for i in 0..9 {
        m.glass([-40.0 + i as f32 * 10.0, 5.0, 31.2], [4.2, 10.0, 0.8], 1.0, [70, 84, 92]);
    }
    for x in [-12.0, 0.0, 12.0] {
        m.add(PartShape::Block { top: 0.7 }, [x, 0.0, 36.6], [6.0, 16.0, 1.4], [60, 50, 46], Finish::Matte);
    }
    m.roof([0.0, 25.0, 6.0], [50.0, 7.0, 66.0], 0.5, [128, 66, 50]);
    m.build()
}

fn build() -> Vec<Landmark> {
    type Row = (&'static str, &'static str, f64, f64, f32, f64, Vec<Part>);
    let rows: Vec<Row> = vec![
        ("台北101", "Taipei 101", 25.033_64, 121.564_83, 270.0, 70.0, taipei_101()),
        ("中正紀念堂", "Chiang Kai-shek Memorial Hall", 25.034_59, 121.521_86, 294.0, 60.0, cks_memorial()),
        ("自由廣場牌樓", "Liberty Square Arch", 25.036_33, 121.517_79, 294.0, 25.0, liberty_square_gate()),
        ("國家戲劇院", "National Theater", 25.035_02, 121.518_29, 24.0, 60.0, national_theater(ORANGE_TILE)),
        ("國家音樂廳", "National Concert Hall", 25.037_17, 121.519_31, 204.0, 60.0, national_theater(ORANGE_TILE)),
        ("總統府", "Presidential Office Building", 25.040_08, 121.511_93, 114.0, 80.0, presidential_office()),
        ("圓山大飯店", "The Grand Hotel", 25.078_58, 121.526_35, 190.0, 70.0, grand_hotel()),
        ("艋舺龍山寺", "Longshan Temple", 25.037_16, 121.499_86, 180.0, 40.0, temple(48.0, 66.0, ORANGE_TILE)),
        ("台北車站", "Taipei Main Station", 25.047_75, 121.517_06, 180.0, 70.0, taipei_station()),
        ("國父紀念館", "Sun Yat-sen Memorial Hall", 25.040_02, 121.560_24, 180.0, 60.0, sun_yat_sen_hall()),
        ("臺北大巨蛋", "Taipei Dome", 25.043_66, 121.560_01, 180.0, 95.0, taipei_dome()),
        ("美麗華摩天輪", "Miramar Ferris Wheel", 25.083_45, 121.557_41, 180.0, 55.0, ferris_wheel(70.0, 26.0)),
        ("臺灣大學總圖書館", "NTU Main Library", 25.017_30, 121.540_78, 298.0, 50.0, ntu_library()),
        ("基隆中正公園觀音像", "Keelung Guanyin Statue", 25.130_95, 121.749_66, 270.0, 16.0, guanyin_statue()),
        ("臺中國家歌劇院", "National Taichung Theater", 24.162_78, 120.640_38, 90.0, 50.0, taichung_theater()),
        ("八卦山大佛", "Great Buddha of Baguashan", 24.078_40, 120.548_63, 270.0, 25.0, sitting_buddha(22.0, [70, 62, 56], 4.0)),
        ("文武廟", "Wenwu Temple", 23.869_95, 120.927_40, 200.0, 60.0, wenwu_temple()),
        ("慈恩塔", "Ci'en Pagoda", 23.841_50, 120.920_40, 340.0, 20.0, Model::default().pagoda([0.0, 0.0], 8, 17.0, 9, 4.4, WHITE, ORANGE_TILE).build()),
        ("北港朝天宮", "Beigang Chaotian Temple", 23.567_60, 120.304_40, 180.0, 40.0, temple(44.0, 84.0, ORANGE_TILE)),
        ("北回歸線標誌", "Tropic of Cancer Monument", 23.453_60, 120.411_00, 180.0, 25.0, tropic_monument()),
        ("赤崁樓", "Chihkan Tower", 22.997_47, 120.202_57, 180.0, 40.0, chihkan_tower()),
        ("安平古堡", "Anping Old Fort", 23.001_50, 120.160_60, 180.0, 40.0, anping_fort()),
        ("臺南孔子廟", "Tainan Confucius Temple", 22.990_40, 120.204_20, 180.0, 30.0, temple(40.0, 60.0, RED)),
        ("高雄85大樓", "85 Sky Tower", 22.611_60, 120.300_20, 240.0, 60.0, sky_tower_85()),
        ("龍虎塔", "Dragon and Tiger Pagodas", 22.680_30, 120.291_40, 90.0, 40.0, dragon_tiger_pagodas()),
        ("高雄流行音樂中心", "Kaohsiung Music Center", 22.618_30, 120.287_60, 180.0, 90.0, kaohsiung_music_center()),
        ("佛光大佛", "Fo Guang Big Buddha", 22.757_60, 120.436_50, 135.0, 60.0, sitting_buddha(48.0, BRONZE, 50.0)),
        ("鵝鑾鼻燈塔", "Eluanbi Lighthouse", 21.902_20, 120.852_60, 180.0, 20.0, lighthouse(21.4)),
        ("三仙台跨海步橋", "Sanxiantai Arch Bridge", 23.124_30, 121.412_30, 290.0, 8.0, sanxiantai_bridge()),
        // Positions of the letters, the cranes, the steps and the wharf bridge are approximate.
        ("淡水情人橋", "Tamsui Lover's Bridge", 25.183_40, 121.410_10, 200.0, 10.0, lovers_bridge()),
        ("碧潭吊橋", "Bitan Suspension Bridge", 24.956_22, 121.535_80, 180.0, 10.0, bitan_bridge()),
        ("九份豎崎路", "Shuqi Road, Jiufen", 25.108_33, 121.843_37, 330.0, 16.0, jiufen_teahouse()),
        ("基隆地標", "Keelung Landmark", 25.135_87, 121.736_11, 100.0, 34.0, keelung_letters()),
        ("基隆港橋式起重機", "Keelung Container Cranes", 25.140_60, 121.742_80, 80.0, 60.0, container_cranes(3)),
        ("桃園機場塔台", "Taoyuan Airport Control Tower", 25.079_36, 121.234_00, 135.0, 26.0, taoyuan_tower()),
        // Terminals after their published outlines, aircraft invented.
        ("桃園機場第一航廈", "Taoyuan Airport Terminal 1", 25.081_20, 121.237_60, 45.0, 120.0, taoyuan_terminal(true)),
        ("桃園機場第二航廈", "Taoyuan Airport Terminal 2", 25.076_70, 121.232_10, 45.0, 140.0, taoyuan_terminal(false)),
        ("龜山島", "Guishan Island", 24.843_00, 121.939_50, 200.0, 30.0, guishan_harbour()),
        ("高美燈塔", "Gaomei Lighthouse", 24.312_00, 120.550_30, 300.0, 12.0, banded_lighthouse(38.0, 20, RED, 5)),
        ("富貴角燈塔", "Fuguijiao Lighthouse", 25.298_60, 121.536_30, 0.0, 12.0, banded_lighthouse(18.0, 8, [40, 40, 44], 7)),
        ("三貂角燈塔", "Sandiaojiao Lighthouse", 25.007_70, 122.001_60, 90.0, 12.0, lighthouse(16.5)),
        ("旗後燈塔", "Cihou Lighthouse", 22.615_80, 120.265_60, 300.0, 12.0, lighthouse(15.2)),
        ("蘭陽博物館", "Lanyang Museum", 24.868_90, 121.832_50, 200.0, 60.0, lanyang_museum()),
    ];
    rows.into_iter()
        .map(|(name, name_en, lat, lon, heading_deg, clear_radius_m, parts)| Landmark {
            name,
            name_en,
            pos: latlon_to_world_region(lat, lon),
            heading_deg,
            clear_radius_m,
            parts,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_region::{is_in_region, latlon_to_world_region};

    #[test]
    fn landmarks_are_inside_the_world_and_well_formed() {
        assert!(all().len() >= 25);
        for l in all() {
            let t = l.tile();
            assert!(is_in_region(t[0], t[1]), "{}", l.name);
            assert!(!l.parts.is_empty());
            for p in &l.parts {
                assert!(p.size.iter().all(|s| s.is_finite() && *s > 0.0), "{}", l.name);
            }
        }
    }

    #[test]
    fn signature_heights_match_reality() {
        let h = |n: &str| all().iter().find(|l| l.name == n).unwrap().height_m();
        assert!((h("台北101") - 508.0).abs() < 1.0);
        assert!((h("高雄85大樓") - 378.0).abs() < 1.0);
        assert!((h("中正紀念堂") - 72.0).abs() < 4.0);
    }

    #[test]
    fn landmark_sites_replace_mapped_footprints_only_nearby() {
        let [e, n] = latlon_to_world_region(25.033_64, 121.564_83);
        assert!(is_reserved(e + 20.0, n));
        assert!(!is_reserved(e + 200.0, n + 300.0));
    }
}
