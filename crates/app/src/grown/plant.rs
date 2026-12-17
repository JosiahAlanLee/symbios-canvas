//! Plants (canvas #28): an L-system's source, read a line at a time as Overlands reads one ([`read_lines`]), grown its
//! steps from its seed, its modules held to [`MAX_PLANT_MODULES`], interpreted by symbios-turtle-3d's turtle with the
//! standard symbols (`F` draws a step, `+` and `-` turn, `[` and `]` branch, `!` sets the width, `'` the colour and `,`
//! the material), and meshed by bevy_symbios as tubes, one mesh for each material its modules name, in the order of
//! their numbers.
//!
//! - It grows as Overlands grows an L-system (canvas #69, symbios-overlands `src/world_builder/lsystem.rs`,
//!   `expand_lsystem_skeleton`): a step at a time, the state's clock a step on after each, so that a rule's `age`
//!   counts the steps since its module was last rewritten; then its finalization, where it gives one, once
//!   ([`finalize`]); and the turtle bends each step toward its tropism by its elasticity.
//! - A `define` the node gives takes the place of the source's own `#define` line of that name, or is added before the
//!   source where it has none, and takes the place of the finalization's own too: symbios compiles its defines into
//!   its rules as it reads them.
//! - The turtle's angle, step and first width are the node's where it gives them, the step and the width at least
//!   [`LEAST_TURTLE`], as in Overlands; the turtle's defaults otherwise.
//! - Each material's colour is the node's `colors` entry of its number, a name shaded for the theme as a solid's
//!   colour is, or the plant palette's: bark, leaf, blossom and fruit, then grey. A colour a module sets with `'`
//!   tints it.
//! - A prop (`~`) draws a shape where the turtle stands, turned as it is turned (canvas #67): the node's `props` entry
//!   of its number, or a leaf, of Overlands' sizes ([`Shape::of`]), scaled as the `~` and the node's `prop_scale` say,
//!   of the material in force there and tinted as a strand is. The props of each material are a part of their own,
//!   after the strands' parts: bevy_symbios meshes the strands alone, with tangents, which a prop part takes too. A
//!   prop scaled to nothing along two axes, or a corner of which would not be a finite place, is not drawn
//!   ([`drawn_props`]); and one its scale mirrors is wound the other way, so that its faces still face out.
//! - A plant's triangles, its tubes' ([`strand_triangles`]) and its props', are counted before either are made, so
//!   that one of as many as [`MAX_PLANT_MODULES`] modules that draws past [`MAX_GROWN_TRIANGLES`] fails without
//!   making them.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use bevy::asset::RenderAssetUsages;
use bevy::math::{DAffine3, DVec3};
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy_symbios::LSystemMeshBuilder;
use bevy_symbios::symbios_turtle_3d::{Skeleton, SkeletonProp, TurtleConfig, TurtleInterpreter};
use symbios::System;
use symbios_canvas_protocol::grown::{
    GrownAt, MAX_GROWN_TRIANGLES, MAX_PLANT_MODULES, PlantAt, PlantGiven, PropShape,
};
use symbios_canvas_protocol::scene::Bounds;
use symbios_canvas_protocol::{Code, Failure, SceneNode};

use super::Part;

/// The sides of a plant's tubes round their axis.
const TUBE_SIDES: u32 = 8;

/// The sides round the axis of a prop's cone and cylinder, as Overlands draws them.
const PROP_SIDES: u32 = 8;

/// A plant's palette, by its materials' numbers, where its node gives no colour of that number: bark, leaf, blossom
/// and fruit, in sRGB.
const PALETTE: [[u8; 3]; 4] = [[110, 80, 50], [70, 140, 60], [225, 190, 80], [180, 60, 60]];

/// The colour of a material past the palette, in sRGB.
const PAST_PALETTE: [u8; 3] = [200, 200, 200];

/// The least step and first width the turtle draws with, in metres, as Overlands' turtle does.
const LEAST_TURTLE: f32 = 0.001;

/// The `#define` line of `name` at `value`, written in brackets, so that a negative number reads as one.
fn define_line(name: &str, value: f64) -> String {
    format!("#define {name} ({value})")
}

/// The text `text` with the numbers of `define` in place of its own `#define`s of their names, a line for a line, and
/// the defines it has no line of.
fn with_defines<'a>(text: &str, define: &'a [(String, f64)]) -> (String, Vec<&'a (String, f64)>) {
    let mut written: Vec<&str> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let given = line
            .trim_start()
            .strip_prefix("#define")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|name| define.iter().find(|(given, _)| given == name));
        match given {
            Some((name, value)) => {
                lines.push(define_line(name, *value));
                written.push(name);
            }
            None => lines.push(line.to_owned()),
        }
    }
    let lacked = define
        .iter()
        .filter(|(name, _)| !written.contains(&name.as_str()))
        .collect();
    (lines.join("\n"), lacked)
}

/// Reads `text` into `system` a line at a time, as Overlands reads an L-system's source and its finalization: blank
/// lines and `//` comments skipped, a line that starts with `#` a directive, one that starts with `omega:` the axiom
/// where `axiom` and skipped where not, and every other line a rule, so that a line that is no rule is refused. Its
/// words, naming the line, where one does not read.
fn read_lines(system: &mut System, text: &str, axiom: bool) -> Result<(), String> {
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let read = if line.starts_with('#') {
            system.add_directive(line)
        } else if let Some(given) = line.strip_prefix("omega:") {
            if !axiom {
                continue;
            }
            system.set_axiom(given.trim())
        } else {
            system.add_rule(line)
        };
        read.map_err(|error| format!("line {}: {error}", index + 1))?;
    }
    Ok(())
}

/// The system the plant's source `source` reads into, seeded with `seed`: the numbers of `define` in place of its own
/// `#define`s of their names, and set before its first line where it has none, so that its lines keep their numbers.
fn read_source(source: &str, define: &[(String, f64)], seed: u64) -> Result<System, Unread> {
    let mut system = System::new();
    system.set_seed(seed);
    let (source, lacked) = with_defines(source, define);
    for (name, value) in lacked {
        system
            .add_directive(&define_line(name, *value))
            .map_err(|error| {
                Unread::source(format!("its define `{name}` does not read: {error}"))
            })?;
    }
    read_lines(&mut system, &source, true)
        .map_err(|why| Unread::source(format!("its source does not read: {why}")))?;
    Ok(system)
}

/// Why a plant does not grow: the field of its node the fault is in, `source` or `finalization`, and the words.
#[derive(Debug)]
struct Unread {
    field: &'static str,
    why: String,
}

impl Unread {
    /// A fault in the source, or in growing it, in the words `why`.
    fn source(why: String) -> Self {
        Self {
            field: "source",
            why,
        }
    }

    /// A fault in the finalization, or in applying it, in the words `why`.
    fn finalization(why: String) -> Self {
        Self {
            field: "finalization",
            why,
        }
    }
}

