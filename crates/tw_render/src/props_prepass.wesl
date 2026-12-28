// Depth and shadows of what `props_vertex.wesl` moves: both must agree on every position.

import bevy_pbr::prepass::io::{Vertex, VertexOutput, decompress_vertex};
import bevy_pbr::render::{mesh_functions, view_transformations::position_world_to_clip};
import bevy_render::globals::Globals;
import package::motion::{rolled, sway, turned_normal};

@group(0) @binding(1) var<uniform> globals: Globals;

@vertex
fn vertex(packed: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(packed, packed.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(packed.instance_index);
    var code = 1.0;
    var axle = vec2<f32>(0.0, 0.3);
@if(VERTEX_COLORS)
    code = vertex.color.a;
@if(VERTEX_UVS_A)
    axle = vertex.uv;
    let tag = mesh_functions::get_tag(packed.instance_index);
    let position = rolled(vertex.position, axle, code, tag);
    let world = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(position, 1.0));
    out.world_position = vec4<f32>(sway(world.xyz, code, globals.time), 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.unclipped_depth = out.position.z;
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.position.z = min(out.position.z, 1.0);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(NORMAL_PREPASS_OR_DEFERRED_PREPASS && VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(turned_normal(vertex.normal, axle, code, tag), packed.instance_index);
@if(VERTEX_COLORS)
    out.color = vec4<f32>(vertex.color.rgb, 1.0);
@if(MOTION_VECTOR_PREPASS)
    out.previous_world_position = mesh_functions::mesh_position_local_to_world(mesh_functions::get_previous_world_from_local(packed.instance_index), vec4<f32>(position, 1.0));
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = packed.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(packed.instance_index, world_from_local[3]);
    return out;
}
