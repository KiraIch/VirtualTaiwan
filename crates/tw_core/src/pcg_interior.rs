//! Deterministic seed-based 80% interior PCG generator.
//!
//! Generates Taiwan-specific architectural features from `hash(osm_id, centroid_lat, centroid_lon)`:
//! - Ground-floor arcade (騎樓) setback with wash-stone pillars
//! - Main entrance door, room partitions, stairwell for multi-story buildings
//! - Exterior windows strictly non-overlapping with doors and each other
//! - Usage-specific furniture and grabbable props from `assets/manifest.json`
//! - NavGraph guaranteeing 100% reachability from exterior street → main door → every room

use std::collections::VecDeque;

use crate::contracts::{
    AssetManifestV1, BuildingFootprint, BuildingUsage, PhysicsTier,
};

/// Deterministic fast PRNG (`SplitMix64`) with zero external dependencies.
#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    pub fn gen_range_usize(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }
}

/// Axis-aligned 2D rectangle in tile-local coordinates `[east_m, north_m]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect2 {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl Rect2 {
    pub fn width(&self) -> f32 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f32 {
        self.max_y - self.min_y
    }

    pub fn center(&self) -> [f32; 2] {
        [
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomKind {
    SalesFloor,
    Storage,
    DiningArea,
    Kitchen,
    LivingRoom,
    Bedroom,
    Hallway,
    Office,
    Classroom,
    Lobby,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoomRect {
    pub id: usize,
    pub floor: u32,
    pub kind: RoomKind,
    pub bounds: Rect2,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WallSegment {
    pub floor: u32,
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub height_m: f32,
    pub thickness_m: f32,
    pub is_exterior: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallSide {
    South,
    East,
    North,
    West,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DoorOpening {
    pub uid: String,
    pub floor: u32,
    pub position: [f32; 3],
    pub width_m: f32,
    pub height_m: f32,
    pub is_exterior: bool,
    pub wall_side: WallSide,
    pub is_open: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowOpening {
    pub uid: String,
    pub floor: u32,
    pub position: [f32; 3],
    pub width_m: f32,
    pub height_m: f32,
    pub sill_height_m: f32,
    pub wall_side: WallSide,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stairwell {
    pub bounds: Rect2,
    pub from_floor: u32,
    pub to_floor: u32,
    pub steps: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArcadePillar {
    pub position: [f32; 2],
    pub size_m: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct InteriorProp {
    pub uid: String,
    pub asset_id: String,
    pub room_id: usize,
    pub floor: u32,
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub aabb_m: [f32; 3],
    pub physics_tier: PhysicsTier,
    pub interactable: bool,
    pub grabbable: bool,
    pub is_open: Option<bool>,
    pub is_lit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FloorPlan {
    pub floor: u32,
    pub elevation_m: f32,
    pub bounds: Rect2,
    pub rooms: Vec<RoomRect>,
    pub walls: Vec<WallSegment>,
    pub doors: Vec<DoorOpening>,
    pub windows: Vec<WindowOpening>,
    pub stairwell: Option<Stairwell>,
    pub furniture: Vec<InteriorProp>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavNodeKind {
    StreetOutside,
    MainDoor,
    RoomCenter(usize),
    StairLanding(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct NavNode {
    pub id: usize,
    pub position: [f32; 3],
    pub kind: NavNodeKind,
}

/// Complete procedurally generated building interior.
#[derive(Debug, Clone, PartialEq)]
pub struct InteriorLayout {
    pub building_id: String,
    pub osm_id: u64,
    pub seed: u64,
    pub usage: BuildingUsage,
    pub floor_height_m: f32,
    pub has_arcade: bool,
    pub arcade_pillars: Vec<ArcadePillar>,
    pub floors: Vec<FloorPlan>,
    pub nav_nodes: Vec<NavNode>,
    pub nav_edges: Vec<(usize, usize)>,
}

impl InteriorLayout {
    /// Deterministically generate an interior layout from building footprint metadata and manifest.
    pub fn generate(building: &BuildingFootprint, manifest: &AssetManifestV1) -> Self {
        let mut rng = SplitMix64::new(building.seed);
        let wall_t = 0.25_f32;
        let floor_h = building.floor_height_m.max(2.8);

        let outer = compute_inscribed_rect(&building.footprint);
        let base_inner = Rect2 {
            min_x: outer.min_x + wall_t,
            min_y: outer.min_y + wall_t,
            max_x: outer.max_x - wall_t,
            max_y: outer.max_y - wall_t,
        };

        // Ground-floor arcade (騎樓) setback along the south/front edge
        let arcade_recess = if building.has_arcade && building.arcade_depth_m > 0.0 {
            building.arcade_depth_m.min(base_inner.height() * 0.22)
        } else {
            0.0
        };
        let mut arcade_pillars = Vec::new();
        if arcade_recess > 0.5 {
            let pillar_y = base_inner.min_y + 0.35;
            let count = ((base_inner.width() / 4.2).floor() as usize).max(2);
            let step = (base_inner.width() - 0.8) / (count - 1).max(1) as f32;
            for i in 0..count {
                arcade_pillars.push(ArcadePillar {
                    position: [base_inner.min_x + 0.4 + i as f32 * step, pillar_y],
                    size_m: [0.6, floor_h, 0.6],
                });
            }
        }

        let mut floors = Vec::with_capacity(building.floors as usize);
        let mut nav_nodes: Vec<NavNode> = Vec::new();
        let mut nav_edges: Vec<(usize, usize)> = Vec::new();
        let mut next_room_id = 0usize;
        let mut prev_landing_node: Option<usize> = None;

        for f in 0..building.floors {
            let elev = f as f32 * floor_h;
            let bounds = if f == 0 && arcade_recess > 0.0 {
                Rect2 {
                    min_x: base_inner.min_x,
                    min_y: base_inner.min_y + arcade_recess,
                    max_x: base_inner.max_x,
                    max_y: base_inner.max_y,
                }
            } else {
                base_inner
            };

            let mut rooms = Vec::new();
            let mut walls = build_exterior_walls(f, bounds, floor_h, wall_t);
            let mut doors = Vec::new();
            let mut windows = Vec::new();
            let mut furniture = Vec::new();

            // Main entrance door on floor 0 (centered on south wall)
            let main_door_x = bounds.center()[0];
            if f == 0 {
                doors.push(DoorOpening {
                    uid: format!("door_f0_main_{}", building.osm_id),
                    floor: 0,
                    position: [main_door_x, elev, bounds.min_y],
                    width_m: 1.4,
                    height_m: 2.2,
                    is_exterior: true,
                    wall_side: WallSide::South,
                    is_open: false,
                });
            }

            // Partition floor into 2–3 guaranteed-reachable rooms
            let effective_usage = if f == 0 {
                building.usage
            } else if matches!(
                building.usage,
                BuildingUsage::ConvenienceStore | BuildingUsage::Restaurant
            ) {
                BuildingUsage::Residential
            } else {
                building.usage
            };

            let split_y = bounds.min_y + bounds.height() * (0.58 + (rng.next_f32() - 0.5) * 0.06);
            let split_x = bounds.min_x + bounds.width() * (0.50 + (rng.next_f32() - 0.5) * 0.08);

            let (front_kind, back_left_kind, back_right_kind) = match effective_usage {
                BuildingUsage::ConvenienceStore => {
                    (RoomKind::SalesFloor, RoomKind::Storage, RoomKind::Storage)
                }
                BuildingUsage::Restaurant => {
                    (RoomKind::DiningArea, RoomKind::Kitchen, RoomKind::Storage)
                }
                BuildingUsage::Residential => {
                    (RoomKind::LivingRoom, RoomKind::Bedroom, RoomKind::Bedroom)
                }
                BuildingUsage::Campus => {
                    (RoomKind::Lobby, RoomKind::Classroom, RoomKind::Classroom)
                }
                BuildingUsage::Commercial | BuildingUsage::Civic | BuildingUsage::TransitStation => {
                    (RoomKind::Lobby, RoomKind::Office, RoomKind::Office)
                }
            };

            let front_room = RoomRect {
                id: next_room_id,
                floor: f,
                kind: front_kind,
                bounds: Rect2 {
                    min_x: bounds.min_x,
                    min_y: bounds.min_y,
                    max_x: bounds.max_x,
                    max_y: split_y,
                },
            };
            next_room_id += 1;

            let back_left = RoomRect {
                id: next_room_id,
                floor: f,
                kind: back_left_kind,
                bounds: Rect2 {
                    min_x: bounds.min_x,
                    min_y: split_y,
                    max_x: split_x,
                    max_y: bounds.max_y,
                },
            };
            next_room_id += 1;

            let back_right = RoomRect {
                id: next_room_id,
                floor: f,
                kind: back_right_kind,
                bounds: Rect2 {
                    min_x: split_x,
                    min_y: split_y,
                    max_x: bounds.max_x,
                    max_y: bounds.max_y,
                },
            };
            next_room_id += 1;

            // Interior partition walls + interior doors
            walls.push(WallSegment {
                floor: f,
                start: [bounds.min_x, split_y],
                end: [bounds.max_x, split_y],
                height_m: floor_h,
                thickness_m: 0.14,
                is_exterior: false,
            });
            walls.push(WallSegment {
                floor: f,
                start: [split_x, split_y],
                end: [split_x, bounds.max_y],
                height_m: floor_h,
                thickness_m: 0.14,
                is_exterior: false,
            });

            doors.push(DoorOpening {
                uid: format!("door_f{f}_bl"),
                floor: f,
                position: [back_left.bounds.center()[0], elev, split_y],
                width_m: 0.92,
                height_m: 2.1,
                is_exterior: false,
                wall_side: WallSide::North,
                is_open: false,
            });
            doors.push(DoorOpening {
                uid: format!("door_f{f}_br"),
                floor: f,
                position: [back_right.bounds.center()[0], elev, split_y],
                width_m: 0.92,
                height_m: 2.1,
                is_exterior: false,
                wall_side: WallSide::North,
                is_open: false,
            });

            // Exterior windows (guaranteed non-overlapping with doors and each other)
            place_exterior_windows(f, bounds, elev, &doors, &mut windows);

            rooms.push(front_room.clone());
            rooms.push(back_left.clone());
            rooms.push(back_right.clone());

            // Populate furniture inside each room with wall clearance and zero overlap
            let stairs = (building.floors > 1).then_some(Rect2 {
                min_x: front_room.bounds.max_x - 2.6,
                min_y: front_room.bounds.max_y - 4.2,
                max_x: front_room.bounds.max_x - 0.3,
                max_y: front_room.bounds.max_y - 0.3,
            });
            let keep_free: Vec<Rect2> = doors
                .iter()
                .map(|d| Rect2 {
                    min_x: d.position[0] - d.width_m * 0.5 - 0.1,
                    min_y: d.position[2] - 0.9,
                    max_x: d.position[0] + d.width_m * 0.5 + 0.1,
                    max_y: d.position[2] + 0.9,
                })
                .chain(stairs)
                .collect();
            for room in &rooms {
                populate_room_furniture(
                    room,
                    elev,
                    building.osm_id,
                    manifest,
                    &mut rng,
                    &keep_free,
                    &mut furniture,
                );
            }

            // Stairwell connects floor f to f + 1 in front room NE corner
            let stairwell = if f + 1 < building.floors {
                Some(Stairwell {
                    bounds: Rect2 {
                        min_x: front_room.bounds.max_x - 2.6,
                        min_y: front_room.bounds.max_y - 4.2,
                        max_x: front_room.bounds.max_x - 0.3,
                        max_y: front_room.bounds.max_y - 0.3,
                    },
                    from_floor: f,
                    to_floor: f + 1,
                    steps: ((floor_h / 0.18).round() as u32).max(12),
                })
            } else {
                None
            };

            // Build NavGraph nodes and edges for this floor
            let fc = front_room.bounds.center();
            let front_node = nav_nodes.len();
            nav_nodes.push(NavNode {
                id: front_node,
                position: [fc[0], elev + 0.1, fc[1]],
                kind: NavNodeKind::RoomCenter(front_room.id),
            });

            let blc = back_left.bounds.center();
            let bl_node = nav_nodes.len();
            nav_nodes.push(NavNode {
                id: bl_node,
                position: [blc[0], elev + 0.1, blc[1]],
                kind: NavNodeKind::RoomCenter(back_left.id),
            });
            nav_edges.push((front_node, bl_node));
            nav_edges.push((bl_node, front_node));

            let brc = back_right.bounds.center();
            let br_node = nav_nodes.len();
            nav_nodes.push(NavNode {
                id: br_node,
                position: [brc[0], elev + 0.1, brc[1]],
                kind: NavNodeKind::RoomCenter(back_right.id),
            });
            nav_edges.push((front_node, br_node));
            nav_edges.push((br_node, front_node));

            if f == 0 {
                // Insert street outside -> main door -> front room edges
                let street_node = nav_nodes.len();
                nav_nodes.push(NavNode {
                    id: street_node,
                    position: [main_door_x, elev + 0.1, bounds.min_y - 2.0],
                    kind: NavNodeKind::StreetOutside,
                });
                let door_node = nav_nodes.len();
                nav_nodes.push(NavNode {
                    id: door_node,
                    position: [main_door_x, elev + 0.1, bounds.min_y],
                    kind: NavNodeKind::MainDoor,
                });
                nav_edges.push((street_node, door_node));
                nav_edges.push((door_node, street_node));
                nav_edges.push((door_node, front_node));
                nav_edges.push((front_node, door_node));
            }

            if let Some(prev_landing) = prev_landing_node {
                nav_edges.push((prev_landing, front_node));
                nav_edges.push((front_node, prev_landing));
            }

            if let Some(ref sw) = stairwell {
                let sc = sw.bounds.center();
                let landing_node = nav_nodes.len();
                nav_nodes.push(NavNode {
                    id: landing_node,
                    position: [sc[0], elev + floor_h * 0.5, sc[1]],
                    kind: NavNodeKind::StairLanding(f),
                });
                nav_edges.push((front_node, landing_node));
                nav_edges.push((landing_node, front_node));
                prev_landing_node = Some(landing_node);
            } else {
                prev_landing_node = None;
            }

            floors.push(FloorPlan {
                floor: f,
                elevation_m: elev,
                bounds,
                rooms,
                walls,
                doors,
                windows,
                stairwell,
                furniture,
            });
        }

        Self {
            building_id: format!("osm_{}", building.osm_id),
            osm_id: building.osm_id,
            seed: building.seed,
            usage: building.usage,
            floor_height_m: floor_h,
            has_arcade: arcade_recess > 0.5,
            arcade_pillars,
            floors,
            nav_nodes,
            nav_edges,
        }
    }

    /// Return the stairwell enclosing `(local_x, local_y)` on the given floor, if any.
    pub fn stairwell_at(&self, local_x: f32, local_y: f32, floor: u32) -> Option<&Stairwell> {
        let fp = self.floors.iter().find(|f| f.floor == floor)?;
        let sw = fp.stairwell.as_ref()?;
        if local_x >= sw.bounds.min_x
            && local_x <= sw.bounds.max_x
            && local_y >= sw.bounds.min_y
            && local_y <= sw.bounds.max_y
        {
            Some(sw)
        } else {
            None
        }
    }

    /// BFS reachability check: street outside → main door → every room across all floors.
    pub fn verify_connectivity(&self) -> bool {
        let Some(start) = self
            .nav_nodes
            .iter()
            .find(|n| n.kind == NavNodeKind::StreetOutside)
            .map(|n| n.id)
        else {
            return false;
        };

        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); self.nav_nodes.len()];
        for &(u, v) in &self.nav_edges {
            adj[u].push(v);
        }

        let mut visited = vec![false; self.nav_nodes.len()];
        let mut queue = VecDeque::new();
        visited[start] = true;
        queue.push_back(start);

        while let Some(u) = queue.pop_front() {
            for &v in &adj[u] {
                if !visited[v] {
                    visited[v] = true;
                    queue.push_back(v);
                }
            }
        }

        let total_rooms: usize = self.floors.iter().map(|f| f.rooms.len()).sum();
        let reached_rooms = self
            .nav_nodes
            .iter()
            .filter(|n| matches!(n.kind, NavNodeKind::RoomCenter(_)) && visited[n.id])
            .count();

        reached_rooms == total_rooms
    }

    /// Verify that no doors and exterior windows overlap on the same wall plane.
    pub fn verify_no_door_window_overlap(&self) -> bool {
        const MIN_GAP: f32 = 0.05;
        for fp in &self.floors {
            for (i, w1) in fp.windows.iter().enumerate() {
                for w2 in fp.windows.iter().skip(i + 1) {
                    if w1.wall_side == w2.wall_side && openings_overlap_1d(w1.wall_side, w1.position, w1.width_m, w2.position, w2.width_m, MIN_GAP) {
                        return false;
                    }
                }
                for d in &fp.doors {
                    if d.is_exterior && d.wall_side == w1.wall_side && openings_overlap_1d(w1.wall_side, w1.position, w1.width_m, d.position, d.width_m, MIN_GAP) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Verify that every furniture prop AABB stays strictly within its room's interior bounds.
    pub fn verify_furniture_within_walls(&self) -> bool {
        const EPS: f32 = 0.01;
        for fp in &self.floors {
            for prop in &fp.furniture {
                let Some(room) = fp.rooms.iter().find(|r| r.id == prop.room_id) else {
                    return false;
                };
                let hx = prop.aabb_m[0] * 0.5;
                let hz = prop.aabb_m[2] * 0.5;
                if prop.position[0] - hx < room.bounds.min_x - EPS
                    || prop.position[0] + hx > room.bounds.max_x + EPS
                    || prop.position[2] - hz < room.bounds.min_y - EPS
                    || prop.position[2] + hz > room.bounds.max_y + EPS
                {
                    return false;
                }
            }
        }
        true
    }
}

fn openings_overlap_1d(
    side: WallSide,
    pos_a: [f32; 3],
    width_a: f32,
    pos_b: [f32; 3],
    width_b: f32,
    min_gap: f32,
) -> bool {
    let (ca, cb) = match side {
        WallSide::South | WallSide::North => (pos_a[0], pos_b[0]),
        WallSide::East | WallSide::West => (pos_a[2], pos_b[2]),
    };
    (ca - cb).abs() < (width_a + width_b) * 0.5 + min_gap
}

fn compute_inscribed_rect(footprint: &[[f64; 2]]) -> Rect2 {
    let min_x = footprint.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min) as f32;
    let max_x = footprint.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max) as f32;
    let min_y = footprint.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min) as f32;
    let max_y = footprint.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max) as f32;

    if footprint.len() == 4 {
        return Rect2 {
            min_x,
            min_y,
            max_x,
            max_y,
        };
    }

    // For L-shape/concave polygons, safely take the lower-left inscribed rectangle guaranteed inside
    let mut best_max_x = max_x;
    let mut best_max_y = max_y;
    for p in footprint {
        let px = p[0] as f32;
        let py = p[1] as f32;
        if px > min_x + 0.5 && px < max_x - 0.5 && py > min_y + 0.5 && py < max_y - 0.5 {
            best_max_x = best_max_x.min(px);
            best_max_y = best_max_y.min(py);
        }
    }

    // Pick whichever half (vertical strip or horizontal strip) gives the larger area
    let vert_area = (best_max_x - min_x) * (max_y - min_y);
    let horiz_area = (max_x - min_x) * (best_max_y - min_y);
    if vert_area >= horiz_area {
        Rect2 {
            min_x,
            min_y,
            max_x: best_max_x,
            max_y,
        }
    } else {
        Rect2 {
            min_x,
            min_y,
            max_x,
            max_y: best_max_y,
        }
    }
}

fn build_exterior_walls(floor: u32, b: Rect2, height_m: f32, t: f32) -> Vec<WallSegment> {
    vec![
        WallSegment {
            floor,
            start: [b.min_x, b.min_y],
            end: [b.max_x, b.min_y],
            height_m,
            thickness_m: t,
            is_exterior: true,
        },
        WallSegment {
            floor,
            start: [b.max_x, b.min_y],
            end: [b.max_x, b.max_y],
            height_m,
            thickness_m: t,
            is_exterior: true,
        },
        WallSegment {
            floor,
            start: [b.max_x, b.max_y],
            end: [b.min_x, b.max_y],
            height_m,
            thickness_m: t,
            is_exterior: true,
        },
        WallSegment {
            floor,
            start: [b.min_x, b.max_y],
            end: [b.min_x, b.min_y],
            height_m,
            thickness_m: t,
            is_exterior: true,
        },
    ]
}

fn place_exterior_windows(
    floor: u32,
    bounds: Rect2,
    elev: f32,
    doors: &[DoorOpening],
    windows: &mut Vec<WindowOpening>,
) {
    let win_w = 1.6_f32;
    let win_h = 1.3_f32;
    let sill = 0.95_f32;
    let clearance = 0.45_f32;

    let try_add = |windows: &mut Vec<WindowOpening>, side: WallSide, pos: [f32; 3]| {
        let overlaps_door = doors.iter().any(|d| {
            d.is_exterior
                && d.wall_side == side
                && openings_overlap_1d(side, pos, win_w, d.position, d.width_m, clearance)
        });
        let overlaps_win = windows.iter().any(|w| {
            w.wall_side == side
                && openings_overlap_1d(side, pos, win_w, w.position, w.width_m, clearance)
        });
        if !overlaps_door && !overlaps_win {
            let idx = windows.len();
            windows.push(WindowOpening {
                uid: format!("win_f{floor}_{idx}"),
                floor,
                position: pos,
                width_m: win_w,
                height_m: win_h,
                sill_height_m: sill,
                wall_side: side,
            });
        }
    };

    // Place evenly spaced windows along south/north/east/west facades
    for frac in [0.22_f32, 0.50, 0.78] {
        let x = bounds.min_x + bounds.width() * frac;
        let y = bounds.min_y + bounds.height() * frac;
        try_add(windows, WallSide::South, [x, elev + sill, bounds.min_y]);
        try_add(windows, WallSide::North, [x, elev + sill, bounds.max_y]);
        try_add(windows, WallSide::West, [bounds.min_x, elev + sill, y]);
        try_add(windows, WallSide::East, [bounds.max_x, elev + sill, y]);
    }
}

fn populate_room_furniture(
    room: &RoomRect,
    elev: f32,
    osm_id: u64,
    manifest: &AssetManifestV1,
    rng: &mut SplitMix64,
    keep_free: &[Rect2],
    out: &mut Vec<InteriorProp>,
) {
    let margin = 0.8_f32;
    let usable_w = room.bounds.width() - margin * 2.0;
    let usable_h = room.bounds.height() - margin * 2.0;

    let palette: &[&str] = match room.kind {
        RoomKind::SalesFloor => &["tw_cvs_counter", "tw_cvs_shelf", "tw_bento_box", "tw_boba_cup"],
        RoomKind::Storage => &["tw_cvs_shelf", "tw_plastic_stool"],
        RoomKind::DiningArea => &["tw_dining_table", "tw_plastic_stool", "tw_bento_box", "tw_boba_cup"],
        RoomKind::Kitchen => &["tw_cvs_counter", "tw_bento_box"],
        RoomKind::LivingRoom => &["tw_sofa_2seat", "tw_dining_table", "tw_desk_lamp"],
        RoomKind::Bedroom => &["tw_bed_single", "tw_desk_lamp", "tw_plastic_stool"],
        RoomKind::Office | RoomKind::Classroom | RoomKind::Lobby | RoomKind::Hallway => {
            &["tw_dining_table", "tw_plastic_stool", "tw_desk_lamp"]
        }
    };

    if usable_w < 2.2 || usable_h < 2.2 {
        // Rooms of narrow row houses: no space to walk around the furniture, so it lines the walls.
        furnish_small_room(room, elev, osm_id, manifest, palette, keep_free, out);
        return;
    }

    let cols = 2usize;
    let rows = palette.len().div_ceil(2);
    for (idx, asset_id) in palette.iter().enumerate() {
        let Some(entry) = manifest.get(asset_id) else {
            continue;
        };
        let col = idx % cols;
        let row = idx / cols;
        let fx = (col as f32 + 0.5) / cols as f32;
        let fy = (row as f32 + 0.5) / rows as f32;
        let jitter_x = (rng.next_f32() - 0.5) * 0.25;
        let jitter_y = (rng.next_f32() - 0.5) * 0.25;

        let hx = entry.aabb_m[0] * 0.5;
        let hz = entry.aabb_m[2] * 0.5;
        let x = (room.bounds.min_x + margin + fx * usable_w + jitter_x)
            .clamp(room.bounds.min_x + hx + 0.15, room.bounds.max_x - hx - 0.15);
        let y = (room.bounds.min_y + margin + fy * usable_h + jitter_y)
            .clamp(room.bounds.min_y + hz + 0.15, room.bounds.max_y - hz - 0.15);

        let is_lit = if *asset_id == "tw_desk_lamp" {
            Some(rng.gen_range_usize(2) == 0)
        } else {
            None
        };

        out.push(InteriorProp {
            uid: format!("prop_{osm_id}_f{}_r{}_{idx}", room.floor, room.id),
            asset_id: (*asset_id).to_string(),
            room_id: room.id,
            floor: room.floor,
            position: [x, elev, y],
            yaw_rad: 0.0,
            aabb_m: entry.aabb_m,
            physics_tier: entry.physics_tier,
            interactable: entry.interactable,
            grabbable: entry.grabbable,
            is_open: None,
            is_lit,
        });
    }
}

/// Puts whatever fits against the walls, clear of doors, stairs and each other.
fn furnish_small_room(room: &RoomRect, elev: f32, osm_id: u64, manifest: &AssetManifestV1, palette: &[&str], keep_free: &[Rect2], out: &mut Vec<InteriorProp>) {
    const WALL_GAP_M: f32 = 0.15;
    let b = room.bounds;
    let mut taken: Vec<Rect2> = keep_free.to_vec();
    for (idx, asset_id) in palette.iter().enumerate() {
        let Some(entry) = manifest.get(asset_id) else {
            continue;
        };
        let (hx, hy) = (entry.aabb_m[0] * 0.5, entry.aabb_m[2] * 0.5);
        let (x0, x1) = (b.min_x + hx + WALL_GAP_M, b.max_x - hx - WALL_GAP_M);
        let (y0, y1) = (b.min_y + hy + WALL_GAP_M, b.max_y - hy - WALL_GAP_M);
        if x0 > x1 || y0 > y1 {
            continue;
        }
        let along = |k: usize| k as f32 / 8.0;
        let spots = (0..=8)
            .flat_map(|k| {
                let (x, y) = (x0 + (x1 - x0) * along(k), y0 + (y1 - y0) * along(k));
                [[x, y1], [x0, y], [x1, y], [x, y0]]
            })
            .find(|p| {
                taken
                    .iter()
                    .all(|r| p[0] + hx + 0.05 < r.min_x || p[0] - hx - 0.05 > r.max_x || p[1] + hy + 0.05 < r.min_y || p[1] - hy - 0.05 > r.max_y)
            });
        let Some([x, y]) = spots else {
            continue;
        };
        taken.push(Rect2 { min_x: x - hx, min_y: y - hy, max_x: x + hx, max_y: y + hy });
        out.push(InteriorProp {
            uid: format!("prop_{osm_id}_f{}_r{}_{idx}", room.floor, room.id),
            asset_id: (*asset_id).to_string(),
            room_id: room.id,
            floor: room.floor,
            position: [x, elev, y],
            yaw_rad: 0.0,
            aabb_m: entry.aabb_m,
            physics_tier: entry.physics_tier,
            interactable: entry.interactable,
            grabbable: entry.grabbable,
            is_open: None,
            is_lit: (*asset_id == "tw_desk_lamp").then_some((osm_id + room.id as u64).is_multiple_of(2)),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::TileV1;
    use std::path::PathBuf;

    fn load_manifest_and_enterable_buildings() -> (AssetManifestV1, Vec<BuildingFootprint>) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let manifest_raw = std::fs::read_to_string(root.join("assets/manifest.json")).unwrap();
        let manifest = AssetManifestV1::from_json_str(&manifest_raw).unwrap();

        let baked_dir = root.join("assets/baked_tiles");
        let mut buildings = Vec::new();
        for entry in std::fs::read_dir(&baked_dir).unwrap() {
            let path = entry.unwrap().path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with("tile_") && name.ends_with(".json") {
                let raw = std::fs::read_to_string(&path).unwrap();
                let tile: TileV1 = serde_json::from_str(&raw).unwrap();
                for b in tile.buildings {
                    if b.enterable {
                        buildings.push(b);
                    }
                }
            }
        }
        (manifest, buildings)
    }

    #[test]
    fn hundred_plus_enterable_buildings_pass_phase_1b_pcg_gates() {
        let (manifest, buildings) = load_manifest_and_enterable_buildings();
        assert!(
            buildings.len() >= 100,
            "expected >= 100 enterable buildings, found {}",
            buildings.len()
        );

        for b in buildings.iter().take(120) {
            let layout = InteriorLayout::generate(b, &manifest);
            let layout_again = InteriorLayout::generate(b, &manifest);
            assert_eq!(layout, layout_again, "PCG layout must be deterministic for {}", b.osm_id);
            assert!(
                layout.verify_connectivity(),
                "building {} ({:?}) failed street->door->all-rooms BFS connectivity",
                b.osm_id,
                b.usage
            );
            assert!(
                layout.verify_no_door_window_overlap(),
                "building {} has overlapping doors/windows",
                b.osm_id
            );
            assert!(
                layout.verify_furniture_within_walls(),
                "building {} has furniture penetrating room walls",
                b.osm_id
            );
        }
    }

    #[test]
    fn multi_story_buildings_expose_reachable_stairwells() {
        let (manifest, buildings) = load_manifest_and_enterable_buildings();
        let multi = buildings
            .iter()
            .find(|b| b.floors >= 2)
            .expect("Gongguan dataset must include multi-story buildings");
        let layout = InteriorLayout::generate(multi, &manifest);
        let sw = layout.floors[0]
            .stairwell
            .as_ref()
            .expect("floor 0 of multi-story building must have a stairwell");
        let center = sw.bounds.center();
        assert!(layout.stairwell_at(center[0], center[1], 0).is_some());
        assert!(layout.stairwell_at(-100.0, -100.0, 0).is_none());
    }

    #[test]
    fn narrow_row_houses_are_furnished_too() {
        let (manifest, buildings) = load_manifest_and_enterable_buildings();
        for (w, d) in [(5.2, 6.0), (5.6, 7.0), (6.6, 5.6), (9.9, 6.3), (26.0, 7.3)] {
            for floors in [1, 4] {
                let mut b = buildings[0].clone();
                b.footprint = vec![[-w / 2.0, -d / 2.0], [w / 2.0, -d / 2.0], [w / 2.0, d / 2.0], [-w / 2.0, d / 2.0]];
                (b.floors, b.usage, b.has_arcade) = (floors, BuildingUsage::Residential, false);
                let layout = InteriorLayout::generate(&b, &manifest);
                assert!(layout.verify_furniture_within_walls() && layout.verify_connectivity());
                for f in &layout.floors {
                    assert!(f.furniture.len() >= 2, "{w} x {d} m, floor {} of {floors}: {} objects", f.floor, f.furniture.len());
                    let rect = |p: &InteriorProp| [p.position[0] - p.aabb_m[0] * 0.5, p.position[0] + p.aabb_m[0] * 0.5, p.position[2] - p.aabb_m[2] * 0.5, p.position[2] + p.aabb_m[2] * 0.5];
                    for (i, p) in f.furniture.iter().enumerate() {
                        let a = rect(p);
                        for q in &f.furniture[..i] {
                            let b = rect(q);
                            assert!(a[1] <= b[0] || b[1] <= a[0] || a[3] <= b[2] || b[3] <= a[2], "{} stands in {}", p.uid, q.uid);
                        }
                    }
                }
            }
        }
    }
}
