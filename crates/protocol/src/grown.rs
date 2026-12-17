//! What a scene grows with the Symbios family's engines (milestone M6, canvas #26 to #29): a body from a
//! symbios-avatar record or a seed, a plant from an L-system, a building from a CGA shape grammar and a terrain from a
//! heightmap or a generator's parameters, each a node of a scene ([`crate::NodeGeometry`]); and a generated texture,
//! the material of a solid's or a grown node's surface ([`TextureGiven`]).
//!
//! The protocol reads and checks what an agent gives: its shape, its ranges and its caps. The canvas parses each
//! one's text with its engine as it is put, refuses one its build lacks the feature of, and grows it in the
//! background. A number this module marks "or a name" is a number or the name of a number of the board's state
//! ([`CameraValue`]), read as a pass draws the scene, as a node's `move` is (canvas #56), and held to its field's range
//! ([`Rule`]): a change of it grows the node again, the old one shown until the new one is there. Where a scene is
//! framed, as it was put, a name reads as its field's default, and a `define`'s or an `attr`'s as the grammar's own
//! value ([`SceneNode::grown_at`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::scene::{CameraValue, MAX_SCENE_NUMBER, NodeGeometry, SceneNode};
use crate::span::Color;
use crate::{Code, Failure, Id, MAX_LABEL_BYTES};

/// The most grown nodes a scene holds, its avatars, plants, buildings and terrains together, its groups' counted.
pub const MAX_SCENE_GROWN: usize = 16;

/// The most generated textures a scene holds, its groups' counted: each is generated, and held on the GPU, apart.
pub const MAX_SCENE_TEXTURES: usize = 16;

/// The most bytes of a grown node's text: a plant's `source`, a building's `rules`, and an avatar's `record` and a
/// texture's `config` as JSON writes them.
pub const MAX_GROWN_TEXT: usize = 64 * 1024;

/// The most distinct names of the board's state the fields of one grown node give, its texture's included.
pub const MAX_NODE_NAMES: usize = 8;

/// The most entries of a plant's `define` or a building's `attr`.
pub const MAX_GROWN_PARAMS: usize = 32;

/// The most bytes of the name of a `define`, an `attr` or a building's `start`.
pub const MAX_PARAM_NAME: usize = 64;

/// The most steps a plant grows.
pub const MAX_PLANT_STEPS: f64 = 16.0;

/// The steps a plant grows when it gives none.
pub const PLANT_STEPS: f64 = 4.0;

/// The most modules a plant's L-system holds as it grows, Overlands' own cap, 2^20 (canvas #69): a derivation past it
/// fails.
pub const MAX_PLANT_MODULES: usize = 1 << 20;

/// The most colours a plant gives, one for each material its L-system names.
pub const MAX_PLANT_COLORS: usize = 16;

/// The most entries of a plant's `props`, a shape for each prop number its L-system names.
pub const MAX_PLANT_PROPS: usize = 16;

/// The most terminals a building's derivation emits: one past it fails.
pub const MAX_BUILDING_TERMINALS: usize = 20_000;

/// The sides of a building's lot when it gives none, `[w, d]` in metres.
pub const BUILDING_LOT: [f64; 2] = [10.0, 10.0];

/// The rule a building's derivation starts from when it gives none.
pub const BUILDING_START: &str = "Lot";

/// The most samples along a side of a terrain, generated or given.
pub const MAX_TERRAIN_SIDE: u32 = 513;

/// The samples along a side of a generated terrain that gives no `size`.
pub const TERRAIN_SIDE: u32 = 129;

/// The side of a generated texture, in pixels, when its node gives none.
pub const TEXTURE_SIDE: u32 = 512;

/// The least side of a generated texture, in pixels.
pub const MIN_TEXTURE_SIDE: u32 = 16;

/// The most side of a generated texture, in pixels.
pub const MAX_TEXTURE_SIDE: u32 = 1024;

/// The most triangles a grown node draws: a growth past it fails, and its view says so.
pub const MAX_GROWN_TRIANGLES: u64 = 1_000_000;

/// The most triangles a scene's grown nodes draw together, an avatar's body not counted, as its engine keeps it within
/// a budget of its own: a growth that takes them past it fails, and its view says so.
pub const MAX_SCENE_GROWN_TRIANGLES: u64 = 4_000_000;

/// The largest seed of an avatar, a plant, a building or a terrain: 2^53 - 1, the largest whole number every number of
/// the protocol holds exactly.
pub const MAX_SEED: f64 = 9_007_199_254_740_991.0;

/// The largest seed of a texture, whose generators take 32 bits.
pub const MAX_TEXTURE_SEED: f64 = 4_294_967_295.0;

/// The range a grown node's number keeps: a number given is refused outside it, and the number a name holds is held to
/// it ([`Rule::hold`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// A whole number from the first to the second, both included; a name's number is rounded.
    Whole(f64, f64),
    /// A number from the first to the second, both included.
    Within(f64, f64),
}

impl Rule {
    /// The number a name holds, `number`, held to the range: none for one that is no number.
    pub fn hold(self, number: f64) -> Option<f64> {
        if number.is_nan() {
            return None;
        }
        Some(match self {
            Self::Whole(low, high) => number.round().clamp(low, high),
            Self::Within(low, high) => number.clamp(low, high),
        })
    }

    /// Whether `number`, given at `place`, keeps the range, [`Code::BadContent`] if not.
    pub(crate) fn check(self, place: &str, number: f64) -> Result<(), Failure> {
        let (low, high, whole) = match self {
            Self::Whole(low, high) => (low, high, true),
            Self::Within(low, high) => (low, high, false),
        };
        if number.is_finite() && (low..=high).contains(&number) && (!whole || number.fract() == 0.0)
        {
            return Ok(());
        }
        let what = if whole { "a whole number" } else { "a number" };
        Err(bad(
            format!("`{place}` is {number}, and it is {what} from {low} to {high}"),
            format!(
                "give `{place}` as {what} from {low} to {high}, or the name of a number of the board's state, held to \
                 that range"
            ),
        ))
    }
}

