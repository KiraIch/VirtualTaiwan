// Contact shadows and pools of headlight: every mark is an instance of one square, and its tag says what it is.
//   bits 0-7   strength, 1..=steps
//   bit 8      set for a beam, which has the right half of the texture

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, decompress_vertex},
    mesh_functions,
    view_transformations::position_world_to_clip,
};

struct Tints {
    shadow: vec4<f32>,
    beam: vec4<f32>,
    // x: number of steps up to the full strength.
    steps: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var shapes: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var shapes_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> tints: Tints;

@vertex
fn vertex(packed: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(packed, packed.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(packed.instance_index);
    let tag = mesh_functions::get_tag(packed.instance_index);
    let is_beam = (tag & 256u) != 0u;
    out.world_position = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    out.position = position_world_to_clip(out.world_position.xyz);
@if(VERTEX_NORMALS)
    out.world_normal = vec3<f32>(0.0, 1.0, 0.0);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv + vec2<f32>(select(0.0, 0.5, is_beam), 0.0);
@if(VERTEX_COLORS)
    out.color = select(tints.shadow, tints.beam, is_beam) * (f32(tag & 255u) / tints.steps.x);
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = packed.instance_index;
    return out;
}

// Premultiplied alpha: shadows only cover, beams only add.
@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(shapes, shapes_sampler, in.uv) * in.color;
}
