//! Plants (canvas #28): an L-system's source, as symbios reads it, grown its steps from its seed, its modules held to
//! [`MAX_PLANT_MODULES`], interpreted by symbios-turtle-3d's turtle with the standard symbols (`F` draws a step, `+` and
//! `-` turn, `[` and `]` branch, `!` sets the width, `'` the colour and `,` the material), and meshed by bevy_symbios
//! as tubes, one mesh for each material its modules name, in the order of their numbers.
//!
//! - A `define` the node gives takes the place of the source's own `#define` line of that name, or is added before the
//!   source where it has none: symbios compiles its defines into its rules as it reads them.
//! - The turtle's angle, step and first width are the node's where it gives them, the turtle's defaults otherwise.
//! - Each material's colour is the node's `colors` entry of its number, a name shaded for the theme as a solid's
//!   colour is, or the plant palette's: bark, leaf, blossom and fruit, then grey. A colour a module sets with `'`
//!   tints it.
//! - A module drawn as a prop (`~`) is not drawn: bevy_symbios meshes the strands alone.

use bevy::prelude::*;
use bevy_symbios::LSystemMeshBuilder;
use bevy_symbios::symbios_turtle_3d::{Skeleton, TurtleConfig, TurtleInterpreter};
use symbios::System;
use symbios_canvas_protocol::grown::{GrownAt, MAX_PLANT_MODULES, PlantAt, PlantGiven};
use symbios_canvas_protocol::scene::Bounds;
use symbios_canvas_protocol::{Code, Failure, SceneNode};

use super::Part;

/// The sides of a plant's tubes round their axis.
const TUBE_SIDES: u32 = 8;

/// A plant's palette, by its materials' numbers, where its node gives no colour of that number: bark, leaf, blossom
/// and fruit, in sRGB.
const PALETTE: [[u8; 3]; 4] = [[110, 80, 50], [70, 140, 60], [225, 190, 80], [180, 60, 60]];

/// The colour of a material past the palette, in sRGB.
const PAST_PALETTE: [u8; 3] = [200, 200, 200];

/// The source `source` with the numbers of `define` in place of its own `#define`s of their names, and those it lacks
/// added before it: each written in brackets, so that a negative number reads as one.
fn source_with(source: &str, define: &[(String, f64)]) -> String {
    let mut written: Vec<&str> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for line in source.lines() {
        let given = line
            .trim_start()
            .strip_prefix("#define")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|name| define.iter().find(|(given, _)| given == name));
        match given {
            Some((name, value)) => {
                lines.push(format!("#define {name} ({value})"));
                written.push(name);
            }
            None => lines.push(line.to_owned()),
        }
    }
    let added = define
        .iter()
        .filter(|(name, _)| !written.contains(&name.as_str()))
        .map(|(name, value)| format!("#define {name} ({value})"));
    added.chain(lines).collect::<Vec<_>>().join("\n")
}

/// The skeleton the plant `given` grows, as `at` reads its numbers: its source read with its defines, grown its steps
/// from its seed, its modules held to [`MAX_PLANT_MODULES`], and walked by the turtle. An error, in the canvas's
/// words, for a source that does not read or a growth past the modules' cap.
fn skeleton_of(given: &PlantGiven, at: &PlantAt) -> Result<Skeleton, String> {
    let source = source_with(&given.source, &at.define);
    let mut system = System::from_source(&source)
        .map_err(|error| format!("its source does not read: {error}"))?;
    system.max_capacity = MAX_PLANT_MODULES;
    system.set_seed(at.seed);
    system.derive(at.steps as usize).map_err(|error| {
        format!(
            "it does not grow {} steps, within {MAX_PLANT_MODULES} modules: {error}",
            at.steps
        )
    })?;
    let defaults = TurtleConfig::default();
    let config = TurtleConfig {
        default_angle: at
            .angle
            .map_or(defaults.default_angle, |angle| (angle as f32).to_radians()),
        default_step: at.step.map_or(defaults.default_step, |step| step as f32),
        initial_width: at
            .width
            .map_or(defaults.initial_width, |width| width as f32),
        ..defaults
    };
    Ok(TurtleInterpreter::new(config)
        .with_standard_symbols(&mut system.interner)
        .build_skeleton(&system.state))
}

/// Checks the plant `node` gives, `given`, at `at`, as it is put: its source reads and grows, as it stands at rest;
/// and gives its bounds at rest, round its origin, from where its turtle went.
pub fn check(given: &PlantGiven, node: &SceneNode, at: &str) -> Result<Bounds, Failure> {
    let Some(GrownAt::Plant(rest)) = node.grown_at(&|_| None) else {
        return Err(Failure::new(
            Code::Internal,
            format!("`{at}` reads as no plant"),
            "this is a bug in the canvas: report it with the command",
        ));
    };
    let skeleton = skeleton_of(given, &rest).map_err(|why| {
        Failure::new(
            Code::BadContent,
            format!("`{at}.source` does not grow a plant: {why}"),
            "give the L-system as symbios reads it: `#define`s, `omega:` and rules of the form `A -> B`, one a line",
        )
    })?;
    Ok(bounds_of(&skeleton))
}

/// Where the turtle of `skeleton` went, each point widened by its radius; a hand's breadth round the origin for a
/// plant that draws nothing.
fn bounds_of(skeleton: &Skeleton) -> Bounds {
    let mut least = Vec3::splat(f32::INFINITY);
    let mut most = Vec3::splat(f32::NEG_INFINITY);
    for point in skeleton.strands.iter().flatten() {
        least = least.min(point.position - Vec3::splat(point.radius));
        most = most.max(point.position + Vec3::splat(point.radius));
    }
    for prop in &skeleton.props {
        least = least.min(prop.position);
        most = most.max(prop.position);
    }
    if !(least.is_finite() && most.is_finite()) {
        return [[-0.1, 0.0, -0.1], [0.1, 0.1, 0.1]];
    }
    let corner = |point: Vec3| [point.x, point.y, point.z].map(f64::from);
    [corner(least), corner(most)]
}

/// Grows the plant `given`, as `at` reads its numbers, drawn in the dark theme when `dark`: a part for each material
/// its modules name, in the order of their numbers, of its colour.
pub fn grow(given: &PlantGiven, at: &PlantAt, dark: bool) -> Result<Vec<Part>, String> {
    let skeleton = skeleton_of(given, at)?;
    let mut meshes: Vec<(u16, Mesh)> = LSystemMeshBuilder::new()
        .with_resolution(TUBE_SIDES)
        .build(&skeleton)
        .into_iter()
        .collect();
    meshes.sort_by_key(|(material, _)| *material);
    Ok(meshes
        .into_iter()
        .map(|(material, mesh)| Part {
            mesh,
            color: color_of(given, material, dark),
            two_sided: true,
        })
        .collect())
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
    use super::*;

    #[test]
    fn a_define_takes_the_place_of_the_sources_own_and_one_it_lacks_is_added() {
        let source = "#define a 25\n#define b 2\nomega: X\nX -> F";
        let written = source_with(source, &[("a".to_owned(), -40.5), ("c".to_owned(), 3.0)]);
        assert_eq!(
            written,
            "#define c (3)\n#define a (-40.5)\n#define b 2\nomega: X\nX -> F"
        );
        let system = System::from_source(&written).expect("the written source reads");
        assert_eq!(system.constants["a"], -40.5);
        assert_eq!(system.constants["b"], 2.0);
        assert_eq!(system.constants["c"], 3.0);
    }
}