/// The rule of a seed of an avatar, a plant, a building or a terrain.
const SEED: Rule = Rule::Whole(0.0, MAX_SEED);

/// The rule of a `define`'s or an `attr`'s number.
const PARAM: Rule = Rule::Within(-MAX_SCENE_NUMBER, MAX_SCENE_NUMBER);

/// The rule of a side of a building's lot, in metres.
const LOT: Rule = Rule::Within(0.01, 10_000.0);

/// The rule of a texture's seed.
const TEXTURE_SEED: Rule = Rule::Whole(0.0, MAX_TEXTURE_SEED);

/// The rule of how many times a texture repeats along a face's side.
const REPEAT: Rule = Rule::Within(0.001, 1000.0);

/// The rule of a plant's `prop_scale`.
const PROP_SCALE: Rule = Rule::Within(0.0, 1000.0);

/// The rule of a plant's `elasticity`: the turtle bends by none at or under 0, which Overlands takes too.
const ELASTICITY: Rule = Rule::Within(-1000.0, 1000.0);

/// The rule of each of a plant's `tropism`'s three numbers.
const TROPISM: Rule = Rule::Within(-1000.0, 1000.0);

/// A body's plan when it is rolled from a seed: a person, a beast on four legs, or a body with wings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Archetype {
    /// Two legs and two arms.
    Humanoid,
    /// Four legs.
    Quadruped,
    /// Wings.
    Winged,
}

/// An avatar, `avatar` on the wire (canvas #27): a body rolled from a `seed` of an `archetype`, or a symbios-avatar
/// `record`, exactly one of the two; its face, an expression's name, and a pose, a gesture of its body held at a point.
/// The node's `animation` plays `idle`, `walk`, `talk` or a gesture of its body on a clock of the board.
///
/// ```json
/// {"seed": 7, "archetype": "humanoid", "face": "happy"}
/// {"record": {"name": "Ada", "archetype": {"$type": "network.symbios.avatar.defs#humanoid"}}, "pose": {"name": "Bow", "at": "bow"}}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AvatarGiven {
    /// The seed it is rolled from, a whole number from 0 to [`MAX_SEED`], or a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<CameraValue>,
    /// The plan a seed rolls: a person when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archetype: Option<Archetype>,
    /// A record as symbios-avatar writes it, at most [`MAX_GROWN_TEXT`] bytes, which the canvas sanitises.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Value>,
    /// The expression its face rests in, by its name in symbios-avatar's presets; neutral when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    /// A gesture of its body held at a point of it; the body standing when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<AvatarPose>,
}

/// An avatar's pose: a gesture of its body, by the name its roster gives it, held at a point of it, from 0, where it
/// starts, to 1, where it ends; 0.5 when not given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AvatarPose {
    /// The gesture's name.
    pub name: String,
    /// The point of it, 0 to 1, or a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<CameraValue>,
}

/// A plant, `plant` on the wire (canvas #28): an L-system's source, as symbios reads it, `#define`s, `omega:` and
/// rules, grown `steps` times from a `seed`, drawn by a 3D turtle as tubes, `F` drawing a step; its `define`s set over
/// the source's own, and the turtle's angle, step and width over its defaults. A module's name is a word: `F F` is two
/// steps, and `FF` a module of its own, which draws nothing. Each segment is of the material in force where it starts,
/// a branch's first segment of the one at its `[`, so that `,(1) f(0)` in a branch starts a tube of material 1. A prop,
/// `~`, draws a shape where the turtle stands, turned as it is turned (canvas #67): its `props` entry of the prop's
/// number, the first number the `~` gives, 0 when it gives none, and a leaf where `props` gives none, as in Overlands;
/// `~(n, s)` scales it by `s`, `~(n, x, y, z)` along each axis, and `prop_scale` all of them. It is of the material in
/// force where it stands.
///
/// It grows as an Overlands L-system grows (canvas #69): its source read a line at a time, as Overlands reads one, so
/// that a line that is no rule is refused; a step at a time, its state's clock a step on after each, so that a rule's
/// `age` counts the steps since its module was last rewritten; then, where it gives a `finalization`, once more by the
/// finalization's rules alone, as Overlands applies a generator's `finalization_code`. The turtle bends each step
/// toward `tropism` by `elasticity`, and draws its `step` and its first `width` at no less than 0.001 m, as Overlands'
/// does.
///
/// ```json
/// {"source": "#define a 25\nomega: X\nX -> F[+(a)X][-(a)X]F X\nF -> F F", "steps": "growth", "define": {"a": "bend"}}
/// {"source": "omega: F A\nA -> [+F ~] [-F ~(1)] F A", "props": {"1": "sphere"}, "prop_scale": 0.8}
/// {"source": "omega: A\nA -> F [+F B] A", "finalization": "B -> ,(1) ~", "tropism": [0, -1, 0], "elasticity": 0.2}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlantGiven {
    /// The L-system's text, at most [`MAX_GROWN_TEXT`] bytes.
    pub source: String,
    /// The rules applied once after its steps, at most [`MAX_GROWN_TEXT`] bytes: `#define`s and rules, one a line, as
    /// an Overlands L-system's `finalization_code` gives them, read once the source's rules and the symbols they
    /// ignore are cleared, its `omega:` lines and `//` comments skipped; none when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finalization: Option<String>,
    /// How many times its rules apply, a whole number from 0 to [`MAX_PLANT_STEPS`], or a name;
    /// [`PLANT_STEPS`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<CameraValue>,
    /// The seed of its stochastic rules, or a name; 0 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<CameraValue>,
    /// Numbers its `#define`s take in place of the source's and the finalization's own, by their names, each a number
    /// or a name; a define the source lacks is added to it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub define: BTreeMap<String, CameraValue>,
    /// The turtle's turn when a module gives none, in degrees, or a name; the turtle's default when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<CameraValue>,
    /// The turtle's step when a module gives none, in metres, 0 to 1,000, or a name, drawn at no less than 0.001;
    /// the turtle's default when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<CameraValue>,
    /// The width the turtle starts with, in metres, or a name; the turtle's default when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<CameraValue>,
    /// How far each step bends toward `tropism`, -1,000 to 1,000, or a name: the angle in radians it turns by is this
    /// times the length of the cross product of its heading and `tropism`, and none at or under 0; 0 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elasticity: Option<CameraValue>,
    /// The direction its steps bend toward, `[x, y, z]`, each -1,000 to 1,000 or a name, its length scaling the bend,
    /// `[0, -1, 0]` for branches that droop; none when not given, and a name that holds no number counts as 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tropism: Option<[CameraValue; 3]>,
    /// A colour for each material its modules name, the first for material 0; a bark and leaf palette when not given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<String>,
    /// The shape of each prop number its `~`s give, at most [`MAX_PLANT_PROPS`], by the number written as JSON keys
    /// are, `"1"`: as an Overlands L-system's `prop_mappings` gives them; a leaf for a number it does not give.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub props: BTreeMap<u16, PropShape>,
    /// How large its props are drawn, a factor over the size each `~` gives, 0 to 1,000, or a name; 1 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prop_scale: Option<CameraValue>,
}

