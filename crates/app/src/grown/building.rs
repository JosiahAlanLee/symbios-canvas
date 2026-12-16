//! Buildings (canvas #28): a CGA shape grammar's rules, as symbios-shape reads them, one statement a line, derived
//! from its start rule on a lot centred on its node, its terminals held to [`MAX_BUILDING_TERMINALS`], each meshed
//! by bevy_symbios_shape's profiled mesh, as its own spawner meshes one, and placed where its scope stands.
//!
//! - A line that is empty or starts with `//` is skipped; every other line is a statement: a rule, an `attr`, a
//!   `const` or a `style`.
//! - An `attr` the node gives takes the place of the grammar's own value, as the crate's `set_attr` sets it.
//! - Each terminal's colour is the one bevy_symbios_shape gives a terminal it has no material for: a hue from its
//!   material's name, or its mesh's, at a saturation of 0.4 and a lightness of 0.6. The terminals of a colour are one
//!   mesh, so that a building of thousands of terminals is a handful of entities.

use bevy::mesh::Indices;
use bevy::prelude::*;
use bevy_symbios_shape::mesh::build_profiled_mesh_with;
use bevy_symbios_shape::scope_to_transform;
use symbios_canvas_protocol::grown::{
    BUILDING_START, BuildingAt, BuildingGiven, GrownAt, MAX_BUILDING_TERMINALS,
};
use symbios_canvas_protocol::scene::Bounds;
use symbios_canvas_protocol::{Code, Failure, SceneNode};
use symbios_shape::grammar::parse_statement;
use symbios_shape::{Interpreter, Quat as DQuat, Scope, ShapeModel, Vec3 as DVec3};

use super::Part;

/// The model the building `given` derives, as `at` reads its numbers: its statements read, its attrs set, derived from
/// its start rule on its lot. An error, in the canvas's words, for a line that does not read or a derivation that
/// fails, past the terminals' cap among them.
fn model_of(given: &BuildingGiven, at: &BuildingAt) -> Result<ShapeModel, String> {
    let mut interpreter = Interpreter::new();
    for (index, line) in given.rules.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let statement = parse_statement(line)
            .map_err(|error| format!("its line {} does not read: {error}", index + 1))?;
        interpreter
            .add_statement(statement)
            .map_err(|error| format!("its line {} is refused: {error}", index + 1))?;
    }
    for (name, value) in &at.attr {
        interpreter.set_attr(name.clone(), *value);
    }
    interpreter.seed = at.seed;
    interpreter.max_terminals = MAX_BUILDING_TERMINALS;
    let [width, depth] = at.lot;
    let lot = Scope::new(
        DVec3::new(-width / 2.0, 0.0, -depth / 2.0),
        DQuat::IDENTITY,
        DVec3::new(width, 0.0, depth),
    );
    let start = given.start.as_deref().unwrap_or(BUILDING_START);
    interpreter.derive(lot, start).map_err(|error| {
        format!(
            "it does not derive from `{start}`, within {MAX_BUILDING_TERMINALS} terminals: {error}"
        )
    })
}

/// Checks the building `node` gives, `given`, at `at`, as it is put: its rules read and derive, as it stands at rest;
/// and gives its bounds at rest, round its origin, from where its terminals stand.
pub fn check(given: &BuildingGiven, node: &SceneNode, at: &str) -> Result<Bounds, Failure> {
    let Some(GrownAt::Building(rest)) = node.grown_at(&|_| None) else {
        return Err(Failure::new(
            Code::Internal,
            format!("`{at}` reads as no building"),
            "this is a bug in the canvas: report it with the command",
        ));
    };
    let model = model_of(given, &rest).map_err(|why| {
        Failure::new(
            Code::BadContent,
            format!("`{at}.rules` does not derive a building: {why}"),
            "give the grammar as symbios-shape reads it, one statement a line, such as \
             `Lot --> Extrude(9) Comp(Faces) { Top: Roof | Side: Wall }`, and a `start` among its rules",
        )
    })?;
    Ok(bounds_of(&model, rest.lot))
}

/// Where the terminals of `model` stand, each scope's eight corners, and the lot of sides `lot` under them.
fn bounds_of(model: &ShapeModel, lot: [f64; 2]) -> Bounds {
    let [width, depth] = lot;
    let mut least = [-width / 2.0, 0.0, -depth / 2.0];
    let mut most = [width / 2.0, 0.0, depth / 2.0];
    for terminal in &model.terminals {
        let scope = &terminal.scope;
        for corner in 0..8 {
            let along = DVec3::new(
                if corner & 1 == 0 { 0.0 } else { scope.size.x },
                if corner & 2 == 0 { 0.0 } else { scope.size.y },
                if corner & 4 == 0 { 0.0 } else { scope.size.z },
            );
            let point = scope.position + scope.rotation * along;
            for (axis, value) in [point.x, point.y, point.z].into_iter().enumerate() {
                if value.is_finite() {
                    least[axis] = least[axis].min(value);
                    most[axis] = most[axis].max(value);
                }
            }
        }
    }
    [least, most]
}

/// Grows the building `given`, as `at` reads its numbers: a part for each colour of its terminals, in the order the
/// colours first come, each its terminals' meshes placed and made one.
pub fn grow(given: &BuildingGiven, at: &BuildingAt) -> Result<Vec<Part>, String> {
    let model = model_of(given, at)?;
    let mut parts: Vec<(String, Mesh)> = Vec::new();
    for terminal in &model.terminals {
        let scope = &terminal.scope;
        let size = Vec3::new(
            scope.size.x as f32,
            scope.size.y as f32,
            scope.size.z as f32,
        );
        let mut mesh = build_profiled_mesh_with(&terminal.face_profile, size, false, 0);
        let transform = scope_to_transform(scope);
        let mirrored = transform.scale.x * transform.scale.y * transform.scale.z < 0.0;
        mesh.transform_by(transform);
        if mirrored {
            flip_winding(&mut mesh);
        }
        let named = terminal
            .material
            .as_ref()
            .map_or(terminal.mesh_id.as_str(), |material| material.id.as_str());
        match parts.iter_mut().find(|(name, _)| name.as_str() == named) {
            Some((_, merged)) => merged
                .merge(&mesh)
                .map_err(|error| format!("its terminals' meshes do not join: {error}"))?,
            None => parts.push((named.to_owned(), mesh)),
        }
    }
    Ok(parts
        .into_iter()
        .map(|(named, mesh)| Part {
            mesh,
            color: color_of(&named),
            two_sided: false,
        })
        .collect())
}

/// Turns each triangle of `mesh` the other way round: a terminal mirrored by its scope faces in, its sides' order
/// reversed.
fn flip_winding(mesh: &mut Mesh) {
    match mesh.indices_mut() {
        Some(Indices::U16(indices)) => indices
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .for_each(|triangle| triangle.swap(1, 2)),
        Some(Indices::U32(indices)) => indices
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .for_each(|triangle| triangle.swap(1, 2)),
        None => {}
    }
}

/// The colour bevy_symbios_shape gives a terminal named `named` that it has no material for, in sRGB: a hue from the
/// name's hash, at a saturation of 0.4 and a lightness of 0.6. The hash is the spawner's own `string_to_hue`, which the
/// crate keeps to itself.
fn color_of(named: &str) -> [u8; 3] {
    let hash = named.bytes().fold(5381_u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    let hue = (hash % 360) as f32;
    let [red, green, blue, _] = Color::hsl(hue, 0.4, 0.6).to_srgba().to_u8_array();
    [red, green, blue]
}