/// The skeleton the plant `given` grows, as `at` reads its numbers, as Overlands grows an L-system (canvas #69): its
/// source read with its defines, grown its steps from its seed one at a time, the state's clock a step on after each,
/// its modules held to [`MAX_PLANT_MODULES`]; its finalization applied, where it gives one ([`finalize`]); and walked
/// by the turtle, which bends each step toward its tropism by its elasticity. Why it does not, for a source or a
/// finalization that does not read, or a growth past the modules' cap.
fn skeleton_of(given: &PlantGiven, at: &PlantAt) -> Result<Skeleton, Unread> {
    let mut system = read_source(&given.source, &at.define, at.seed)?;
    system.max_capacity = MAX_PLANT_MODULES;
    for _ in 0..at.steps {
        system.derive(1).map_err(|error| {
            Unread::source(format!(
                "it does not grow {} steps, within {MAX_PLANT_MODULES} modules: {error}",
                at.steps
            ))
        })?;
        // As Overlands' clock does: a module no rule rewrites keeps its age, and a rewritten one starts at 0.
        system
            .state
            .advance_time(1.0)
            .map_err(|error| Unread::source(format!("its clock does not move on: {error}")))?;
    }
    if let Some(finalization) = given
        .finalization
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        // Its lacked defines are none of its business: the source's pass set them, and the constants stay.
        let (finalization, _) = with_defines(finalization, &at.define);
        finalize(&mut system, &finalization).map_err(Unread::finalization)?;
    }
    let defaults = TurtleConfig::default();
    let config = TurtleConfig {
        default_angle: at
            .angle
            .map_or(defaults.default_angle, |angle| (angle as f32).to_radians()),
        default_step: at.step.map_or(defaults.default_step, |step| {
            (step as f32).max(LEAST_TURTLE)
        }),
        initial_width: at.width.map_or(defaults.initial_width, |width| {
            (width as f32).max(LEAST_TURTLE)
        }),
        tropism: at
            .tropism
            .map(|[x, y, z]| Vec3::new(x as f32, y as f32, z as f32)),
        elasticity: at.elasticity as f32,
        ..defaults
    };
    Ok(TurtleInterpreter::new(config)
        .with_standard_symbols(&mut system.interner)
        .build_skeleton(&system.state))
}

/// Applies the finalization `text` to `system`, grown its steps, as Overlands applies an L-system's
/// `finalization_code`: the rules, and the symbols they ignore, cleared; the finalization read ([`read_lines`]), its
/// `omega:` lines skipped; and one more derivation. Its words, where a line does not read or the derivation passes the
/// modules' cap.
fn finalize(system: &mut System, text: &str) -> Result<(), String> {
    system.rules.clear();
    system.ignored_symbols.clear();
    read_lines(system, text, false)
        .map_err(|why| format!("its finalization does not read: {why}"))?;
    system.derive(1).map_err(|error| {
        format!("its finalization does not grow within {MAX_PLANT_MODULES} modules: {error}")
    })
}

/// Checks the plant `node` gives, `given`, at `at`, as it is put: its source reads and grows, and its finalization
/// reads and applies, as it stands at rest; and gives its bounds at rest, round its origin, from where its turtle went
/// and the props it draws.
pub fn check(given: &PlantGiven, node: &SceneNode, at: &str) -> Result<Bounds, Failure> {
    let Some(GrownAt::Plant(rest)) = node.grown_at(&|_| None) else {
        return Err(Failure::new(
            Code::Internal,
            format!("`{at}` reads as no plant"),
            "this is a bug in the canvas: report it with the command",
        ));
    };
    let skeleton = skeleton_of(given, &rest).map_err(|Unread { field, why }| {
        let hint = if field == "finalization" {
            "give the rules it applies after its steps as Overlands reads a finalization: `#define`s and rules of \
             the form `A -> B`, one a line"
        } else {
            "give the L-system as Overlands reads it: `#define`s, `omega:` and rules of the form `A -> B`, one a line"
        };
        Failure::new(
            Code::BadContent,
            format!("`{at}.{field}` does not grow a plant: {why}"),
            hint,
        )
    })?;
    Ok(bounds_of(&skeleton, given, rest.prop_scale))
}

/// Where the turtle of `skeleton` went, each point widened by its radius, and the box round each prop `given` draws at
/// `prop_scale`, as it is drawn ([`drawn_props`]); a hand's breadth round the origin for a plant that draws nothing.
fn bounds_of(skeleton: &Skeleton, given: &PlantGiven, prop_scale: f64) -> Bounds {
    let mut least = Vec3::splat(f32::INFINITY);
    let mut most = Vec3::splat(f32::NEG_INFINITY);
    for point in skeleton.strands.iter().flatten() {
        least = least.min(point.position - Vec3::splat(point.radius));
        most = most.max(point.position + Vec3::splat(point.radius));
    }
    for drawn in drawn_props(skeleton, given, prop_scale) {
        least = least.min(drawn.reach.0);
        most = most.max(drawn.reach.1);
    }
    if !(least.is_finite() && most.is_finite()) {
        return [[-0.1, 0.0, -0.1], [0.1, 0.1, 0.1]];
    }
    let corner = |point: Vec3| [point.x, point.y, point.z].map(f64::from);
    [corner(least), corner(most)]
}

/// The triangles of the tubes bevy_symbios draws for the strands of `skeleton`, of [`TUBE_SIDES`] sides, counted
/// without making them, as its `LSystemMeshBuilder` makes them: two for each side of each segment between the points of
/// a strand it keeps, each further than a millimetre from the last one kept, so none for a strand of fewer than two.
fn strand_triangles(skeleton: &Skeleton) -> u64 {
    let segments: u64 = skeleton
        .strands
        .iter()
        .filter_map(|strand| strand.split_first())
        .map(|(first, rest)| {
            let mut kept = first.position;
            let mut segments = 0;
            for point in rest {
                if kept.distance_squared(point.position) > 0.000001 {
                    kept = point.position;
                    segments += 1;
                }
            }
            segments
        })
        .sum();
    segments * 2 * u64::from(TUBE_SIDES)
}

/// Grows the plant `given`, as `at` reads its numbers, drawn in the dark theme when `dark`: a part for each material
/// its strands name, in the order of their numbers, then one for each material its props name, each of its colour.
/// An error where it would draw more than [`MAX_GROWN_TRIANGLES`], its strands' triangles ([`strand_triangles`]) and
/// its props' counted before either are made.
pub fn grow(given: &PlantGiven, at: &PlantAt, dark: bool) -> Result<Vec<Part>, String> {
    let skeleton = skeleton_of(given, at).map_err(|unread| unread.why)?;
    let strands = strand_triangles(&skeleton);
    let props: u64 = drawn_props(&skeleton, given, at.prop_scale)
        .map(|drawn| drawn.shape.triangles())
        .sum();
    if strands + props > MAX_GROWN_TRIANGLES {
        return Err(if props > 0 {
            format!(
                "it grows {} triangles, {props} of them its props', and a grown node draws at most \
                 {MAX_GROWN_TRIANGLES}: give it fewer steps or fewer props, or props of fewer triangles, such as \
                 leaves",
                strands + props
            )
        } else {
            format!(
                "it grows {strands} triangles, and a grown node draws at most {MAX_GROWN_TRIANGLES}: give it \
                 fewer steps or a coarser grammar"
            )
        });
    }
    let mut meshes: Vec<(u16, Mesh)> = LSystemMeshBuilder::new()
        .with_resolution(TUBE_SIDES)
        .build(&skeleton)
        .into_iter()
        .collect();
    meshes.sort_by_key(|(material, _)| *material);
    let mut by_material: BTreeMap<u16, PropMesh> = BTreeMap::new();
    for drawn in drawn_props(&skeleton, given, at.prop_scale) {
        by_material
            .entry(u16::from(drawn.prop.material_id))
            .or_default()
            .add(&drawn);
    }
    let strand_parts = meshes.into_iter().map(|(material, mesh)| Part {
        mesh,
        color: color_of(given, material, dark),
        two_sided: true,
    });
    let prop_parts = by_material.into_iter().map(|(material, props)| Part {
        mesh: props.into_mesh(),
        color: color_of(given, material, dark),
        two_sided: true,
    });
    Ok(strand_parts.chain(prop_parts).collect())
}

/// A prop as it is drawn ([`drawn_props`]).
struct Drawn<'a> {
    /// The turtle's prop, of its colour and material.
    prop: &'a SkeletonProp,
    /// Its shape.
    shape: &'static Shape,
    /// Where its shape is drawn: scaled as its `~` and the node's `prop_scale` say, turned as the turtle was turned,
    /// and moved to where it stood.
    placed: Transform,
    /// The least and the most corner of the box round it as drawn ([`Shape::reach`]), each number of them finite.
    reach: (Vec3, Vec3),
}