/// The shape a plant's prop draws (canvas #67): Overlands' six, of its sizes, at the prop's origin, where the turtle
/// stood: a card stands up its y axis from there, and the other four are centred on it. The names Overlands writes,
/// capitalised, are read too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropShape {
    /// A flat card, 0.5 m wide and 0.8 m long.
    #[serde(alias = "Leaf")]
    Leaf,
    /// A flat card, 0.7 m wide and 1 m long.
    #[serde(alias = "Twig")]
    Twig,
    /// A ball of 0.2 m radius.
    #[serde(alias = "Sphere")]
    Sphere,
    /// A cone of 0.15 m radius and 0.4 m height, its tip up its y axis.
    #[serde(alias = "Cone")]
    Cone,
    /// A cylinder of 0.1 m radius and 0.5 m height along its y axis.
    #[serde(alias = "Cylinder")]
    Cylinder,
    /// A cube of 0.3 m sides.
    #[serde(alias = "Cube")]
    Cube,
}

/// A building, `building` on the wire (canvas #28): a CGA shape grammar's `rules`, as symbios-shape reads them, one
/// statement a line, derived from the rule `start` on a lot of `[w, d]` metres, with its `attr`s set over the
/// grammar's own.
///
/// ```json
/// {"rules": "attr Floors = 4\nLot --> Extrude(Floors * 3) Comp(Faces) { Top: Roof | Side: Wall }", "lot": [12, 8], "attr": {"Floors": "floors"}}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingGiven {
    /// The grammar's text, at most [`MAX_GROWN_TEXT`] bytes.
    pub rules: String,
    /// The lot's sides along x and z, each in metres, 0.01 to 10,000, or a name; [`BUILDING_LOT`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lot: Option<[CameraValue; 2]>,
    /// The rule the derivation starts from; [`BUILDING_START`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// The seed of its stochastic rules, or a name; 0 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<CameraValue>,
    /// Numbers its `attr`s take in place of the grammar's own, by their names, each a number or a name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attr: BTreeMap<String, CameraValue>,
}

/// The generator of a terrain's heights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Noise {
    /// Fractal noise: octaves of noise, each finer and fainter.
    #[default]
    Fbm,
    /// The diamond-square algorithm's ridges and valleys.
    Diamond,
    /// Terraced cells.
    Voronoi,
}

impl Noise {
    /// Its name, as `noise` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fbm => "fbm",
            Self::Diamond => "diamond",
            Self::Voronoi => "voronoi",
        }
    }

    /// The fields of its own a terrain takes.
    fn takes(self) -> &'static [&'static str] {
        match self {
            Self::Fbm => &["octaves", "persistence", "lacunarity", "frequency"],
            Self::Diamond => &["roughness"],
            Self::Voronoi => &["cells", "terraces"],
        }
    }
}

/// A terrain, `terrain` on the wire (canvas #29): a grid of heights, given as rows of numbers in metres, or generated
/// from a `seed` by its `noise`, `size` samples a side, its lowest point at 0 and its highest at `height`; then worn by
/// `erosion`, drops of rain, and `thermal`, slides of loose ground. Its samples are `spacing` metres apart, its middle
/// on the node's origin.
///
/// ```json
/// {"size": 129, "spacing": 0.25, "height": 6, "seed": 3, "noise": "fbm", "octaves": 6, "erosion": 20000}
/// {"heights": [[0, 0.2, 0.1], [0.3, 1, 0.4], [0.1, 0.2, 0]], "spacing": 1}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainGiven {
    /// The samples along each side of a generated grid, 2 to [`MAX_TERRAIN_SIDE`]; [`TERRAIN_SIDE`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// The heights of a given grid, in metres: 2 to [`MAX_TERRAIN_SIDE`] rows along z, each of the same 2 to
    /// [`MAX_TERRAIN_SIDE`] numbers along x. A terrain gives these or generates its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heights: Option<Vec<Vec<f64>>>,
    /// The metres between two samples, 0.001 to 100, or a name; 0.25 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<CameraValue>,
    /// The metres from a generated terrain's lowest point to its highest, 0 to 10,000, or a name; 4 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<CameraValue>,
    /// The seed of its generator and its erosion, or a name; 0 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<CameraValue>,
    /// Its generator; [`Noise::Fbm`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise: Option<Noise>,
    /// Fractal noise's octaves, 1 to 12, or a name; 6 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub octaves: Option<CameraValue>,
    /// How much fainter each octave is than the one before, 0 to 1, or a name; 0.5 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistence: Option<CameraValue>,
    /// How much finer each octave is than the one before, 1 to 4, or a name; 2 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacunarity: Option<CameraValue>,
    /// The waves of the first octave across the grid, 0.001 to 64, or a name; 3 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<CameraValue>,
    /// The diamond-square's roughness, 0 to 1, or a name; 0.5 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<CameraValue>,
    /// The Voronoi cells, 1 to 256, or a name; 16 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<CameraValue>,
    /// The Voronoi terraces, 1 to 64, or a name; 6 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terraces: Option<CameraValue>,
    /// The drops of rain that wear it, 0 to 200,000, or a name; none when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erosion: Option<CameraValue>,
    /// The passes of loose ground sliding down its steep slopes, 0 to 200, or a name; none when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal: Option<CameraValue>,
}

