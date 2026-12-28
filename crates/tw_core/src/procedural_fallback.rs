//! Procedural fallback asset generator.
//!
//! When an external CC0 glTF/VRM file listed in `assets/manifest.json` is not present under
//! `assets/cc0_packs/`, the engine deterministically synthesizes primitive geometry using
//! the manifest's AABB dimensions and PBR fallback metadata.

use std::path::{Path, PathBuf};

use crate::contracts::{
    AssetEntry, AssetManifestV1, ColliderShape, ContractError, FallbackShape, PhysicsTier,
    PrimitiveShape,
};

/// Single primitive piece of a procedural fallback model (meters, local asset space).
#[derive(Debug, Clone, PartialEq)]
pub struct FallbackPrimitive {
    pub shape: PrimitiveShape,
    pub local_offset_m: [f32; 3],
    pub size_m: [f32; 3],
    pub base_color_rgba: [f32; 4],
    pub roughness: f32,
    pub metallic: f32,
    pub emissive_rgba: Option<[f32; 4]>,
}

/// Complete fallback description derived purely from an [`AssetEntry`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProceduralFallbackModel {
    pub asset_id: String,
    pub aabb_m: [f32; 3],
    pub collider: ColliderShape,
    pub physics_tier: PhysicsTier,
    pub mass_kg: f32,
    pub primitives: Vec<FallbackPrimitive>,
}

/// Outcome of resolving an asset ID against the local CC0 pack directory.
#[derive(Debug, Clone, PartialEq)]
pub enum AssetResolution {
    ExternalGltf {
        asset_id: String,
        path: PathBuf,
    },
    ProceduralFallback(ProceduralFallbackModel),
}

/// Resolve an asset ID to either an on-disk CC0 glTF path or a procedural fallback model.
pub fn resolve_asset(
    manifest: &AssetManifestV1,
    asset_id: &str,
    workspace_root: &Path,
) -> Result<AssetResolution, ContractError> {
    let entry = manifest
        .get(asset_id)
        .ok_or_else(|| ContractError::AssetNotFound(asset_id.to_string()))?;

    let candidate = workspace_root.join(&entry.cc0_source.local_path);
    if candidate.is_file() {
        return Ok(AssetResolution::ExternalGltf {
            asset_id: entry.id.clone(),
            path: candidate,
        });
    }

    Ok(AssetResolution::ProceduralFallback(generate_fallback_model(
        entry,
    )))
}

/// Generate a deterministic procedural fallback model directly from a manifest entry.
pub fn generate_fallback_model(entry: &AssetEntry) -> ProceduralFallbackModel {
    let fb = &entry.fallback;
    let primitives = match fb.shape {
        FallbackShape::Composite => fb
            .sub_parts
            .iter()
            .map(|part| FallbackPrimitive {
                shape: part.shape,
                local_offset_m: part.offset_m,
                size_m: part.size_m,
                base_color_rgba: part.color_rgba,
                roughness: fb.roughness,
                metallic: fb.metallic,
                emissive_rgba: fb.emissive_rgba,
            })
            .collect(),
        FallbackShape::Box | FallbackShape::Cylinder | FallbackShape::Capsule => {
            let shape = match fb.shape {
                FallbackShape::Box => PrimitiveShape::Box,
                FallbackShape::Cylinder => PrimitiveShape::Cylinder,
                FallbackShape::Capsule => PrimitiveShape::Capsule,
                FallbackShape::Composite => unreachable!(),
            };
            vec![FallbackPrimitive {
                shape,
                local_offset_m: [0.0, entry.aabb_m[1] * 0.5, 0.0],
                size_m: entry.aabb_m,
                base_color_rgba: fb.base_color_rgba,
                roughness: fb.roughness,
                metallic: fb.metallic,
                emissive_rgba: fb.emissive_rgba,
            }]
        }
    };

    ProceduralFallbackModel {
        asset_id: entry.id.clone(),
        aabb_m: entry.aabb_m,
        collider: entry.collider,
        physics_tier: entry.physics_tier,
        mass_kg: entry.mass_kg,
        primitives,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_workspace_manifest() -> (PathBuf, AssetManifestV1) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let raw = std::fs::read_to_string(root.join("assets/manifest.json")).unwrap();
        let manifest = AssetManifestV1::from_json_str(&raw).unwrap();
        (root, manifest)
    }

    #[test]
    fn all_manifest_assets_resolve_to_valid_procedural_fallbacks() {
        let (root, manifest) = load_workspace_manifest();
        for entry in &manifest.assets {
            let resolved = resolve_asset(&manifest, &entry.id, &root)
                .unwrap_or_else(|e| panic!("failed to resolve '{}': {e}", entry.id));

            match resolved {
                AssetResolution::ProceduralFallback(model) => {
                    assert_eq!(model.asset_id, entry.id);
                    assert!(
                        !model.primitives.is_empty(),
                        "fallback for '{}' must contain at least one primitive",
                        entry.id
                    );
                    for prim in &model.primitives {
                        for (i, s) in prim.size_m.iter().copied().enumerate() {
                            assert!(
                                s.is_finite() && s > 0.0,
                                "asset '{}' primitive size[{i}] must be positive, got {s}",
                                entry.id
                            );
                        }
                    }
                }
                AssetResolution::ExternalGltf { .. } => {
                    panic!("expected procedural fallback when cc0_packs is empty")
                }
            }
        }
    }

    #[test]
    fn missing_asset_id_returns_error() {
        let (root, manifest) = load_workspace_manifest();
        let err = resolve_asset(&manifest, "tw_nonexistent_asset", &root);
        assert!(matches!(err, Err(ContractError::AssetNotFound(_))));
    }

    #[test]
    fn resolves_external_gltf_when_file_present() {
        let (_, manifest) = load_workspace_manifest();
        let tmp_root = std::env::temp_dir().join("tw_fallback_ext_test");
        let entry = &manifest.assets[0];
        let full_path = tmp_root.join(&entry.cc0_source.local_path);
        std::fs::create_dir_all(full_path.parent().unwrap()).unwrap();
        std::fs::write(&full_path, b"glTF").unwrap();

        let resolved = resolve_asset(&manifest, &entry.id, &tmp_root).unwrap();
        let _ = std::fs::remove_dir_all(&tmp_root);

        match resolved {
            AssetResolution::ExternalGltf { asset_id, path } => {
                assert_eq!(asset_id, entry.id);
                assert!(path.ends_with(&entry.cc0_source.local_path));
            }
            AssetResolution::ProceduralFallback(_) => {
                panic!("expected ExternalGltf when file exists on disk")
            }
        }
    }
}