/// The props of `skeleton` that `given` draws at `prop_scale`, each as it is drawn, its shape the node's `props` entry
/// of its number or a leaf, as in Overlands: none at a `prop_scale` of 0, as in Overlands; none whose numbers are not
/// all finite, or that is scaled to nothing along two axes, which draws nothing; and none the box round which, as
/// drawn, is not finite, so that each corner a prop draws is a finite place.
fn drawn_props<'a>(
    skeleton: &'a Skeleton,
    given: &'a PlantGiven,
    prop_scale: f64,
) -> impl Iterator<Item = Drawn<'a>> + 'a {
    // INTENTIONAL: the protocol holds a prop scale to 0 to 1,000, which an f32 holds.
    let factor = prop_scale as f32;
    skeleton
        .props
        .iter()
        .filter(move |_| factor > 0.0)
        .filter_map(move |prop| {
            let placed = Transform {
                translation: prop.position,
                rotation: prop.rotation,
                scale: prop.scale * factor,
            };
            let finite = placed.translation.is_finite()
                && placed.rotation.is_finite()
                && placed.scale.is_finite();
            if !finite || cofactors_of(placed.scale).0 == Vec3::ZERO {
                return None;
            }
            let shape = shapes().of(given
                .props
                .get(&prop.prop_id)
                .copied()
                .unwrap_or(PropShape::Leaf));
            let reach = shape.reach(&placed);
            (reach.0.is_finite() && reach.1.is_finite()).then_some(Drawn {
                prop,
                shape,
                placed,
                reach,
            })
        })
}

/// The map that places the corners of a prop's shape where `placed` says: scaled, turned and moved, in f64, in which
/// no step of placing a corner overflows where the place it ends at is within an f32's range.
fn placing(placed: &Transform) -> DAffine3 {
    DAffine3::from_scale_rotation_translation(
        placed.scale.as_dvec3(),
        placed.rotation.as_dquat(),
        placed.translation.as_dvec3(),
    )
}

/// The factors by which a normal of a shape scaled by `scale` is scaled, along each axis, before it is turned and made
/// of unit length, and whether `scale` mirrors the shape: the cofactors of the scale, which, unlike its inverse, hold
/// where an axis is scaled to nothing; of the scale divided by its largest part, so that a finite scale of any size
/// gives them without overflow; and turned round where the scale mirrors, so that a normal still faces out. All three
/// are 0 for a scale that is nothing along two axes or more.
fn cofactors_of(scale: Vec3) -> (Vec3, bool) {
    let largest = scale.abs().max_element();
    if largest == 0.0 {
        return (Vec3::ZERO, false);
    }
    let unit = scale / largest;
    let cofactors = Vec3::new(unit.y * unit.z, unit.z * unit.x, unit.x * unit.y);
    // The sign of the determinant is its factors' signs, where it underflows to 0 too, and where a factor is 0, as a
    // scale of -0 along an axis mirrors the shape flattened onto the other two: a normal and a winding turned round
    // together face the same way whichever it is.
    let mirrors = (unit.x * unit.y * unit.z).is_sign_negative();
    (if mirrors { -cofactors } else { cofactors }, mirrors)
}

/// A prop's shape round its origin, before its prop turns, scales and moves it: its corners' places, normals and
/// texture coordinates, its triangles, three corners each, and what the box round it is reckoned from.
struct Shape {
    /// Each corner's place.
    positions: Vec<Vec3>,
    /// Each corner's normal.
    normals: Vec<Vec3>,
    /// Each corner's texture coordinates.
    uvs: Vec<[f32; 2]>,
    /// The corners of its triangles, by their places in the lists above.
    indices: Vec<u32>,
    /// What the box round it, as drawn, is reckoned from.
    reach: Reach,
}

/// What the box round a prop's shape, as drawn, is reckoned from ([`Shape::reach`]).
enum Reach {
    /// The places of its corners, each place once.
    Corners(Vec<Vec3>),
    /// The radius of the sphere round its origin that its corners lie on: a sphere's, whose many corners need no
    /// reckoning, as the box round the ellipsoid that its prop makes of that sphere holds them, a little wider.
    Round(f64),
}

impl Shape {
    /// The shape `shape` draws, as Overlands draws it (its `prop_mesh_geometry`): a leaf a card 0.5 m wide and 0.8 m
    /// long, a twig one 0.7 by 1, a sphere of 0.2 m radius, a cone of 0.15 m radius and 0.4 m height, a cylinder of
    /// 0.1 m radius and 0.5 m height, and a cube of 0.3 m sides.
    fn of(shape: PropShape) -> Self {
        let mesh = match shape {
            PropShape::Leaf => return Self::card(0.5, 0.8),
            PropShape::Twig => return Self::card(0.7, 1.0),
            PropShape::Sphere => {
                // INTENTIONAL: an icosphere fails only from 80 subdivisions up, so its stand-in is never made.
                let sphere = Sphere::new(0.2)
                    .mesh()
                    .ico(2)
                    .unwrap_or_else(|_| Sphere::new(0.2).mesh().uv(16, 8));
                return Self::from_mesh(&sphere, true);
            }
            PropShape::Cone => Cone::new(0.15, 0.4).mesh().resolution(PROP_SIDES).build(),
            PropShape::Cylinder => Cylinder::new(0.1, 0.5)
                .mesh()
                .resolution(PROP_SIDES)
                .build(),
            PropShape::Cube => Cuboid::new(0.3, 0.3, 0.3).mesh().build(),
        };
        Self::from_mesh(&mesh, false)
    }

    /// The shape of these corners and triangles, the box round it reckoned from the places of its corners, each once,
    /// or, where it is `round`, from the radius of the sphere round its origin that they lie on.
    fn new(
        positions: Vec<Vec3>,
        normals: Vec<Vec3>,
        uvs: Vec<[f32; 2]>,
        indices: Vec<u32>,
        round: bool,
    ) -> Self {
        let reach = if round {
            Reach::Round(
                positions
                    .iter()
                    .map(|place| place.as_dvec3().length())
                    .fold(0.0, f64::max),
            )
        } else {
            let mut places: Vec<Vec3> = Vec::new();
            for place in &positions {
                if !places.contains(place) {
                    places.push(*place);
                }
            }
            Reach::Corners(places)
        };
        Self {
            positions,
            normals,
            uvs,
            indices,
            reach,
        }
    }

    /// A flat card `width` wide, standing `height` up its y axis from its origin and facing +z, with the texture
    /// coordinates of Overlands' foliage card, v 1 at its foot.
    fn card(width: f32, height: f32) -> Self {
        let half = width / 2.0;
        Self::new(
            vec![
                Vec3::new(-half, 0.0, 0.0),
                Vec3::new(half, 0.0, 0.0),
                Vec3::new(half, height, 0.0),
                Vec3::new(-half, height, 0.0),
            ],
            vec![Vec3::Z; 4],
            vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            vec![0, 1, 2, 0, 2, 3],
            false,
        )
    }