/// A generated texture, the `texture` of a solid, a plant, a building or a terrain (canvas #29): a symbios-texture
/// generator's `config`, as that crate writes it, tagged by its `$type`, at most [`MAX_GROWN_TEXT`] bytes, which the
/// canvas holds to the generator's own envelope; its colour, its surface's relief and its roughness on the node's
/// material, the node's `color` tinting it.
///
/// ```json
/// {"config": {"$type": "Brick", "seed": 7}, "seed": "pattern", "size": 512, "repeat": 4}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureGiven {
    /// The generator's config.
    pub config: Value,
    /// A seed in place of the config's own, a whole number from 0 to [`MAX_TEXTURE_SEED`], or a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<CameraValue>,
    /// Its side in pixels, [`MIN_TEXTURE_SIDE`] to [`MAX_TEXTURE_SIDE`]; [`TEXTURE_SIDE`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// How many times it repeats along each side of a face, 0.001 to 1,000, or a name; 1 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<CameraValue>,
}

/// A body as a pass reads its avatar: its seed, none for a record or for a seed's name that holds no number, and the
/// point of its pose.
#[derive(Debug, Clone, PartialEq)]
pub struct AvatarAt {
    /// The seed it is rolled from.
    pub seed: Option<u64>,
    /// The point of its pose, 0 to 1.
    pub pose_at: f64,
}

/// A plant as a pass reads it, every name read: how many steps it grows, its seed, its `define`s that hold a number,
/// the turtle's numbers it gives, how its steps bend, and how large its props are drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct PlantAt {
    /// How many times its rules apply.
    pub steps: u32,
    /// The seed of its stochastic rules.
    pub seed: u64,
    /// Its `define`s that hold a number, in their names' order; one whose name holds none keeps the source's own.
    pub define: Vec<(String, f64)>,
    /// The turtle's turn, in degrees.
    pub angle: Option<f64>,
    /// The turtle's step, in metres.
    pub step: Option<f64>,
    /// The turtle's first width, in metres.
    pub width: Option<f64>,
    /// How far each step bends toward its tropism: 0 when not given.
    pub elasticity: f64,
    /// The direction its steps bend toward, each number whose name holds none 0: none when not given.
    pub tropism: Option<[f64; 3]>,
    /// The factor its props are drawn at, over the size each `~` gives.
    pub prop_scale: f64,
}

/// A building as a pass reads it, every name read.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildingAt {
    /// Its lot's sides along x and z, in metres.
    pub lot: [f64; 2],
    /// The seed of its stochastic rules.
    pub seed: u64,
    /// Its `attr`s that hold a number, in their names' order; one whose name holds none keeps the grammar's own.
    pub attr: Vec<(String, f64)>,
}

/// A terrain as a pass reads it, every name read and every field left out its default.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainAt {
    /// The metres between two samples.
    pub spacing: f64,
    /// The metres from a generated terrain's lowest point to its highest.
    pub height: f64,
    /// The seed of its generator and its erosion.
    pub seed: u64,
    /// Fractal noise's octaves.
    pub octaves: u32,
    /// How much fainter each octave is.
    pub persistence: f64,
    /// How much finer each octave is.
    pub lacunarity: f64,
    /// The waves of the first octave across the grid.
    pub frequency: f64,
    /// The diamond-square's roughness.
    pub roughness: f64,
    /// The Voronoi cells.
    pub cells: u32,
    /// The Voronoi terraces.
    pub terraces: u32,
    /// The drops of rain that wear it.
    pub erosion: u32,
    /// The passes of loose ground sliding down.
    pub thermal: u32,
}

/// A texture as a pass reads it, every name read.
#[derive(Debug, Clone, PartialEq)]
pub struct TextureAt {
    /// A seed in place of the config's own.
    pub seed: Option<u32>,
    /// Its side in pixels.
    pub size: u32,
    /// How many times it repeats along each side of a face.
    pub repeat: f64,
}

/// What a grown node grows as a pass reads it ([`SceneNode::grown_at`]).
#[derive(Debug, Clone, PartialEq)]
pub enum GrownAt {
    /// An avatar.
    Avatar(AvatarAt),
    /// A plant.
    Plant(PlantAt),
    /// A building.
    Building(BuildingAt),
    /// A terrain.
    Terrain(TerrainAt),
}

/// A number of a grown node's fields that may name a value: its place in the node, such as `plant.steps` or
/// `texture.seed`, the value, and its rule.
#[derive(Debug, Clone, PartialEq)]
pub struct GrownNumber<'a> {
    /// Its place in its node.
    pub place: String,
    /// The number or the name.
    pub value: &'a CameraValue,
    /// Its range.
    pub rule: Rule,
}

