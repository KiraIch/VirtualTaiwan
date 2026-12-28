//! External CC0 models: `assets/cc0_packs/<asset id>.glb` replaces the procedural model of the manifest entry, and
//! `player_avatar.glb` (or `.vrm`) the player's body.
//!
//! A file is baked into plain vertex-coloured geometry once at the start: every texture and color ends up in the
//! vertices, glowing materials in the glow mesh. So it goes through the same merging, pooling and shared materials
//! as the procedural models and costs no extra draw calls. In exchange, fine texture detail between vertices, metallic
//! surfaces and animations are lost.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::prelude::*;

use crate::props::Model;

pub type ModelTable = HashMap<String, Model>;

pub const AVATAR: &str = "player_avatar";

#[derive(Resource, Default)]
pub struct ExternalModels {
    /// Base on the ground, centered, front towards -z, as large as the manifest says.
    pub table: Arc<ModelTable>,
    /// Nothing is loading any more; models that appear later would miss what has been merged before.
    pub settled: bool,
}

/// With the asset folder, which only native programs can look into.
pub struct ExternalModelsPlugin(#[cfg_attr(target_arch = "wasm32", allow(dead_code))] pub String);

impl Plugin for ExternalModelsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ExternalModels>().insert_resource(reader::Files::new(&self.0)).add_systems(PreUpdate, reader::read);
    }
}

mod reader {
    use std::collections::HashSet;
    use std::sync::Arc;

    use bevy::asset::{LoadState, RenderAssetUsages};
    use bevy::gltf::{Gltf, GltfLoaderSettings, GltfMaterial, GltfMesh, GltfNode};
    use bevy::mesh::{PrimitiveTopology, VertexAttributeValues};
    use bevy::prelude::*;

    use super::{ExternalModels, ModelTable, AVATAR};
    use crate::mesh_kit::MeshBuf;
    use crate::props::Model;
    use crate::LoadedManifest;

    const AVATAR_HEIGHT_M: f32 = 1.72;
    /// Models are copied into the meshes of every tile, so they have to be light.
    const MAX_TRIANGLES: usize = 12_000;

    struct File {
        id: String,
        /// Box to fit into.
        size: Vec3,
        handle: Handle<Gltf>,
    }

    #[derive(Resource)]
    pub struct Files {
        #[cfg(not(target_arch = "wasm32"))]
        root: std::path::PathBuf,
        /// `build_web.sh` lists the files, because browsers cannot look into a folder.
        #[cfg(target_arch = "wasm32")]
        list: Option<Handle<crate::world_stream::JsonAsset>>,
        loading: Option<Vec<File>>,
        done: ModelTable,
    }

    impl Files {
        pub fn new(root: &str) -> Self {
            let _ = root;
            Self {
                #[cfg(not(target_arch = "wasm32"))]
                root: root.into(),
                #[cfg(target_arch = "wasm32")]
                list: None,
                loading: None,
                done: ModelTable::default(),
            }
        }
    }