    /// The shape of `mesh`, a list of triangles: its places, its normals, up where it has none, and its texture
    /// coordinates, 0 where it has none; the box round it reckoned as [`Shape::new`] says, `round` or not.
    fn from_mesh(mesh: &Mesh, round: bool) -> Self {
        let positions: Vec<Vec3> = match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(VertexAttributeValues::Float32x3(values)) => {
                values.iter().copied().map(Vec3::from_array).collect()
            }
            _ => Vec::new(),
        };
        let normals = match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
            Some(VertexAttributeValues::Float32x3(values)) if values.len() == positions.len() => {
                values.iter().copied().map(Vec3::from_array).collect()
            }
            _ => vec![Vec3::Y; positions.len()],
        };
        let uvs = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
            Some(VertexAttributeValues::Float32x2(values)) if values.len() == positions.len() => {
                values.clone()
            }
            _ => vec![[0.0; 2]; positions.len()],
        };
        // INTENTIONAL: a prop's mesh has a few hundred corners, which a u32 numbers.
        let indices = match mesh.indices() {
            Some(indices) => indices.iter().map(|index| index as u32).collect(),
            None => (0..positions.len() as u32).collect(),
        };
        Self::new(positions, normals, uvs, indices, round)
    }

    /// The triangles it draws.
    fn triangles(&self) -> u64 {
        self.indices.len() as u64 / 3
    }

    /// The least and the most corner of the box round it as drawn where `placed` says, each corner placed as
    /// [`placing`] places it: round the places of its corners, or round the ellipsoid that `placed` makes of the
    /// sphere they lie on, which reaches along each axis its radius times the length of that axis's row of the map.
    fn reach(&self, placed: &Transform) -> (Vec3, Vec3) {
        let placing = placing(placed);
        let (least, most) = match &self.reach {
            Reach::Corners(places) => places
                .iter()
                .map(|place| placing.transform_point3(place.as_dvec3()))
                .fold(
                    (DVec3::INFINITY, DVec3::NEG_INFINITY),
                    |(least, most), point| (least.min(point), most.max(point)),
                ),
            Reach::Round(radius) => {
                let rows = &placing.matrix3;
                let half = DVec3::new(
                    rows.row(0).length(),
                    rows.row(1).length(),
                    rows.row(2).length(),
                ) * *radius;
                (placing.translation - half, placing.translation + half)
            }
        };
        (least.as_vec3(), most.as_vec3())
    }
}

/// Each shape a prop draws, made once ([`Shape::of`]).
struct Shapes {
    /// A leaf's card.
    leaf: Shape,
    /// A twig's card.
    twig: Shape,
    /// A sphere.
    sphere: Shape,
    /// A cone.
    cone: Shape,
    /// A cylinder.
    cylinder: Shape,
    /// A cube.
    cube: Shape,
}

impl Shapes {
    /// The shape `shape` draws.
    fn of(&self, shape: PropShape) -> &Shape {
        match shape {
            PropShape::Leaf => &self.leaf,
            PropShape::Twig => &self.twig,
            PropShape::Sphere => &self.sphere,
            PropShape::Cone => &self.cone,
            PropShape::Cylinder => &self.cylinder,
            PropShape::Cube => &self.cube,
        }
    }
}

/// Each shape a prop draws, made the first time a plant asks.
fn shapes() -> &'static Shapes {
    static SHAPES: OnceLock<Shapes> = OnceLock::new();
    SHAPES.get_or_init(|| Shapes {
        leaf: Shape::of(PropShape::Leaf),
        twig: Shape::of(PropShape::Twig),
        sphere: Shape::of(PropShape::Sphere),
        cone: Shape::of(PropShape::Cone),
        cylinder: Shape::of(PropShape::Cylinder),
        cube: Shape::of(PropShape::Cube),
    })
}

/// The props of one material, as drawn: their corners' places, normals, colours and texture coordinates, and their
/// triangles, the attributes bevy_symbios gives a strand's mesh.
#[derive(Default)]
struct PropMesh {
    /// Each corner's place.
    positions: Vec<[f32; 3]>,
    /// Each corner's normal.
    normals: Vec<[f32; 3]>,
    /// Each corner's colour, its prop's.
    colors: Vec<[f32; 4]>,
    /// Each corner's texture coordinates.
    uvs: Vec<[f32; 2]>,
    /// The corners of the triangles.
    indices: Vec<u32>,
}

impl PropMesh {
    /// Adds the prop `drawn`, tinted by its colour, as a strand's corners are tinted by the turtle's: its corners
    /// placed as [`placing`] places them, as its box was reckoned; its normals turned as its surface is, which a scale
    /// along one axis bends, by the cofactors of its scale ([`cofactors_of`]); and its triangles wound the other way
    /// where its scale mirrors it, so that each still turns its front to where its normals face.
    fn add(&mut self, drawn: &Drawn) {
        // INTENTIONAL: a plant's props are held within MAX_GROWN_TRIANGLES before they are made, far within a u32.
        let first = self.positions.len() as u32;
        let shape = drawn.shape;
        let placing = placing(&drawn.placed);
        let (cofactors, mirrors) = cofactors_of(drawn.placed.scale);
        self.positions
            .extend(shape.positions.iter().map(|position| {
                placing
                    .transform_point3(position.as_dvec3())
                    .as_vec3()
                    .to_array()
            }));
        self.normals.extend(shape.normals.iter().map(|normal| {
            (drawn.placed.rotation * (*normal * cofactors))
                .normalize_or_zero()
                .to_array()
        }));
        self.colors.extend(std::iter::repeat_n(
            drawn.prop.color.to_array(),
            shape.positions.len(),
        ));
        self.uvs.extend_from_slice(&shape.uvs);
        for corners in shape.indices.as_chunks::<3>().0 {
            let [a, b, c] = corners.map(|index| first + index);
            self.indices
                .extend(if mirrors { [a, c, b] } else { [a, b, c] });
        }
    }

    /// The mesh of them, with tangents where they can be made, as bevy_symbios gives a strand's mesh, which a
    /// texture's normal map needs.
    fn into_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_indices(Indices::U32(self.indices));
        // INTENTIONAL: props without tangents still draw, a texture's relief missing on them, as bevy_symbios lets
        // its strands draw; bevy_symbios turns on Bevy's `bevy_mikktspace`, which makes them.
        let _ = mesh.generate_tangents();
        mesh
    }
}