/// The default of each of a terrain's numbers, by its field.
const TERRAIN_DEFAULTS: [(&str, f64, Rule); 12] = [
    ("spacing", 0.25, Rule::Within(0.001, 100.0)),
    ("height", 4.0, Rule::Within(0.0, 10_000.0)),
    ("seed", 0.0, SEED),
    ("octaves", 6.0, Rule::Whole(1.0, 12.0)),
    ("persistence", 0.5, Rule::Within(0.0, 1.0)),
    ("lacunarity", 2.0, Rule::Within(1.0, 4.0)),
    ("frequency", 3.0, Rule::Within(0.001, 64.0)),
    ("roughness", 0.5, Rule::Within(0.0, 1.0)),
    ("cells", 16.0, Rule::Whole(1.0, 256.0)),
    ("terraces", 6.0, Rule::Whole(1.0, 64.0)),
    ("erosion", 0.0, Rule::Whole(0.0, 200_000.0)),
    ("thermal", 0.0, Rule::Whole(0.0, 200.0)),
];

impl TerrainGiven {
    /// Its numbers by their fields, in [`TERRAIN_DEFAULTS`]' order, each as given.
    fn fields(&self) -> [Option<&CameraValue>; 12] {
        [
            self.spacing.as_ref(),
            self.height.as_ref(),
            self.seed.as_ref(),
            self.octaves.as_ref(),
            self.persistence.as_ref(),
            self.lacunarity.as_ref(),
            self.frequency.as_ref(),
            self.roughness.as_ref(),
            self.cells.as_ref(),
            self.terraces.as_ref(),
            self.erosion.as_ref(),
            self.thermal.as_ref(),
        ]
    }

    /// The samples along x and z of its grid: its rows' length and their count, or its `size` both ways.
    pub fn samples(&self) -> [u32; 2] {
        match &self.heights {
            Some(rows) => {
                let along = rows.first().map_or(0, Vec::len);
                // INTENTIONAL: a check holds both to MAX_TERRAIN_SIDE before anything reads them.
                [along as u32, rows.len() as u32]
            }
            None => [self.size.unwrap_or(TERRAIN_SIDE); 2],
        }
    }
}

