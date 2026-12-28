//! Materials with their own shaders. The sources are compiled into the program, so they load the same way on
//! the desktop and from any sub-path of a web server.

use bevy::asset::embedded_asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;

/// Water surface: the shader moves the ripples, so the material itself never changes.
pub type WaterMaterial = ExtendedMaterial<StandardMaterial, Ripples>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct Ripples {
    /// Tangent-space normals. Slots below 100 belong to the standard material.
    #[texture(100)]
    #[sampler(101)]
    pub normals: Handle<Image>,
    /// See [`Haze`].
    #[uniform(102)]
    pub mist: Vec4,
}

impl MaterialExtension for Ripples {
    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/water.wesl".into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }
}

/// Building walls whose windows go dark one by one.
pub type FacadeMaterial = ExtendedMaterial<StandardMaterial, WindowLights>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct WindowLights {
    /// `x`: fraction of the lit windows whose lights are still on.
    /// `y`: 1 with rooms behind the windows.
    #[uniform(100)]
    pub on: Vec4,
    /// See [`Haze`].
    #[uniform(101)]
    pub mist: Vec4,
}

impl MaterialExtension for WindowLights {
    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/facade.wesl".into()
    }
}

/// Lettering, notices, grilles and flags cut out of one texture; only the flags move.
pub type DecalMaterial = ExtendedMaterial<StandardMaterial, Flutter>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
pub struct Flutter {
    /// `x`: reach of the loose edge of a flag in meters, `y`: pace.
    #[uniform(100)]
    pub wind: Vec4,
}

impl MaterialExtension for Flutter {
    fn vertex_shader() -> ShaderRef {
        "embedded://tw_render/decals_vertex.wesl".into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }
}

/// Everything with plain vertex colors: street furniture, vehicles, people, landmarks.
pub type PropsMaterial = ExtendedMaterial<StandardMaterial, Haze>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
pub struct Haze {
    /// Mist on low ground, see `mist.wesl`. `x`: density per meter, `y`: height of its bottom, `z`: thickness.
    #[uniform(100)]
    pub mist: Vec4,
}

impl MaterialExtension for Haze {
    fn vertex_shader() -> ShaderRef {
        "embedded://tw_render/props_vertex.wesl".into()
    }

    fn prepass_vertex_shader() -> ShaderRef {
        "embedded://tw_render/props_prepass.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/props.wesl".into()
    }
}

/// Terrain, textured from the side where it is steep.
pub type GroundMaterial = ExtendedMaterial<StandardMaterial, Slopes>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct Slopes {
    /// See [`Haze`].
    #[uniform(100)]
    pub mist: Vec4,
    #[texture(101)]
    #[sampler(102)]
    pub grain: Handle<Image>,
}

impl MaterialExtension for Slopes {
    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/ground.wesl".into()
    }
}

/// Carriageways with puddles in the rain.
pub type AsphaltMaterial = ExtendedMaterial<StandardMaterial, Puddles>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
pub struct Puddles {
    /// `x`: fill level of the puddles, `y`: strength of the falling rain.
    #[uniform(100)]
    pub water: Vec4,
    /// See [`Haze`].
    #[uniform(101)]
    pub mist: Vec4,
}

impl MaterialExtension for Puddles {
    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/asphalt.wesl".into()
    }
}

/// Lamps of every traffic light; the uniform says which ones are lit, see [`crate::signal_lamps`].
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
pub struct SignalMaterial {
    #[uniform(0)]
    pub lit: [UVec4; 16],
}

impl Material for SignalMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/signal.wesl".into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }
}

/// Shadows and beams on the road, see [`crate::ground_marks`]. The tag of an instance holds its kind and strength,
/// so that all of them share one mesh and one draw call.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct MarkMaterial {
    #[texture(0)]
    #[sampler(1)]
    pub shapes: Handle<Image>,
    /// Premultiplied color at full strength.
    #[uniform(2)]
    pub shadow: Vec4,
    #[uniform(2)]
    pub beam: Vec4,
    /// `x`: number of steps up to the full strength.
    #[uniform(2)]
    pub steps: Vec4,
}

impl MarkMaterial {
    /// Draws the marks over the road they lie on.
    const DEPTH_BIAS: f32 = 60.0;
}

impl Material for MarkMaterial {
    fn vertex_shader() -> ShaderRef {
        "embedded://tw_render/marks.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/marks.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }

    fn depth_bias(&self) -> f32 {
        Self::DEPTH_BIAS
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, _: &MeshVertexBufferLayoutRef, _: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.bias.constant = Self::DEPTH_BIAS as i32;
        }
        Ok(())
    }
}

/// Colors of the sky dome in linear light.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
pub struct SkyMaterial {
    #[uniform(0)]
    pub zenith: Vec4,
    #[uniform(0)]
    pub horizon: Vec4,
    /// Dusk glow around the sun.
    #[uniform(0)]
    pub glow: Vec4,
    /// Direction to the sun; `w` is the strength of its halo.
    #[uniform(0)]
    pub sun: Vec4,
}

impl Material for SkyMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://tw_render/sky.wesl".into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, _: &MeshVertexBufferLayoutRef, _: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        // The dome is seen from inside.
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

pub struct ShadersPlugin;

impl Plugin for ShadersPlugin {
    fn build(&self, app: &mut App) {
        bevy::shader::load_shader_library!(app, "mist.wesl");
        bevy::shader::load_shader_library!(app, "motion.wesl");
        embedded_asset!(app, "props.wesl");
        embedded_asset!(app, "props_vertex.wesl");
        embedded_asset!(app, "props_prepass.wesl");
        embedded_asset!(app, "decals_vertex.wesl");
        embedded_asset!(app, "ground.wesl");
        embedded_asset!(app, "water.wesl");
        embedded_asset!(app, "sky.wesl");
        embedded_asset!(app, "facade.wesl");
        embedded_asset!(app, "asphalt.wesl");
        embedded_asset!(app, "signal.wesl");
        embedded_asset!(app, "marks.wesl");
        app.add_plugins((MaterialPlugin::<WaterMaterial>::default(), MaterialPlugin::<FacadeMaterial>::default(), MaterialPlugin::<SkyMaterial>::default()));
        app.add_plugins((MaterialPlugin::<AsphaltMaterial>::default(), MaterialPlugin::<SignalMaterial>::default(), MaterialPlugin::<MarkMaterial>::default()));
        app.add_plugins((MaterialPlugin::<PropsMaterial>::default(), MaterialPlugin::<GroundMaterial>::default(), MaterialPlugin::<DecalMaterial>::default()));
    }
}