    #[derive(bevy::ecs::system::SystemParam)]
    pub struct Sources<'w> {
        server: Res<'w, AssetServer>,
        files: Res<'w, Assets<Gltf>>,
        nodes: Res<'w, Assets<GltfNode>>,
        meshes: Res<'w, Assets<GltfMesh>>,
        materials: Res<'w, Assets<GltfMaterial>>,
        geometry: Res<'w, Assets<Mesh>>,
        images: Res<'w, Assets<Image>>,
        #[cfg(target_arch = "wasm32")]
        lists: Res<'w, Assets<crate::world_stream::JsonAsset>>,
    }

    pub fn read(mut models: ResMut<ExternalModels>, mut files: ResMut<Files>, manifest: Res<LoadedManifest>, src: Sources) {
        if models.settled {
            return;
        }
        let files = &mut *files;
        let Some(loading) = &mut files.loading else {
            #[cfg(not(target_arch = "wasm32"))]
            let is_there = |path: &str| files.root.join(path).is_file();
            #[cfg(target_arch = "wasm32")]
            let listed: Vec<String> = {
                let h = files.list.get_or_insert_with(|| src.server.load("cc0_packs/index.json"));
                match src.lists.get(&*h) {
                    Some(doc) => serde_json::from_slice(&doc.0).unwrap_or_default(),
                    None if matches!(src.server.load_state(&*h), LoadState::Failed(_)) => Vec::new(),
                    None => return,
                }
            };
            #[cfg(target_arch = "wasm32")]
            let is_there = |path: &str| path.strip_prefix("cc0_packs/").is_some_and(|f| listed.iter().any(|l| l == f));

            let entries = manifest.0.assets.iter().map(|a| {
                let path = a.cc0_source.local_path.trim_start_matches("assets/").to_string();
                (a.id.clone(), path, Vec3::from_array(a.aabb_m))
            });
            let person = |ext: &str| (AVATAR.to_string(), format!("cc0_packs/{AVATAR}.{ext}"), Vec3::new(f32::MAX, AVATAR_HEIGHT_M, f32::MAX));
            let mut seen = HashSet::new();
            let found = entries.chain([person("vrm"), person("glb")]).filter(|(id, path, _)| is_there(path) && seen.insert(id.clone()));
            files.loading = Some(
                found
                    .map(|(id, path, size)| {
                        info!("External model {path} replaces {id}");
                        // Baked once and dropped again, nothing of it goes to the graphics card.
                        let settings = |s: &mut GltfLoaderSettings| {
                            (s.load_meshes, s.load_materials) = (RenderAssetUsages::MAIN_WORLD, RenderAssetUsages::MAIN_WORLD);
                            (s.load_cameras, s.load_lights, s.load_animations) = (false, false, false);
                        };
                        File { id, size, handle: src.server.load_builder().with_settings(settings).load(path) }
                    })
                    .collect(),
            );
            return;
        };
        let done = &mut files.done;
        loading.retain(|f| {
            if src.server.is_loaded_with_dependencies(&f.handle) {
                match bake(&f.handle, &src).and_then(|m| fit(m, f.size)) {
                    Ok(m) => {
                        done.insert(f.id.clone(), m);
                    }
                    Err(e) => warn!("External model of {} is not usable: {e}; the procedural one stays", f.id),
                }
                return false;
            }
            let failed = matches!(src.server.load_state(&f.handle), LoadState::Failed(_)) || src.server.recursive_dependency_load_state(&f.handle).is_failed();
            if failed {
                warn!("External model of {} cannot be read; the procedural one stays", f.id);
            }
            !failed
        });
        if loading.is_empty() {
            models.table = Arc::new(std::mem::take(done));
            models.settled = true;
        }
    }

    /// All triangles of the file in its own space.
    fn bake(file: &Handle<Gltf>, src: &Sources) -> Result<Model, String> {
        let gltf = src.files.get(file).ok_or("no document")?;
        let inner: HashSet<_> = gltf.nodes.iter().filter_map(|n| src.nodes.get(n)).flat_map(|n| n.children.iter().map(|c| c.id())).collect();
        let mut open: Vec<_> = gltf.nodes.iter().filter(|n| !inner.contains(&n.id())).map(|n| (n.clone(), GlobalTransform::IDENTITY)).collect();
        let mut model = Model::default();
        while let Some((h, parent)) = open.pop() {
            let Some(node) = src.nodes.get(&h) else { continue };
            let at = parent * node.transform;
            open.extend(node.children.iter().map(|c| (c.clone(), at)));
            for p in node.mesh.iter().filter_map(|m| src.meshes.get(m)).flat_map(|m| &m.primitives) {
                let Some(mesh) = src.geometry.get(&p.mesh) else { continue };
                let paint = p.material.as_ref().and_then(|m| src.materials.get(m));
                let glows = paint.is_some_and(|m| m.emissive.red.max(m.emissive.green).max(m.emissive.blue) > 0.05);
                push(if glows { &mut model.glow } else { &mut model.body }, mesh, &at, paint, glows, &src.images)?;
            }
        }
        match model.body.triangles() + model.glow.triangles() {
            0 => Err("it has no triangles".into()),
            n if n > MAX_TRIANGLES => Err(format!("{n} triangles, at most {MAX_TRIANGLES} are allowed")),
            _ => Ok(model),
        }
    }

    fn push(out: &mut MeshBuf, mesh: &Mesh, at: &GlobalTransform, paint: Option<&GltfMaterial>, glows: bool, images: &Assets<Image>) -> Result<(), String> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return Ok(());
        }
        let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION).and_then(|a| a.as_float3()).ok_or("positions are not plain numbers")?;
        let normals = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).and_then(|a| a.as_float3());
        if normals.is_some_and(|n| n.len() != positions.len()) {
            return Err("normals and positions differ in number".into());
        }
        let uvs = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
            Some(VertexAttributeValues::Float32x2(v)) => Some(v),
            _ => None,
        };
        let colors = match mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
            Some(VertexAttributeValues::Float32x4(v)) => Some(v),
            _ => None,
        };
        let texture = paint.and_then(|m| if glows { m.emissive_texture.as_ref() } else { m.base_color_texture.as_ref() }).and_then(|t| images.get(t));
        let base = paint.map_or(LinearRgba::WHITE, |m| if glows { m.emissive } else { m.base_color.to_linear() });
        let color = |i: usize| {
            let mut c = base.to_vec3();
            if let (Some(img), Some(uv)) = (texture, uvs.and_then(|v| v.get(i))) {
                let texel = |t: f32, n: u32| ((t.rem_euclid(1.0) * n as f32) as u32).min(n.saturating_sub(1));
                if let Ok(t) = img.get_color_at(texel(uv[0], img.width()), texel(uv[1], img.height())) {
                    c *= t.to_linear().to_vec3();
                }
            }
            if let Some(k) = colors.and_then(|v| v.get(i)) {
                c *= Vec3::new(k[0], k[1], k[2]);
            }
            // Alpha 1: stands still, see `motion.wesl`.
            [c.x, c.y, c.z, 1.0]
        };
        let m = at.affine();
        let turn = m.matrix3.inverse().transpose();
        let mirrored = m.matrix3.determinant() < 0.0;
        let order: Vec<usize> = mesh.indices().map_or_else(|| (0..positions.len()).collect(), |i| i.iter().collect());
        let start = out.pos.len() as u32;
        if let Some(normals) = normals {
            for (i, (p, n)) in positions.iter().zip(normals).enumerate() {
                out.vertex(m.transform_point3(Vec3::from_array(*p)), (turn * Vec3A::from_array(*n)).normalize_or(Vec3A::Y).into(), [0.0; 2], color(i));
            }
        }
        for &[a, b, c] in order.as_chunks::<3>().0 {
            let (b, c) = if mirrored { (c, b) } else { (b, c) };
            if a.max(b).max(c) >= positions.len() {
                return Err("an index points outside of the mesh".into());
            }
            if normals.is_some() {
                out.tri(start + a as u32, start + b as u32, start + c as u32);
            } else {
                let [p, q, r] = [a, b, c].map(|i| m.transform_point3(Vec3::from_array(positions[i])));
                out.flat_tri(p, q, r, color(a));
            }
        }
        Ok(())
    }

    /// Scales evenly into the box, puts the base on the ground and turns the front from +z to -z.
    fn fit(mut model: Model, size: Vec3) -> Result<Model, String> {
        let points = || model.body.pos.iter().chain(&model.glow.pos).map(|p| Vec3::from_array(*p));
        let (lo, hi) = points().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let extent = hi - lo;
        if !extent.is_finite() || extent.max_element() < 1e-4 {
            return Err("it has no size".into());
        }
        let k = (size / extent.max(Vec3::splat(1e-4))).min_element();
        let foot = Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5);
        for m in [&mut model.body, &mut model.glow] {
            for p in &mut m.pos {
                let q = (Vec3::from_array(*p) - foot) * k;
                *p = [-q.x, q.y, -q.z];
            }
            for n in &mut m.nor {
                *n = [-n[0], n[1], -n[2]];
            }
        }
        Ok(model)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use bevy::asset::AssetPlugin;
    use bevy::gltf::GltfPlugin;
    use bevy::image::{CompressedImageFormatSupport, CompressedImageFormats, ImagePlugin};
    use bevy::world_serialization::WorldSerializationPlugin;
    use tw_core::contracts::AssetManifestV1;

    use super::*;
    use crate::LoadedManifest;

    /// Smallest useful file: a red box of 1 x 2 x 1 m and, twice as high on a scaled node, a glowing one.
    fn tiny_glb() -> Vec<u8> {
        let corners: Vec<[f32; 3]> = (0..8).map(|i| [(i & 1) as f32 - 0.5, (i >> 1 & 1) as f32 * 2.0, (i >> 2 & 1) as f32 - 0.5]).collect();
        let faces: [[u16; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut bin: Vec<u8> = corners.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        bin.extend(faces.iter().flat_map(|f| [f[0], f[1], f[2], f[0], f[2], f[3]]).flat_map(u16::to_le_bytes));
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "scene": 0,
            "scenes": [{ "nodes": [0] }],
            "nodes": [{ "mesh": 0, "children": [1] }, { "mesh": 1, "translation": [0.0, 2.0, 0.25], "scale": [0.5, 1.0, 0.5] }],
            "meshes": [
                { "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1, "material": 0 }] },
                { "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1, "material": 1 }] }
            ],
            "materials": [
                { "pbrMetallicRoughness": { "baseColorFactor": [0.8, 0.1, 0.05, 1.0] } },
                { "emissiveFactor": [1.0, 0.9, 0.5] }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 8, "type": "VEC3", "min": [-0.5, 0.0, -0.5], "max": [0.5, 2.0, 0.5] },
                { "bufferView": 1, "componentType": 5123, "count": 36, "type": "SCALAR" }
            ],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 96 }, { "buffer": 0, "byteOffset": 96, "byteLength": 72 }],
            "buffers": [{ "byteLength": 168 }]
        });
        let mut text = json.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut out = Vec::new();
        out.extend(b"glTF");
        for v in [2, (12 + 8 + text.len() + 8 + bin.len()) as u32, text.len() as u32] {
            out.extend(v.to_le_bytes());
        }
        out.extend(b"JSON");
        out.extend(&text);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(&bin);
        out
    }

    fn load(files: &[(&str, Vec<u8>)], name: &str) -> ModelTable {
        let root = std::env::temp_dir().join(format!("virtual-taiwan-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("cc0_packs")).unwrap();
        for (f, bytes) in files {
            std::fs::write(root.join("cc0_packs").join(f), bytes).unwrap();
        }
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/manifest.json")).unwrap();
        let folder = root.display().to_string();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin { file_path: folder.clone(), ..default() }, ImagePlugin::default(), bevy::mesh::MeshPlugin, WorldSerializationPlugin))
            .insert_resource(CompressedImageFormatSupport(CompressedImageFormats::NONE))
            .insert_resource(LoadedManifest(Arc::new(AssetManifestV1::from_json_str(&raw).unwrap())))
            .add_plugins((GltfPlugin::default(), ExternalModelsPlugin(folder)));
        app.finish();
        app.cleanup();
        for _ in 0..1000 {
            app.update();
            if app.world().resource::<ExternalModels>().settled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let models = app.world().resource::<ExternalModels>();
        assert!(models.settled, "loading never ended");
        let table = (*models.table).clone();
        std::fs::remove_dir_all(&root).unwrap();
        table
    }

    #[test]
    fn a_glb_replaces_the_procedural_model_and_fills_its_box() {
        let table = load(&[("tw_trash_bin.glb", tiny_glb()), ("player_avatar.glb", tiny_glb()), ("tw_sofa_2seat.glb", b"not a model".to_vec())], "glb");
        // The broken file and everything without a file stay procedural.
        assert_eq!(table.len(), 2, "{:?}", table.keys());
        let m = &table["tw_trash_bin"];
        assert_eq!((m.body.triangles(), m.glow.triangles()), (12, 12));
        let all: Vec<Vec3> = m.body.pos.iter().chain(&m.glow.pos).map(|p| Vec3::from_array(*p)).collect();
        let hi = all.iter().copied().reduce(Vec3::max).unwrap();
        let lo = all.iter().copied().reduce(Vec3::min).unwrap();
        // The box of the manifest is 0.95 x 1.05 x 0.5 m; four meters of height decide.
        assert!((hi.y - 1.05).abs() < 1e-3 && lo.y.abs() < 1e-3 && (hi.x + lo.x).abs() < 1e-3, "{lo} {hi}");
        assert!((m.body.col[0][0] - 0.8).abs() < 1e-3 && m.body.col.iter().all(|c| c[3] == 1.0));
        // The part in front (+z in the file) ends up in front in the game (-z).
        let z = m.glow.pos.iter().map(|p| p[2]).sum::<f32>();
        assert!(z < 0.0, "{z}");
        for t in m.body.idx.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(m.body.pos[i as usize]));
            let n = (b - a).cross(c - a);
            assert!(n.dot(Vec3::from_array(m.body.nor[t[0] as usize])) > 0.0 && n.dot(a + b + c - Vec3::new(0.0, 0.7875, 0.0)) > 0.0);
        }
        let tall = table[AVATAR].glow.pos.iter().map(|p| p[1]).fold(0.0, f32::max);
        assert!((tall - 1.72).abs() < 1e-3, "{tall}");
    }

    #[test]
    fn without_files_everything_stays_procedural() {
        assert!(load(&[], "none").is_empty());
    }

    /// Writes the test model for a look at it in the game: `VT_TEST_GLB=<file> cargo test -p tw_render write_test_glb -- --ignored`.
    #[test]
    #[ignore = "writes a file"]
    fn write_test_glb() {
        std::fs::write(std::env::var("VT_TEST_GLB").unwrap(), tiny_glb()).unwrap();
    }
}