impl SceneNode {
    /// The numbers of its grown fields that may name values, its texture's after its geometry's, each with its place
    /// in the node and its rule: none for a node that grows nothing and has no texture.
    pub fn grown_numbers(&self) -> Vec<GrownNumber<'_>> {
        /// Notes `value`, at `place`, of `rule`, when it is given.
        fn push<'a>(
            found: &mut Vec<GrownNumber<'a>>,
            place: String,
            value: Option<&'a CameraValue>,
            rule: Rule,
        ) {
            if let Some(value) = value {
                found.push(GrownNumber { place, value, rule });
            }
        }
        let mut found = Vec::new();
        let at = Rule::Within(0.0, 1.0);
        match &self.geometry {
            NodeGeometry::Avatar(avatar) => {
                push(&mut found, "avatar.seed".into(), avatar.seed.as_ref(), SEED);
                if let Some(pose) = &avatar.pose {
                    push(&mut found, "avatar.pose.at".into(), pose.at.as_ref(), at);
                }
            }
            NodeGeometry::Plant(plant) => {
                let steps = Rule::Whole(0.0, MAX_PLANT_STEPS);
                push(
                    &mut found,
                    "plant.steps".into(),
                    plant.steps.as_ref(),
                    steps,
                );
                push(&mut found, "plant.seed".into(), plant.seed.as_ref(), SEED);
                for (name, value) in &plant.define {
                    push(
                        &mut found,
                        format!("plant.define.{name}"),
                        Some(value),
                        PARAM,
                    );
                }
                for (field, value, rule) in [
                    ("angle", &plant.angle, Rule::Within(-360.0, 360.0)),
                    ("step", &plant.step, Rule::Within(0.0, 1000.0)),
                    ("width", &plant.width, Rule::Within(0.0, 1000.0)),
                    ("elasticity", &plant.elasticity, ELASTICITY),
                    ("prop_scale", &plant.prop_scale, PROP_SCALE),
                ] {
                    push(&mut found, format!("plant.{field}"), value.as_ref(), rule);
                }
                if let Some(tropism) = &plant.tropism {
                    for (index, number) in tropism.iter().enumerate() {
                        push(
                            &mut found,
                            format!("plant.tropism[{index}]"),
                            Some(number),
                            TROPISM,
                        );
                    }
                }
            }
            NodeGeometry::Building(building) => {
                if let Some(lot) = &building.lot {
                    for (index, side) in lot.iter().enumerate() {
                        push(
                            &mut found,
                            format!("building.lot[{index}]"),
                            Some(side),
                            LOT,
                        );
                    }
                }
                push(
                    &mut found,
                    "building.seed".into(),
                    building.seed.as_ref(),
                    SEED,
                );
                for (name, value) in &building.attr {
                    push(
                        &mut found,
                        format!("building.attr.{name}"),
                        Some(value),
                        PARAM,
                    );
                }
            }
            NodeGeometry::Terrain(terrain) => {
                for ((field, _, rule), value) in TERRAIN_DEFAULTS.iter().zip(terrain.fields()) {
                    push(&mut found, format!("terrain.{field}"), value, *rule);
                }
            }
            _ => {}
        }
        if let Some(texture) = &self.texture {
            push(
                &mut found,
                "texture.seed".into(),
                texture.seed.as_ref(),
                TEXTURE_SEED,
            );
            push(
                &mut found,
                "texture.repeat".into(),
                texture.repeat.as_ref(),
                REPEAT,
            );
        }
        found
    }

    /// The distinct names of the board's state its grown fields give, in the order they first come: what a pass reads
    /// for it, at most [`MAX_NODE_NAMES`] in a scene a put kept.
    pub fn grown_names(&self) -> Vec<&Id> {
        let mut names: Vec<&Id> = Vec::new();
        for number in self.grown_numbers() {
            if let Some(name) = number.value.name()
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        names
    }

    /// What it grows, each name of its grown fields read with `number`, which gives the number a value of the board's
    /// state holds, held to its field's range: a name that holds none reads as its field's default, and a `define`'s
    /// or an `attr`'s as the grammar's own. None for a node that grows nothing.
    pub fn grown_at(&self, number: &dyn Fn(&Id) -> Option<f64>) -> Option<GrownAt> {
        let read = |value: Option<&CameraValue>, rule: Rule| -> Option<f64> {
            match value? {
                CameraValue::Number(given) => Some(*given),
                CameraValue::Named(name) => number(name).and_then(|held| rule.hold(held)),
            }
        };
        // INTENTIONAL: each number is whole and within its rule's range, which a u64 or a u32 holds.
        let whole = |number: f64| number as u64;
        Some(match &self.geometry {
            NodeGeometry::Avatar(avatar) => GrownAt::Avatar(AvatarAt {
                seed: read(avatar.seed.as_ref(), SEED).map(whole),
                pose_at: avatar
                    .pose
                    .as_ref()
                    .and_then(|pose| read(pose.at.as_ref(), Rule::Within(0.0, 1.0)))
                    .unwrap_or(0.5),
            }),
            NodeGeometry::Plant(plant) => GrownAt::Plant(PlantAt {
                steps: read(plant.steps.as_ref(), Rule::Whole(0.0, MAX_PLANT_STEPS))
                    .unwrap_or(PLANT_STEPS) as u32,
                seed: read(plant.seed.as_ref(), SEED).map_or(0, whole),
                define: plant
                    .define
                    .iter()
                    .filter_map(|(name, value)| Some((name.clone(), read(Some(value), PARAM)?)))
                    .collect(),
                angle: read(plant.angle.as_ref(), Rule::Within(-360.0, 360.0)),
                step: read(plant.step.as_ref(), Rule::Within(0.0, 1000.0)),
                width: read(plant.width.as_ref(), Rule::Within(0.0, 1000.0)),
                elasticity: read(plant.elasticity.as_ref(), ELASTICITY).unwrap_or(0.0),
                tropism: plant.tropism.as_ref().map(|tropism| {
                    tropism
                        .each_ref()
                        .map(|number| read(Some(number), TROPISM).unwrap_or(0.0))
                }),
                prop_scale: read(plant.prop_scale.as_ref(), PROP_SCALE).unwrap_or(1.0),
            }),
            NodeGeometry::Building(building) => GrownAt::Building(BuildingAt {
                lot: match &building.lot {
                    Some(lot) => [0, 1]
                        .map(|index| read(Some(&lot[index]), LOT).unwrap_or(BUILDING_LOT[index])),
                    None => BUILDING_LOT,
                },
                seed: read(building.seed.as_ref(), SEED).map_or(0, whole),
                attr: building
                    .attr
                    .iter()
                    .filter_map(|(name, value)| Some((name.clone(), read(Some(value), PARAM)?)))
                    .collect(),
            }),
            NodeGeometry::Terrain(terrain) => {
                let mut numbers = [0.0; 12];
                for (slot, ((_, default, rule), value)) in numbers
                    .iter_mut()
                    .zip(TERRAIN_DEFAULTS.iter().zip(terrain.fields()))
                {
                    *slot = read(value, *rule).unwrap_or(*default);
                }
                let [
                    spacing,
                    height,
                    seed,
                    octaves,
                    persistence,
                    lacunarity,
                    frequency,
                    roughness,
                    cells,
                    terraces,
                    erosion,
                    thermal,
                ] = numbers;
                GrownAt::Terrain(TerrainAt {
                    spacing,
                    height,
                    seed: whole(seed),
                    octaves: whole(octaves) as u32,
                    persistence,
                    lacunarity,
                    frequency,
                    roughness,
                    cells: whole(cells) as u32,
                    terraces: whole(terraces) as u32,
                    erosion: whole(erosion) as u32,
                    thermal: whole(thermal) as u32,
                })
            }
            _ => return None,
        })
    }

    /// Its texture as a pass reads it, each name read with `number` as [`SceneNode::grown_at`] reads them: none for a
    /// node without one.
    pub fn texture_at(&self, number: &dyn Fn(&Id) -> Option<f64>) -> Option<TextureAt> {
        let texture = self.texture.as_ref()?;
        let read = |value: Option<&CameraValue>, rule: Rule| -> Option<f64> {
            match value? {
                CameraValue::Number(given) => Some(*given),
                CameraValue::Named(name) => number(name).and_then(|held| rule.hold(held)),
            }
        };
        Some(TextureAt {
            // INTENTIONAL: whole and within 0 to u32::MAX by its rule.
            seed: read(texture.seed.as_ref(), TEXTURE_SEED).map(|seed| seed as u32),
            size: texture.size.unwrap_or(TEXTURE_SIDE),
            repeat: read(texture.repeat.as_ref(), REPEAT).unwrap_or(1.0),
        })
    }
}

