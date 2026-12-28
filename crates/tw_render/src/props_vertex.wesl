// The standard vertex stage without skins and morph targets, plus wind and rolling wheels.

import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, decompress_vertex},
    mesh_functions,
    mesh_view_bindings::globals,
    view_transformations::position_world_to_clip,
};
import package::motion::{rolled, sway, turned_normal};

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
@if(VERTEX_NORMALS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(turned_normal(vertex.normal, axle, code, tag), packed.instance_index);
    let world = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(position, 1.0));
    out.world_position = vec4<f32>(sway(world.xyz, code, globals.time), 1.0);
    out.position = position_world_to_clip(out.world_position.xyz);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_COLORS)
    out.color = vec4<f32>(vertex.color.rgb, 1.0);
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = packed.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(packed.instance_index, world_from_local[3]);
    return out;
}
