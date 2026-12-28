// Lettering, notices and grilles stand still; cloth flutters. A vertex alpha of 2 + x marks a point of a flag, x
// grows from the pole (0) to the loose edge (1); see `decals::flag`.
import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, decompress_vertex},
    mesh_functions,
    mesh_view_bindings::globals,
    view_transformations::position_world_to_clip,
};

// x = reach of the loose edge in meters, 0 for no movement at all; y = pace.
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> wind: vec4<f32>;

@vertex
fn vertex(packed: Vertex) -> VertexOutput {
    var out: VertexOutput;
    let vertex = decompress_vertex(packed, packed.instance_index);
    let world_from_local = mesh_functions::get_world_from_local(packed.instance_index);
    var world = mesh_functions::mesh_position_local_to_world(world_from_local, vec4<f32>(vertex.position, 1.0));
    var normal = vec3<f32>(0.0, 1.0, 0.0);
@if(VERTEX_NORMALS)
    normal = mesh_functions::mesh_normal_local_to_world(vertex.normal, packed.instance_index);
@if(VERTEX_COLORS) {
    out.color = vertex.color;
    if vertex.color.a >= 1.5 {
        let loose = vertex.color.a - 2.0;
        out.color.a = 1.0;
        // Both sides of the cloth move the same way.
        let across = normal * select(-1.0, 1.0, normal.x + 0.37 * normal.z > 0.0);
        let t = globals.time * wind.y + dot(world.xz, vec2<f32>(0.7, 0.9));
        let wave = sin(t - loose * 4.5 + world.y * 1.7) + 0.5 * sin(t * 1.7 - loose * 7.0 - world.y * 2.3);
        world = vec4<f32>(world.xyz + across * wave * loose * wind.x, 1.0);
    }
}
    out.world_normal = normal;
    out.world_position = world;
    out.position = position_world_to_clip(world.xyz);
@if(VERTEX_UVS_A)
    out.uv = vertex.uv;
@if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = packed.instance_index;
@if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(packed.instance_index, world_from_local[3]);
    return out;
}