/// Whether the grown fields of `node`, at `place`, keep their rules: each number given within its range
/// ([`SceneNode::grown_numbers`]), at most [`MAX_NODE_NAMES`] names, and each grown geometry's and texture's own
/// rules. Each fault is [`Code::BadContent`] at its place.
pub(crate) fn check_grown(node: &SceneNode, place: &str) -> Result<(), Failure> {
    for number in node.grown_numbers() {
        if let CameraValue::Number(given) = number.value {
            number
                .rule
                .check(&format!("{place}.{}", number.place), *given)?;
        }
    }
    let names = node.grown_names().len();
    if names > MAX_NODE_NAMES {
        return Err(bad(
            format!(
                "`{place}` names {names} values of the board's state in what it grows, and a node names at most \
                 {MAX_NODE_NAMES}"
            ),
            "name fewer of its numbers, or give the rest as numbers",
        ));
    }
    let at = format!("{place}.{}", node.geometry.key());
    match &node.geometry {
        NodeGeometry::Avatar(avatar) => check_avatar(avatar, &at)?,
        NodeGeometry::Plant(plant) => {
            check_text(&format!("{at}.source"), &plant.source)?;
            // A blank finalization is none, as Overlands writes a generator without one.
            if let Some(finalization) = &plant.finalization
                && finalization.len() > MAX_GROWN_TEXT
            {
                return Err(bad(
                    format!(
                        "`{at}.finalization` holds {} bytes, and a plant's finalization holds at most \
                         {MAX_GROWN_TEXT}",
                        finalization.len()
                    ),
                    "give the rules it applies after its steps, one a line, in at most 64 KiB",
                ));
            }
            check_params(&format!("{at}.define"), &plant.define)?;
            if plant.colors.len() > MAX_PLANT_COLORS {
                return Err(bad(
                    format!(
                        "`{at}.colors` gives {} colours, and a plant gives at most {MAX_PLANT_COLORS}",
                        plant.colors.len()
                    ),
                    "give a colour for each material the L-system names, the first for material 0",
                ));
            }
            for (index, color) in plant.colors.iter().enumerate() {
                if Color::parse(color).is_none() {
                    return Err(bad(
                        format!("`{at}.colors[{index}]` is `{color}`, which names no colour"),
                        "name a colour the canvas shades for its theme, such as `green`, or give #rrggbb",
                    ));
                }
            }
            if plant.props.len() > MAX_PLANT_PROPS {
                return Err(bad(
                    format!(
                        "`{at}.props` gives {} shapes, and a plant gives at most {MAX_PLANT_PROPS}",
                        plant.props.len()
                    ),
                    "give a shape for each prop number the L-system's `~` names; a number left out draws a leaf",
                ));
            }
        }
        NodeGeometry::Building(building) => {
            check_text(&format!("{at}.rules"), &building.rules)?;
            check_params(&format!("{at}.attr"), &building.attr)?;
            if let Some(start) = &building.start {
                check_param_name(&format!("{at}.start"), start)?;
            }
        }
        NodeGeometry::Terrain(terrain) => check_terrain(terrain, &at)?,
        _ => {}
    }
    if let Some(texture) = &node.texture {
        check_texture(texture, &format!("{place}.texture"))?;
    }
    Ok(())
}

/// Whether an avatar, at `at`, keeps its rules: exactly one of a seed and a record, an archetype only with a seed, a
/// record an object of at most [`MAX_GROWN_TEXT`] bytes, a face's name and a pose's of 1 to [`MAX_LABEL_BYTES`].
fn check_avatar(avatar: &AvatarGiven, at: &str) -> Result<(), Failure> {
    match (&avatar.seed, &avatar.record) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(bad(
                format!(
                    "`{at}` gives {}, and an avatar gives exactly one of `seed` and `record`",
                    if avatar.seed.is_some() {
                        "both `seed` and `record`"
                    } else {
                        "neither `seed` nor `record`"
                    }
                ),
                "give `seed`, a whole number its body is rolled from, or `record`, a symbios-avatar record",
            ));
        }
        (None, Some(record)) => {
            if avatar.archetype.is_some() {
                return Err(bad(
                    format!("`{at}` gives `archetype` with a `record`, whose own archetype counts"),
                    "leave `archetype` out of an avatar given by its record, or roll one from a `seed`",
                ));
            }
            if !record.is_object() {
                return Err(bad(
                    format!(
                        "`{at}.record` is no object, and a record is a symbios-avatar record's JSON object"
                    ),
                    "give the record as symbios-avatar writes it, an object",
                ));
            }
            check_json(&format!("{at}.record"), record)?;
        }
        (Some(_), None) => {}
    }
    if let Some(face) = &avatar.face {
        check_label(
            &format!("{at}.face"),
            face,
            "name one of symbios-avatar's expressions, such as `happy`",
        )?;
    }
    if let Some(pose) = &avatar.pose {
        check_label(
            &format!("{at}.pose.name"),
            &pose.name,
            "name one of the body's gestures, such as `Bow` for a person",
        )?;
    }
    Ok(())
}

/// Whether a terrain, at `at`, keeps its rules: a grid given or generated, not both; a given grid of 2 to
/// [`MAX_TERRAIN_SIDE`] rows of the same 2 to [`MAX_TERRAIN_SIDE`] numbers, each finite and at most
/// [`MAX_SCENE_NUMBER`] in magnitude, and no generator's field; a generated grid of 2 to [`MAX_TERRAIN_SIDE`] samples a
/// side and only its noise's own fields.
fn check_terrain(terrain: &TerrainGiven, at: &str) -> Result<(), Failure> {
    let generated = |terrain: &TerrainGiven| -> Vec<&'static str> {
        let mut given = Vec::new();
        for (field, value) in [
            ("noise", terrain.noise.is_some()),
            ("size", terrain.size.is_some()),
            ("height", terrain.height.is_some()),
        ] {
            if value {
                given.push(field);
            }
        }
        for (field, value) in [
            ("octaves", &terrain.octaves),
            ("persistence", &terrain.persistence),
            ("lacunarity", &terrain.lacunarity),
            ("frequency", &terrain.frequency),
            ("roughness", &terrain.roughness),
            ("cells", &terrain.cells),
            ("terraces", &terrain.terraces),
        ] {
            if value.is_some() {
                given.push(field);
            }
        }
        given
    };
    if let Some(rows) = &terrain.heights {
        if let Some(field) = generated(terrain).first() {
            return Err(bad(
                format!(
                    "`{at}` gives `heights` and `{field}`, which only a generated terrain takes"
                ),
                "give the heights of the grid, or a generator's fields, and not both",
            ));
        }
        let most = MAX_TERRAIN_SIDE as usize;
        let along = rows.first().map_or(0, Vec::len);
        if !(2..=most).contains(&rows.len()) || !(2..=most).contains(&along) {
            return Err(bad(
                format!(
                    "`{at}.heights` holds {} rows of {along}, and a terrain's grid is 2 to {most} samples each way",
                    rows.len()
                ),
                "give 2 to 513 rows of the same 2 to 513 heights",
            ));
        }
        for (index, row) in rows.iter().enumerate() {
            if row.len() != along {
                return Err(bad(
                    format!(
                        "`{at}.heights[{index}]` holds {} heights, and the first row {along}: each row holds as many",
                        row.len()
                    ),
                    "give every row of the grid the same number of heights",
                ));
            }
            if let Some(height) = row
                .iter()
                .find(|height| !height.is_finite() || height.abs() > MAX_SCENE_NUMBER)
            {
                return Err(bad(
                    format!(
                        "`{at}.heights[{index}]` holds {height}, and a scene's numbers are at most 1,000,000 in \
                         magnitude"
                    ),
                    "give each height in metres",
                ));
            }
        }
        return Ok(());
    }
    if let Some(size) = terrain.size
        && !(2..=MAX_TERRAIN_SIDE).contains(&size)
    {
        return Err(bad(
            format!(
                "`{at}.size` is {size}, and a terrain is 2 to {MAX_TERRAIN_SIDE} samples a side"
            ),
            "give the samples along each side of the grid, or leave `size` out for 129",
        ));
    }
    let noise = terrain.noise.unwrap_or_default();
    let others = [
        "octaves",
        "persistence",
        "lacunarity",
        "frequency",
        "roughness",
        "cells",
        "terraces",
    ];
    if let Some(field) = generated(terrain)
        .into_iter()
        .find(|field| others.contains(field) && !noise.takes().contains(field))
    {
        return Err(bad(
            format!(
                "`{at}.{field}` is given, and {} noise takes no `{field}`",
                noise.name()
            ),
            format!(
                "give {} noise {}, or name the noise whose field it is in `noise`",
                noise.name(),
                noise.takes().join(", ")
            ),
        ));
    }
    Ok(())
}

