//! Compact delta save/load layer recording only deviations from deterministic PCG seeds.

use std::collections::BTreeMap;
use std::path::Path;

use crate::contracts::{
    ContractError, DeltaSaveV1, ObjectDelta, PlayerTransform, WeatherState, SCHEMA_VERSION_V1,
};
use crate::pcg_interior::InteriorLayout;

/// In-memory map of object deltas keyed by `(building_id, object_uid)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeltaStore {
    entries: BTreeMap<(String, String), ObjectDelta>,
}

impl DeltaStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn record_delta(&mut self, delta: ObjectDelta) {
        self.entries
            .insert((delta.building_id.clone(), delta.object_uid.clone()), delta);
    }

    pub fn get(&self, building_id: &str, object_uid: &str) -> Option<&ObjectDelta> {
        self.entries
            .get(&(building_id.to_string(), object_uid.to_string()))
    }

    /// Apply stored deltas onto a freshly generated deterministic PCG interior layout.
    pub fn apply_to_interior(&self, layout: &mut InteriorLayout) {
        for fp in &mut layout.floors {
            for door in &mut fp.doors {
                if let Some(d) = self.get(&layout.building_id, &door.uid) {
                    if let Some(is_open) = d.state.is_open {
                        door.is_open = is_open;
                    }
                    door.position = d.transform.position;
                }
            }
            for prop in &mut fp.furniture {
                if let Some(d) = self.get(&layout.building_id, &prop.uid) {
                    prop.position = d.transform.position;
                    if let Some(is_lit) = d.state.is_lit {
                        prop.is_lit = Some(is_lit);
                    }
                    if let Some(is_open) = d.state.is_open {
                        prop.is_open = Some(is_open);
                    }
                }
            }
        }
    }

    pub fn to_save_v1(
        &self,
        save_id: &str,
        updated_at_unix_s: u64,
        world_time_s: f64,
        weather: WeatherState,
        tw_chaos: f32,
        player_transform: PlayerTransform,
    ) -> Result<DeltaSaveV1, ContractError> {
        let save = DeltaSaveV1 {
            schema_version: SCHEMA_VERSION_V1.to_string(),
            save_id: save_id.to_string(),
            updated_at_unix_s,
            world_time_s,
            weather,
            tw_chaos,
            player_transform,
            deltas: self.entries.values().cloned().collect(),
        };
        save.validate()?;
        Ok(save)
    }

    pub fn from_save_v1(save: &DeltaSaveV1) -> Result<Self, ContractError> {
        save.validate()?;
        let mut store = Self::new();
        for delta in &save.deltas {
            store.record_delta(delta.clone());
        }
        Ok(store)
    }

    pub fn save_to_file(&self, path: &Path, save: &DeltaSaveV1) -> Result<(), String> {
        save.validate().map_err(|e| e.to_string())?;
        let json = serde_json::to_string_pretty(save).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn load_from_file(path: &Path) -> Result<(Self, DeltaSaveV1), String> {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let save: DeltaSaveV1 = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let store = Self::from_save_v1(&save).map_err(|e| e.to_string())?;
        Ok((store, save))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::{
        AssetManifestV1, BuildingFootprint, BuildingUsage, ObjectState, ObjectTransform,
        compute_building_seed,
    };
    use std::path::PathBuf;

    #[test]
    fn delta_save_round_trips_with_sub_1e4_accuracy() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let manifest_raw = std::fs::read_to_string(root.join("assets/manifest.json")).unwrap();
        let manifest = AssetManifestV1::from_json_str(&manifest_raw).unwrap();

        let building = BuildingFootprint {
            osm_id: 9_990_001,
            name: Some("測試超商".to_string()),
            centroid_lat: 25.0151,
            centroid_lon: 121.5346,
            footprint: vec![[10.0, 10.0], [26.0, 10.0], [26.0, 26.0], [10.0, 26.0]],
            floors: 2,
            floor_height_m: 3.4,
            usage: BuildingUsage::ConvenienceStore,
            has_arcade: true,
            arcade_depth_m: 3.6,
            arcade_sides: vec![0],
            enterable: true,
            seed: compute_building_seed(9_990_001, 25.0151, 121.5346),
        };

        let layout = InteriorLayout::generate(&building, &manifest);
        let door = &layout.floors[0].doors[0];
        let prop = &layout.floors[0].furniture[2]; // tw_bento_box

        let moved_pos = [prop.position[0] + 1.2537, prop.position[1] + 0.42, prop.position[2] - 0.8842];
        let mut store = DeltaStore::new();
        store.record_delta(ObjectDelta {
            building_id: layout.building_id.clone(),
            object_uid: prop.uid.clone(),
            transform: ObjectTransform {
                position: moved_pos,
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
            state: ObjectState::default(),
        });
        store.record_delta(ObjectDelta {
            building_id: layout.building_id.clone(),
            object_uid: door.uid.clone(),
            transform: ObjectTransform {
                position: door.position,
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
            state: ObjectState {
                is_open: Some(true),
                is_lit: None,
                custom_flags: BTreeMap::new(),
            },
        });

        let save = store
            .to_save_v1(
                "phase1b_test",
                1_798_367_613,
                43_200.0,
                WeatherState::Sunny,
                0.5,
                PlayerTransform {
                    position: [15.0, 9.0, 12.0],
                    yaw_rad: 0.0,
                    pitch_rad: 0.0,
                },
            )
            .unwrap();

        let tmp_path = std::env::temp_dir().join("tw_delta_save_test.json");
        store.save_to_file(&tmp_path, &save).unwrap();
        let (reloaded_store, _reloaded_save) = DeltaStore::load_from_file(&tmp_path).unwrap();
        let _ = std::fs::remove_file(&tmp_path);

        let mut fresh_layout = InteriorLayout::generate(&building, &manifest);
        reloaded_store.apply_to_interior(&mut fresh_layout);

        let restored_prop = fresh_layout.floors[0]
            .furniture
            .iter()
            .find(|p| p.uid == prop.uid)
            .unwrap();
        for i in 0..3 {
            let err = (restored_prop.position[i] - moved_pos[i]).abs();
            assert!(err < 1e-4, "axis {i} restore error {err} >= 1e-4");
        }

        let restored_door = fresh_layout.floors[0]
            .doors
            .iter()
            .find(|d| d.uid == door.uid)
            .unwrap();
        assert!(restored_door.is_open, "door open state must persist");
    }

    #[test]
    fn multi_building_delta_save_preserves_world_meta() {
        let mut store = DeltaStore::new();
        for b_idx in 0..5 {
            store.record_delta(ObjectDelta {
                building_id: format!("osm_{}", 2000 + b_idx),
                object_uid: format!("lamp_{b_idx}"),
                transform: ObjectTransform {
                    position: [b_idx as f32 * 3.1234, 1.5, -2.25],
                    rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0, 1.0, 1.0],
                },
                state: ObjectState {
                    is_open: None,
                    is_lit: Some(b_idx % 2 == 0),
                    custom_flags: BTreeMap::new(),
                },
            });
        }
        let save = store
            .to_save_v1(
                "world_meta_test",
                1_798_367_999,
                73_800.0,
                WeatherState::Typhoon,
                0.85,
                PlayerTransform {
                    position: [384.0, 10.7, -640.0],
                    yaw_rad: 0.42,
                    pitch_rad: -0.08,
                },
            )
            .unwrap();
        let json = serde_json::to_string(&save).unwrap();
        let parsed: DeltaSaveV1 = serde_json::from_str(&json).unwrap();
        let reloaded = DeltaStore::from_save_v1(&parsed).unwrap();
        assert_eq!(reloaded.len(), 5);
        assert_eq!(parsed.weather, WeatherState::Typhoon);
        assert!((parsed.tw_chaos - 0.85).abs() < 1e-6);
        assert!((parsed.world_time_s - 73_800.0).abs() < 1e-6);
    }
}