/// The colour of the material `material` of the plant `given`, drawn in the dark theme when `dark`: its `colors` entry,
/// shaded for the theme, or the palette's.
fn color_of(given: &PlantGiven, material: u16, dark: bool) -> [u8; 3] {
    given
        .colors
        .get(usize::from(material))
        .and_then(|color| symbios_canvas_protocol::Color::parse(color))
        .map(|color| crate::views::shaded(color, dark))
        .unwrap_or_else(|| {
            PALETTE
                .get(usize::from(material))
                .copied()
                .unwrap_or(PAST_PALETTE)
        })
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::NodeGeometry;

    use super::*;

    #[test]
    fn a_define_takes_the_place_of_the_sources_own_and_one_it_lacks_is_set_before_its_first_line() {
        let source = "#define a 25\n#define b 2\nomega: X\nX -> F";
        let define = [("a".to_owned(), -40.5), ("c".to_owned(), 3.0)];
        let (written, lacked) = with_defines(source, &define);
        assert_eq!(written, "#define a (-40.5)\n#define b 2\nomega: X\nX -> F");
        assert_eq!(lacked, [&define[1]]);
        let system = read_source(source, &define, 0).expect("the source reads");
        assert_eq!(system.constants["a"], -40.5);
        assert_eq!(system.constants["b"], 2.0);
        assert_eq!(system.constants["c"], 3.0);
        // A finalization's own are replaced in place too.
        assert_eq!(
            with_defines("B -> F(c)\n#define a 7\nX -> F(a)", &define).0,
            "B -> F(c)\n#define a (-40.5)\nX -> F(a)"
        );
    }

    #[test]
    fn a_source_line_that_is_no_rule_is_refused_as_overlands_refuses_it_on_its_own_line() {
        // Before canvas #69 symbios read it as words before the rules, and the plant grew without it.
        let given =
            plant(serde_json::json!({"source": "omega: X\n\n// two branches\nX F\nX -> F"}));
        let defined = PlantAt {
            define: vec![("n".to_owned(), 2.0)],
            ..at(1, 1.0)
        };
        let Err(Unread { field, why }) = skeleton_of(&given, &defined) else {
            panic!("a source with a line that is no rule grows");
        };
        assert_eq!(field, "source");
        assert!(
            why.starts_with("its source does not read: line 4: "),
            "{why}"
        );
    }

    /// The plant `given` gives, as an agent puts it.
    fn plant(given: serde_json::Value) -> PlantGiven {
        serde_json::from_value(given).expect("the plant reads")
    }

    /// A plant read at rest, its source grown `steps` times, its props drawn at `prop_scale`.
    fn at(steps: u32, prop_scale: f64) -> PlantAt {
        PlantAt {
            steps,
            seed: 0,
            define: Vec::new(),
            angle: None,
            step: None,
            width: None,
            elasticity: 0.0,
            tropism: None,
            prop_scale,
        }
    }

    /// The places of the corners of `mesh`.
    fn places(mesh: &Mesh) -> Vec<Vec3> {
        match mesh.attribute(Mesh::ATTRIBUTE_POSITION) {
            Some(VertexAttributeValues::Float32x3(values)) => {
                values.iter().copied().map(Vec3::from_array).collect()
            }
            _ => panic!("a part without places"),
        }
    }

    /// The least and the most corner of the box round `points`.
    fn reach(points: &[Vec3]) -> (Vec3, Vec3) {
        let least = points
            .iter()
            .copied()
            .fold(Vec3::splat(f32::INFINITY), Vec3::min);
        let most = points
            .iter()
            .copied()
            .fold(Vec3::splat(f32::NEG_INFINITY), Vec3::max);
        (least, most)
    }

    /// Whether `a` and `b` are the same point, within a hundredth of a millimetre.
    fn near(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-5
    }

    /// The normals of the corners of `mesh`.
    fn normals(mesh: &Mesh) -> Vec<Vec3> {
        match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
            Some(VertexAttributeValues::Float32x3(values)) => {
                values.iter().copied().map(Vec3::from_array).collect()
            }
            _ => panic!("a part without normals"),
        }
    }

    /// Whether each triangle of `mesh` turns its front, the side from which its corners run counter-clockwise, to
    /// where its corners' normals face.
    fn faces_out(mesh: &Mesh) -> bool {
        let places = places(mesh);
        let normals = normals(mesh);
        let Some(Indices::U32(indices)) = mesh.indices() else {
            panic!("a part without its corners numbered");
        };
        indices.as_chunks::<3>().0.iter().all(|corners| {
            let [a, b, c] = corners.map(|index| index as usize);
            let front = (places[b] - places[a]).cross(places[c] - places[a]);
            front.dot(normals[a] + normals[b] + normals[c]) > 0.0
        })
    }

    /// The bounds of the plant `given` at rest, its props drawn at `prop_scale`, as two points.
    fn bounds(given: &PlantGiven, prop_scale: f64) -> (Vec3, Vec3) {
        let skeleton = skeleton_of(given, &at(0, prop_scale)).expect("the plant grows");
        let [low, high] = bounds_of(&skeleton, given, prop_scale);
        (
            DVec3::from_array(low).as_vec3(),
            DVec3::from_array(high).as_vec3(),
        )
    }

    #[test]
    fn a_prop_draws_a_leaf_where_the_turtle_stands_up_its_heading_a_part_of_its_own_after_the_strands()
     {
        let step = TurtleConfig::default().default_step;
        let parts = grow(
            &plant(serde_json::json!({"source": "omega: F ~"})),
            &at(0, 1.0),
            false,
        )
        .expect("the plant grows");
        let [strand, leaf] = parts.as_slice() else {
            panic!(
                "a part for the strand and one for the leaf, {} parts",
                parts.len()
            );
        };
        assert_eq!(strand.color, leaf.color, "both of material 0");
        assert!(
            strand.two_sided && leaf.two_sided,
            "a leaf is seen from both sides"
        );
        assert_eq!(super::super::triangles_of(&leaf.mesh), 2, "a card");
        let (least, most) = reach(&places(&leaf.mesh));
        assert!(
            near(least, Vec3::new(-0.25, step, 0.0))
                && near(most, Vec3::new(0.25, step + 0.8, 0.0)),
            "a card 0.5 m wide standing 0.8 m up from the end of the step: {least} to {most}"
        );
        assert!(
            leaf.mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(),
            "tangents, for a texture's relief"
        );
        let cube = grow(
            &plant(serde_json::json!({"source": "omega: F ~", "props": {"0": "cube"}})),
            &at(0, 1.0),
            false,
        )
        .expect("the plant grows");
        assert_eq!(super::super::triangles_of(&cube[1].mesh), 12, "a cube");
        let (least, most) = reach(&places(&cube[1].mesh));
        assert!(
            near(least, Vec3::new(-0.15, step - 0.15, -0.15))
                && near(most, Vec3::new(0.15, step + 0.15, 0.15)),
            "a cube of 0.3 m sides centred on the end of the step: {least} to {most}"
        );
    }

    #[test]
    fn the_names_overlands_writes_read_too_and_a_number_props_does_not_give_draws_a_leaf() {
        let given = plant(serde_json::json!({
            "source": "omega: ~(1) ~(2)",
            "props": {"1": "Sphere", "3": "twig"}
        }));
        assert_eq!(given.props[&1], PropShape::Sphere);
        assert_eq!(given.props[&3], PropShape::Twig);
        assert_eq!(
            serde_json::to_value(&given).expect("the plant writes")["props"],
            serde_json::json!({"1": "sphere", "3": "twig"}),
            "written as the canvas names them"
        );
        let parts = grow(&given, &at(0, 1.0), false).expect("the plant grows");
        let [props] = parts.as_slice() else {
            panic!("one part, both props of material 0, {} parts", parts.len());
        };
        assert_eq!(
            super::super::triangles_of(&props.mesh),
            shapes().of(PropShape::Sphere).triangles() + 2,
            "a sphere for prop 1 and a leaf for prop 2"
        );
        for refused in [
            serde_json::json!({"source": "", "props": {"1": "star"}}),
            serde_json::json!({"source": "", "props": {"one": "leaf"}}),
            serde_json::json!({"source": "", "props": {"70000": "leaf"}}),
        ] {
            assert!(
                serde_json::from_value::<PlantGiven>(refused.clone()).is_err(),
                "{refused} is refused"
            );
        }
    }

    #[test]
    fn a_props_own_scale_and_the_nodes_prop_scale_size_it_and_its_bounds_hold_it() {
        // A cube of 0.3 m sides: twice its size at half the scale, twice its size at the whole, its own size at half,
        // and scaled along each axis apart, x, y and z in that order.
        for (source, prop_scale, half) in [
            ("omega: ~(0, 2)", 0.5, Vec3::splat(0.15)),
            ("omega: ~(0, 2)", 1.0, Vec3::splat(0.3)),
            ("omega: ~(0)", 0.5, Vec3::splat(0.075)),
            ("omega: ~(0, 1, 2, 3)", 1.0, Vec3::new(0.15, 0.3, 0.45)),
        ] {
            let given = plant(serde_json::json!({"source": source, "props": {"0": "cube"}}));
            let (low, high) = bounds(&given, prop_scale);
            assert!(
                near(low, -half) && near(high, half),
                "{source} at {prop_scale}: {low} to {high}, not ±{half}"
            );
            let parts = grow(&given, &at(0, prop_scale), false).expect("the plant grows");
            assert_eq!(
                reach(&places(&parts[0].mesh)),
                (low, high),
                "{source} at {prop_scale}, drawn as its bounds say"
            );
        }
        let given = plant(serde_json::json!({"source": "omega: ~(0, 2)", "props": {"0": "cube"}}));
        let skeleton = skeleton_of(&given, &at(0, 0.0)).expect("the plant grows");
        assert!(
            grow(&given, &at(0, 0.0), false)
                .expect("the plant grows")
                .is_empty(),
            "at a prop scale of 0 no prop is drawn, as in Overlands"
        );
        assert_eq!(
            bounds_of(&skeleton, &given, 0.0),
            [[-0.1, 0.0, -0.1], [0.1, 0.1, 0.1]],
            "and a plant that draws nothing has a hand's breadth round its origin"
        );
    }

    #[test]
    fn a_prop_whose_numbers_are_not_finite_or_that_is_scaled_to_nothing_along_two_axes_is_not_drawn()
     {
        // A scale past an f32's range, nothing along every axis, nothing along two, and nothing along one: only the
        // last, a flat square, is drawn.
        let given = plant(serde_json::json!({
            "source": "omega: ~(0, 1e39) ~(0, 0) ~(0, 0, 0, 1) ~(0, 1, 1, 0)",
            "props": {"0": "cube"}
        }));
        let parts = grow(&given, &at(0, 1.0), false).expect("the plant grows");
        let [square] = parts.as_slice() else {
            panic!("one part, {} parts", parts.len());
        };
        assert_eq!(super::super::triangles_of(&square.mesh), 12);
        let flattened = normals(&square.mesh);
        assert!(
            flattened.iter().all(|normal| normal.is_finite()),
            "a flat prop's normals are finite"
        );
        assert!(
            flattened
                .iter()
                .any(|normal| normal.abs().abs_diff_eq(Vec3::Z, 1e-6)),
            "its faces flattened onto the square face along z"
        );
        // A twig the tip of which would be past an f32's range is not drawn: the plant draws as it does without it,
        // and its bounds are its strands'.
        let far = plant(serde_json::json!({
            "source": "omega: f(3e38) ~(0, 3e38)",
            "props": {"0": "twig"}
        }));
        let bare = plant(serde_json::json!({"source": "omega: f(3e38)"}));
        let triangles = |given: &PlantGiven| -> Vec<u64> {
            let parts = grow(given, &at(0, 1.0), false).expect("the plant grows");
            parts
                .iter()
                .map(|part| super::super::triangles_of(&part.mesh))
                .collect()
        };
        assert_eq!(triangles(&far), triangles(&bare));
        assert_eq!(bounds(&far, 1.0), bounds(&bare, 1.0));
        // A cube a million trillion trillion times its size is drawn, each normal of unit length, as no step of placing
        // it or of turning its normals overflows.
        let huge =
            plant(serde_json::json!({"source": "omega: ~(0, 1e30)", "props": {"0": "cube"}}));
        let parts = grow(&huge, &at(0, 1.0), false).expect("the plant grows");
        let [cube] = parts.as_slice() else {
            panic!("one part, {} parts", parts.len());
        };
        assert!(
            normals(&cube.mesh)
                .iter()
                .all(|normal| (normal.length() - 1.0).abs() < 1e-5),
            "each normal of unit length"
        );
        let (least, most) = reach(&places(&cube.mesh));
        assert!(
            (least / -1.5e29 - Vec3::ONE).abs().max_element() < 1e-5
                && (most / 1.5e29 - Vec3::ONE).abs().max_element() < 1e-5,
            "{least} to {most}"
        );
        assert_eq!(bounds(&huge, 1.0), (least, most), "drawn as its bounds say");
    }

    #[test]
    fn a_prop_is_turned_as_the_turtle_is_and_its_bounds_are_the_box_round_it_as_drawn() {
        // Pitched down a quarter turn, a leaf lies along z, facing down.
        let parts = grow(
            &plant(serde_json::json!({"source": "omega: &(90) ~"})),
            &at(0, 1.0),
            false,
        )
        .expect("the plant grows");
        let [leaf] = parts.as_slice() else {
            panic!("one part, {} parts", parts.len());
        };
        let (least, most) = reach(&places(&leaf.mesh));
        assert!(
            near(least, Vec3::new(-0.25, 0.0, 0.0)) && near(most, Vec3::new(0.25, 0.0, 0.8)),
            "{least} to {most}"
        );
        assert!(
            normals(&leaf.mesh)
                .iter()
                .all(|normal| near(*normal, Vec3::NEG_Y)),
            "its face turned with it"
        );
        // Turned about each axis and scaled along each apart, a shape is bound by the box round its corners as drawn,
        // and a sphere by the box round its ellipsoid, a little wider than its corners'.
        let source = "omega: +(30) &(40) /(50) ~(0, 1, 2, 3)";
        for shape in ["leaf", "twig", "cone", "cylinder", "cube", "sphere"] {
            let given = plant(serde_json::json!({"source": source, "props": {"0": shape}}));
            let (low, high) = bounds(&given, 1.0);
            let parts = grow(&given, &at(0, 1.0), false).expect("the plant grows");
            let (least, most) = reach(&places(&parts[0].mesh));
            if shape == "sphere" {
                assert!(
                    low.cmple(least).all() && most.cmple(high).all(),
                    "a sphere's corners within its bounds: {least} to {most}, {low} to {high}"
                );
                assert!(
                    ((most - least) / (high - low)).min_element() > 0.95,
                    "and its bounds close round them: {least} to {most}, {low} to {high}"
                );
            } else {
                assert_eq!((low, high), (least, most), "a {shape}");
            }
        }
        // A sphere turned an eighth of a turn is bound as closely as one not turned: by its radius along each axis.
        let turned =
            plant(serde_json::json!({"source": "omega: +(45) ~", "props": {"0": "sphere"}}));
        let (low, high) = bounds(&turned, 1.0);
        assert!(
            near(low, Vec3::splat(-0.2)) && near(high, Vec3::splat(0.2)),
            "{low} to {high}"
        );
    }

    #[test]
    fn a_mirrored_prop_is_wound_the_other_way_so_that_each_face_turns_its_front_out() {
        for shape in ["leaf", "twig", "sphere", "cone", "cylinder", "cube"] {
            for source in [
                "omega: ~(0, 1, 2, 3)",
                "omega: ~(0, -1, 2, 3)",
                "omega: ~(0, -1)",
            ] {
                let given = plant(serde_json::json!({"source": source, "props": {"0": shape}}));
                let parts = grow(&given, &at(0, 1.0), false).expect("the plant grows");
                assert!(faces_out(&parts[0].mesh), "a {shape} of {source}");
            }
        }
        // A sphere scaled along each axis apart and mirrored along z: each normal is its ellipsoid's, out from it.
        let scale = Vec3::new(1.0, 2.0, -0.5);
        let given = plant(serde_json::json!({
            "source": "omega: ~(0, 1, 2, -0.5)",
            "props": {"0": "sphere"}
        }));
        let parts = grow(&given, &at(0, 1.0), false).expect("the plant grows");
        for (place, normal) in places(&parts[0].mesh)
            .into_iter()
            .zip(normals(&parts[0].mesh))
        {
            let out = (place / (scale * scale)).normalize();
            assert!(normal.dot(out) > 0.9999, "at {place}: {normal}, not {out}");
        }
    }

    #[test]
    fn a_props_colour_and_material_are_the_turtles_where_it_stands() {
        let parts = grow(
            &plant(serde_json::json!({"source": "omega: ,(2) '(1, 0, 0) ~"})),
            &at(0, 1.0),
            false,
        )
        .expect("the plant grows");
        let [blossom] = parts.as_slice() else {
            panic!("one part, {} parts", parts.len());
        };
        assert_eq!(blossom.color, PALETTE[2], "material 2's colour");
        let Some(VertexAttributeValues::Float32x4(colors)) =
            blossom.mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("a part without colours");
        };
        assert!(
            colors.iter().all(|color| *color == [1.0, 0.0, 0.0, 1.0]),
            "tinted by the turtle's colour, as a strand is"
        );
    }

    #[test]
    fn props_that_would_take_a_plant_past_the_triangles_cap_fail_before_they_are_made() {
        let sphere = shapes().of(PropShape::Sphere).triangles();
        // `X -> ~ X X` grows 2^n - 1 props in n steps.
        let props: u64 = (1 << 14) - 1;
        assert!(
            props * sphere > MAX_GROWN_TRIANGLES,
            "the case is past the cap"
        );
        let given = plant(serde_json::json!({
            "source": "omega: X\nX -> ~ X X",
            "props": {"0": "sphere"}
        }));
        let Err(why) = grow(&given, &at(14, 1.0), false) else {
            panic!("a plant of {} triangles grows", props * sphere);
        };
        assert!(
            why.contains(&format!(
                "{} triangles, {} of them its props'",
                props * sphere,
                props * sphere
            )),
            "{why}"
        );
        assert!(
            grow(&given, &at(14, 0.0), false).is_ok(),
            "drawn without its props, it grows"
        );
    }

    /// The triangles of the tubes bevy_symbios makes for the strands of `skeleton`.
    fn made_triangles(skeleton: &Skeleton) -> u64 {
        LSystemMeshBuilder::new()
            .with_resolution(TUBE_SIDES)
            .build(skeleton)
            .values()
            .map(super::super::triangles_of)
            .sum()
    }

    #[test]
    fn a_plants_tube_triangles_are_counted_as_bevy_symbios_makes_them_and_too_many_fail_before_they_are_made()
     {
        // By hand, as no turtle draws it: a strand of five points, two within a millimetre of the last one kept,
        // which bevy_symbios leaves out; one of one point; and one of two points at one place.
        let point = |y: f32| bevy_symbios::symbios_turtle_3d::SkeletonPoint {
            position: Vec3::new(0.0, y, 0.0),
            rotation: Quat::IDENTITY,
            radius: 0.05,
            color: Vec4::ONE,
            material_id: 0,
            uv_scale: 1.0,
        };
        let skeleton = Skeleton {
            strands: vec![
                vec![
                    point(0.0),
                    point(0.0005),
                    point(1.0),
                    point(1.0009),
                    point(2.0),
                ],
                vec![point(3.0)],
                vec![point(4.0), point(4.0)],
            ],
            strand_parents: vec![None; 3],
            ..Skeleton::default()
        };
        assert_eq!(
            strand_triangles(&skeleton),
            2 * 2 * u64::from(TUBE_SIDES),
            "two segments"
        );
        assert_eq!(strand_triangles(&skeleton), made_triangles(&skeleton));
        // A plant that branches and bends.
        let branching = PlantAt {
            elasticity: 0.2,
            tropism: Some([0.0, -1.0, 0.0]),
            ..at(4, 1.0)
        };
        let skeleton = skeleton_of(
            &plant(serde_json::json!({"source": "omega: A\nA -> F [+ F A] [- F A] F A"})),
            &branching,
        )
        .expect("the plant grows");
        assert!(
            skeleton.strands.len() > 50,
            "{} strands",
            skeleton.strands.len()
        );
        assert_eq!(strand_triangles(&skeleton), made_triangles(&skeleton));
        // `F -> F F` draws 2^n segments in n steps, 16 triangles each: past the cap at 16 steps, which fails before
        // its tubes are made, in the words of a plant's own.
        let doubling = plant(serde_json::json!({"source": "omega: F\nF -> F F"}));
        let grown = skeleton_of(&doubling, &at(15, 1.0)).expect("the plant grows");
        assert_eq!(strand_triangles(&grown), 524_288);
        let Err(why) = grow(&doubling, &at(16, 1.0), false) else {
            panic!("a plant of 1048576 triangles grows");
        };
        assert!(
            why.starts_with(
                "it grows 1048576 triangles, and a grown node draws at most 1000000: give it fewer steps"
            ),
            "{why}"
        );
    }

    /// The last place the first strand of `skeleton` reaches.
    fn tip(skeleton: &Skeleton) -> Vec3 {
        skeleton.strands[0]
            .last()
            .expect("a strand has points")
            .position
    }

    #[test]
    fn the_clock_moves_a_step_after_each_so_that_age_counts_the_steps_since_a_module_was_rewritten()
    {
        // A bud that opens once it has stood two steps: grown all at once, as before canvas #69, it never did.
        let given = plant(serde_json::json!({"source": "omega: B\nB : age >= 2 -> F"}));
        let grown = |steps| skeleton_of(&given, &at(steps, 1.0)).expect("the plant grows");
        assert!(grown(2).strands.is_empty(), "two steps: still a bud");
        assert_eq!(grown(3).strands.len(), 1, "three steps: a step drawn");
    }

    #[test]
    fn a_finalization_applies_its_own_rules_once_after_the_steps_the_sources_cleared_and_its_constants_kept()
     {
        let given = |finalization: &str| {
            plant(serde_json::json!({
                "source": "#define n 3\nomega: F\nF -> F F",
                "finalization": finalization
            }))
        };
        let top = |finalization: &str, at: &PlantAt| {
            tip(&skeleton_of(&given(finalization), at).expect("the plant grows")).y
        };
        let once = at(1, 1.0);
        assert_eq!(top(" \n", &once), 2.0, "a blank finalization is none");
        assert_eq!(
            top("G -> F", &once),
            2.0,
            "the source's `F -> F F` is not applied again"
        );
        assert_eq!(
            top("// longer steps\nomega: X\nF -> F(n)", &once),
            6.0,
            "applied once, with the source's constant, its comment and its `omega:` skipped"
        );
        let own = "#define n 0.5\nF -> F(n)";
        assert_eq!(top(own, &once), 1.0, "its own define over the source's");
        let defined = PlantAt {
            define: vec![("n".to_owned(), 2.0)],
            ..at(1, 1.0)
        };
        assert_eq!(
            top(own, &defined),
            4.0,
            "the node's define over the finalization's own"
        );
        let Err(Unread { field, why }) = skeleton_of(&given("F -> F(n)\nB"), &defined) else {
            panic!("a finalization with a line that is no rule grows");
        };
        assert_eq!(field, "finalization");
        assert!(why.contains("line 2"), "{why}");
    }

    #[test]
    fn the_turtle_bends_each_step_toward_the_tropism_by_the_elasticity() {
        let given = plant(serde_json::json!({"source": "omega: F F F F"}));
        let tip_of = |elasticity: f64, tropism: Option<[f64; 3]>| {
            let bent = PlantAt {
                elasticity,
                tropism,
                ..at(0, 1.0)
            };
            tip(&skeleton_of(&given, &bent).expect("the plant grows"))
        };
        let straight = Vec3::new(0.0, 4.0, 0.0);
        assert_eq!(tip_of(0.0, None), straight);
        assert_eq!(tip_of(0.3, None), straight, "no tropism, no bend");
        assert_eq!(
            tip_of(0.0, Some([1.0, 0.0, 0.0])),
            straight,
            "no elasticity, no bend"
        );
        let bent = tip_of(0.3, Some([1.0, 0.0, 0.0]));
        assert!(
            bent.x > 1.0 && bent.y > 2.0 && bent.y < 4.0,
            "toward +x: {bent}"
        );
        let other = tip_of(0.3, Some([-1.0, 0.0, 0.0]));
        assert!(
            (other.x + bent.x).abs() < 1e-5 && (other.y - bent.y).abs() < 1e-5,
            "{other} mirrors {bent}"
        );
    }

    #[test]
    fn a_step_and_a_first_width_under_a_millimetre_are_drawn_at_one_as_in_overlands() {
        // The prop stands where the turtle went: the skeleton keeps no point within 3 mm of the one before.
        let given = plant(serde_json::json!({"source": "omega: F ~"}));
        let fine = PlantAt {
            step: Some(0.0001),
            width: Some(0.0),
            ..at(0, 1.0)
        };
        let skeleton = skeleton_of(&given, &fine).expect("the plant grows");
        assert_eq!(
            skeleton.props[0].position,
            Vec3::new(0.0, LEAST_TURTLE, 0.0)
        );
        assert_eq!(skeleton.strands[0][0].radius, LEAST_TURTLE / 2.0);
    }

    /// An L-system as an Overlands generator gives it, its `Fp`s as the numbers they hold.
    #[derive(Clone, Copy)]
    struct Generator {
        source_code: &'static str,
        finalization_code: &'static str,
        iterations: u32,
        seed: u64,
        angle: f32,
        step: f32,
        width: f32,
        elasticity: f32,
        tropism: Option<[f32; 3]>,
    }

    /// Overlands' own growth of an L-system: `expand_lsystem_skeleton` of symbios-overlands
    /// `src/world_builder/lsystem.rs` at b3791d47 (2026-12-10), line for line but for its logging and the words of its
    /// errors. What a plant here is held to (canvas #69).
    fn overlands_skeleton(generator: &Generator) -> Result<Skeleton, String> {
        let Generator {
            source_code,
            finalization_code,
            iterations,
            seed,
            angle,
            step,
            width,
            elasticity,
            tropism,
        } = *generator;
        let mut sys = System::new();
        sys.set_seed(seed);
        for (i, line) in source_code.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("//") {
                continue;
            }
            if trimmed.starts_with('#') {
                sys.add_directive(trimmed)
                    .map_err(|e| format!("line {}: {e}", i + 1))?;
                continue;
            }
            if let Some(axiom) = trimmed.strip_prefix("omega:") {
                sys.set_axiom(axiom.trim())
                    .map_err(|e| format!("axiom error: {e}"))?;
                continue;
            }
            sys.add_rule(trimmed)
                .map_err(|e| format!("rule error: {e}"))?;
        }
        const MAX_LSYSTEM_STATE_LEN: usize = 1 << 20;
        sys.max_capacity = MAX_LSYSTEM_STATE_LEN;
        for _ in 0..iterations {
            sys.derive(1)
                .map_err(|e| format!("derivation error: {e}"))?;
            sys.state
                .advance_time(1.0)
                .map_err(|e| format!("clock error: {e}"))?;
            if sys.state.len() > MAX_LSYSTEM_STATE_LEN {
                return Err("the state exceeded its cap".to_owned());
            }
        }
        if !finalization_code.trim().is_empty() {
            sys.rules.clear();
            sys.ignored_symbols.clear();
            for (i, line) in finalization_code.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("omega:")
                {
                    continue;
                }
                if trimmed.starts_with('#') {
                    sys.add_directive(trimmed)
                        .map_err(|e| format!("finalization line {}: {e}", i + 1))?;
                    continue;
                }
                sys.add_rule(trimmed)
                    .map_err(|e| format!("finalization rule error: {e}"))?;
            }
            sys.derive(1)
                .map_err(|e| format!("finalization derivation error: {e}"))?;
            if sys.state.len() > MAX_LSYSTEM_STATE_LEN {
                return Err("the finalization exceeded the cap".to_owned());
            }
        }
        if sys.state.is_empty() {
            return Err("derivation produced an empty state - nothing to draw".to_owned());
        }
        let turtle_config = TurtleConfig {
            default_step: step.max(0.001),
            default_angle: angle.to_radians(),
            initial_width: width.max(0.001),
            tropism: tropism.map(Vec3::from_array),
            elasticity,
            max_stack_depth: 1024,
        };
        let mut interpreter = TurtleInterpreter::new(turtle_config);
        interpreter.populate_standard_symbols(&sys.interner);
        Ok(interpreter.build_skeleton(&sys.state))
    }

    /// Grows `generator` in Overlands and here, as an agent pastes it in, and holds the two to one skeleton:
    /// Overlands', which it gives.
    fn grows_as_in_overlands(generator: &Generator) -> Skeleton {
        let theirs = overlands_skeleton(generator).expect("it grows in Overlands");
        // Each `Fp` a number of JSON, the exact one, read as a pass reads a node.
        let node: SceneNode = serde_json::from_value(serde_json::json!({"plant": {
            "source": generator.source_code,
            "finalization": generator.finalization_code,
            "steps": generator.iterations,
            "seed": generator.seed,
            "angle": f64::from(generator.angle),
            "step": f64::from(generator.step),
            "width": f64::from(generator.width),
            "elasticity": f64::from(generator.elasticity),
            "tropism": generator.tropism.map(|tropism| tropism.map(f64::from)),
        }}))
        .expect("the node reads");
        let (NodeGeometry::Plant(given), Some(GrownAt::Plant(read))) =
            (&node.geometry, node.grown_at(&|_| None))
        else {
            panic!("a plant reads as one");
        };
        let ours = skeleton_of(given, &read).expect("it grows here");
        let (ours, written) = (
            serde_json::to_value(&ours).expect("a skeleton writes as JSON"),
            serde_json::to_value(&theirs).expect("a skeleton writes as JSON"),
        );
        assert!(
            ours == written,
            "it grows otherwise here: {} strands and {} props, against {} and {} in Overlands",
            ours["strands"].as_array().map_or(0, Vec::len),
            ours["props"].as_array().map_or(0, Vec::len),
            written["strands"].as_array().map_or(0, Vec::len),
            written["props"].as_array().map_or(0, Vec::len),
        );
        theirs
    }

    #[test]
    fn a_finalization_sees_none_of_the_symbols_the_source_ignores_as_in_overlands() {
        // `A < B` matches across the `+` only where the `+` is ignored.
        let context = Generator {
            source_code: "#ignore: +\nomega: X\nX -> F A + B",
            finalization_code: "A < B -> F ~(1)",
            iterations: 1,
            seed: 0,
            angle: 25.0,
            step: 1.0,
            width: 0.1,
            elasticity: 0.0,
            tropism: None,
        };
        assert!(
            grows_as_in_overlands(&context).props.is_empty(),
            "the source's ignored `+` is seen again, so `A < B` does not match"
        );
        let ignored_again = Generator {
            finalization_code: "#ignore: +\nA < B -> F ~(1)",
            ..context
        };
        assert_eq!(
            grows_as_in_overlands(&ignored_again).props.len(),
            1,
            "ignored by the finalization too, it matches"
        );
    }

    #[test]
    fn overlands_broadleaf_and_a_grammar_of_buds_grow_here_as_they_grow_in_overlands() {
        let generators = [
            // Overlands' broadleaf, `lsys_ternary_props` (src/catalogue/items/plants/lsys_ternary_props.rs): its
            // props come from its finalization alone, and its branches droop under its tropism.
            Generator {
                source_code: "#define d1 180\n#define th 0.035\n#define d2 252\n#define a 36\n#define lr 1.12\n\
                    #define vr 1.532\n#define ps 60.0\n#define s 0.5\n#define ir 10.0\n\
                    omega: C(0.0)!(th)F(4*s)/(45)A[B]\n\
                    p0: A : 0.7 -> !(th*vr)F(s)[&(a)F(s)A[B]]/(d1)[&(a)F(s)A[B]]/(d2)[&(a)F(s)A[B]]\n\
                    p1: A : 0.3 -> !(th*vr)F(s)A[B]\n\
                    p2: F(l) : * -> F(l*lr)\n\
                    p3: !(w) : * -> !(w*vr)\n\
                    p4: B : * -> \n\
                    p5: B -> \n\
                    p6: C(x) : 0.7 -> C(x)\n\
                    p7: C(x) : 0.3 -> C(x-ir)",
                finalization_code: "p8: B : * -> ,(1)~(0,ps)\np9: C(x) : * -> /(x)",
                iterations: 6,
                seed: 1,
                angle: 36.0,
                step: 1.0,
                width: 0.1,
                elasticity: 0.05,
                tropism: Some([0.0, -1.0, 0.0]),
            },
            // Buds that open once they have stood two steps, a symbol ignored that the finalization clears, and a
            // finalization of its own define, comment and props.
            Generator {
                source_code: "#define l 0.5\n#ignore: +\nomega: A\nA -> F(l) [+ B] A\nB : age >= 2 -> F(l) C",
                finalization_code: "#define k 2\n// the buds open\nA -> ~(1, k)\nC -> ,(1) ~(0)",
                iterations: 5,
                seed: 3,
                angle: 30.0,
                step: 1.0,
                width: 0.05,
                elasticity: 0.4,
                tropism: Some([0.2, -1.0, 0.0]),
            },
        ];
        for generator in &generators {
            assert!(
                !grows_as_in_overlands(generator).props.is_empty(),
                "its finalization draws props in Overlands"
            );
        }
    }
}