/// Whether a texture, at `at`, keeps its rules: its config an object with a `$type` and at most [`MAX_GROWN_TEXT`]
/// bytes, and its side [`MIN_TEXTURE_SIDE`] to [`MAX_TEXTURE_SIDE`] pixels.
fn check_texture(texture: &TextureGiven, at: &str) -> Result<(), Failure> {
    if !texture.config.get("$type").is_some_and(Value::is_string) {
        return Err(bad(
            format!(
                "`{at}.config` gives no `$type`, and a texture's config names its generator in `$type`"
            ),
            "give the config as symbios-texture writes it, such as {\"$type\": \"Brick\", \"seed\": 7}",
        ));
    }
    check_json(&format!("{at}.config"), &texture.config)?;
    if let Some(size) = texture.size
        && !(MIN_TEXTURE_SIDE..=MAX_TEXTURE_SIDE).contains(&size)
    {
        return Err(bad(
            format!(
                "`{at}.size` is {size}, and a texture's side is {MIN_TEXTURE_SIDE} to {MAX_TEXTURE_SIDE} pixels"
            ),
            "give the texture's side in pixels, or leave `size` out for 512",
        ));
    }
    Ok(())
}

/// Whether a grown node's text, at `place`, holds 1 to [`MAX_GROWN_TEXT`] bytes.
fn check_text(place: &str, text: &str) -> Result<(), Failure> {
    if text.trim().is_empty() || text.len() > MAX_GROWN_TEXT {
        return Err(bad(
            format!(
                "`{place}` holds {} bytes, and a grown node's text holds 1 to {MAX_GROWN_TEXT}",
                text.len()
            ),
            "give the grammar's text, one statement a line, in at most 64 KiB",
        ));
    }
    Ok(())
}

/// Whether a JSON value of a grown node, at `place`, takes at most [`MAX_GROWN_TEXT`] bytes as JSON writes it.
fn check_json(place: &str, value: &Value) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(value).map_or(usize::MAX, |written| written.len());
    if bytes > MAX_GROWN_TEXT {
        return Err(Failure::new(
            Code::TooLarge,
            format!("`{place}` takes {bytes} bytes as JSON, and it takes at most {MAX_GROWN_TEXT}"),
            "give a smaller one",
        ));
    }
    Ok(())
}

/// Whether a grown node's `define` or `attr`, at `place`, gives at most [`MAX_GROWN_PARAMS`] entries, each named
/// as [`check_param_name`] says, and each number finite.
fn check_params(place: &str, params: &BTreeMap<String, CameraValue>) -> Result<(), Failure> {
    if params.len() > MAX_GROWN_PARAMS {
        return Err(bad(
            format!(
                "`{place}` gives {} entries, and it gives at most {MAX_GROWN_PARAMS}",
                params.len()
            ),
            "set fewer of the grammar's numbers, and leave the rest as the grammar gives them",
        ));
    }
    for name in params.keys() {
        check_param_name(&format!("{place}.{name}"), name)?;
    }
    Ok(())
}

/// Whether the name of a `define`, an `attr` or a rule, at `place`, is 1 to [`MAX_PARAM_NAME`] bytes, a letter or `_`
/// first, then letters, digits and `_`.
fn check_param_name(place: &str, name: &str) -> Result<(), Failure> {
    let mut chars = name.chars();
    let first = chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_');
    if first
        && name.len() <= MAX_PARAM_NAME
        && chars.all(|next| next.is_ascii_alphanumeric() || next == '_')
    {
        return Ok(());
    }
    Err(bad(
        format!(
            "`{place}` names `{name}`, and a grammar's name is a letter or `_` and then letters, digits and `_`"
        ),
        "name it as the grammar does, such as `Floors` or `angle`, in at most 64 bytes",
    ))
}

/// Whether a name of a grown node, at `place`, holds 1 to [`MAX_LABEL_BYTES`] bytes.
fn check_label(place: &str, name: &str, hint: &str) -> Result<(), Failure> {
    if name.is_empty() || name.len() > MAX_LABEL_BYTES {
        return Err(bad(
            format!(
                "`{place}` holds {} bytes, and a name holds 1 to {MAX_LABEL_BYTES}",
                name.len()
            ),
            hint,
        ));
    }
    Ok(())
}

/// A failure of a grown node's content.
fn bad(message: impl Into<String>, hint: impl Into<String>) -> Failure {
    Failure::new(Code::BadContent, message, hint)
}
