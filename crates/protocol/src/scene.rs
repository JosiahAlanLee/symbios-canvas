//! 3D views (canvas #22): a `scene` item is a scene of nodes, seen through an orbit camera, drawn in a panel of its
//! own.
//!
//! - A scene is `{"kind": "scene", "nodes": [...], "camera": {...}, "size": [w, h], "background": "#1e1e1e",
//!   "ground": {...}, "ambient": 1, "tonemapping": true, "orbit": true}` ([`Scene`]), held as it is put, its models
//!   named by their hashes. Units are metres, y up, right-handed, as glTF's.
//! - A node is exactly one of a model, a GLB or a glTF the canvas's store holds, by its hash; a solid,
//!   `box`, `sphere`, `cylinder`, `cone` or `plane`, with its colour and surface; a `light`, `sun`, `point` or `spot`;
//!   or a `group` of nodes ([`NodeGeometry`]). Each is placed by its `move`, `turn` and `scale`, inside the groups
//!   that hold it, and may give an `id`, unique in its item ([`SceneNode`]).
//! - A scene with no light node is lit by the neutral sun; any light node takes its place. The ambient light and the
//!   ground stay until the scene sets them to 0 or `false` ([`Ground`]).
//! - The camera orbits a target ([`SceneCamera`]): its `yaw` and `pitch` in degrees, its `distance` from the target and
//!   its vertical `fov`. What it leaves out frames the scene's bounds, those of its models and solids
//!   ([`Scene::pose`]). Each of `yaw`, `pitch`, `distance` and each element of `target` is a number, where the camera
//!   starts, or the name of a number of the board's state, which it follows both ways, as a slider follows its
//!   `value` ([`CameraValue`]): the person's orbit, pan and zoom set it, so two views that name the same values turn
//!   together ([`Pose::orbited`], [`Pose::panned`], [`Pose::zoomed`]). `orbit: false` keeps the person's hand off it.
//! - A model is read as it is put ([`read_model`]), with serde_json alone: a GLB's header and chunks or a glTF's JSON,
//!   the extensions it requires among those the loader reads ([`MODEL_EXTENSIONS`]), its buffers and images inside it,
//!   in `data:` URIs or in files of the store it names by their store names ([`ModelFile`]), read through a lookup its
//!   caller gives, each image a PNG or a JPEG of a size its header says, its buffer views and accessors inside
//!   their buffers, and its sizes, numbers and nesting within their caps; and its facts, its triangles, its entities,
//!   its images' pixels and its bounds through the node transforms of the scene the canvas shows ([`ModelFacts`]).
//! - A scene moves (canvas #56): each of a node's `move`, `turn` and `scale` components, and a light's `strength`, may
//!   name a number of the board's state, as the camera's fields do ([`SceneNode::follows`]); a track moves a node by
//!   its id, and the camera's fields as the item's own properties ([`crate::track`]); a model node plays one of its
//!   model's animations on a clock ([`NodeAnimation`]); and a click on a node runs its `do`, and a drag moves a node
//!   marked `drag`, writing its `move` ([`node_round`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use base64::Engine as _;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use crate::draw::MAX_GROUP_DEPTH;
use crate::grown::{
    AvatarGiven, BuildingGiven, MAX_SCENE_GROWN, MAX_SCENE_TEXTURES, PlantGiven, TerrainGiven,
    TextureGiven,
};
use crate::span::Color;
use crate::{
    Action, Code, ContentHash, Failure, Id, ImageFormat, MAX_CONTENT_BYTES, MAX_IMAGE_PIXELS,
    MAX_IMAGE_SIDE, MAX_LABEL_BYTES, MAX_PARTED_BYTES, Shows, StateType,
};

/// The most nodes a scene holds, its groups and what they hold counted.
pub const MAX_SCENE_NODES: usize = 1000;

/// The most distinct models a scene shows.
pub const MAX_SCENE_MODELS: usize = 64;

/// The most suns a scene holds: the most directional lights the renderer lights one view with, Bevy's
/// `MAX_DIRECTIONAL_LIGHTS`. Bevy warns once when a frame holds more, all its views together, as a board of many
/// scenes does: harmless, as each view takes its own suns by its render layer, and the shadow cascades are sized to
/// the most one view needs (bevy_pbr 0.20.1, `render/light.rs` 1441-1475 and 1760-1840).
pub const MAX_SCENE_SUNS: usize = 10;

/// The most point and spot lights a scene holds together.
pub const MAX_SCENE_LAMPS: usize = 64;

/// The most scenes a board holds: each is a view of its own, rendered into an image of its own.
pub const MAX_BOARD_SCENES: usize = 16;

/// The most triangles a model holds: every mesh of its file together, as the loader loads them all, and its scene's
/// nodes, each node's mesh counted as often as nodes show it.
pub const MAX_MODEL_TRIANGLES: u64 = 2_000_000;

/// The most elements an accessor of a model holds: the indices of a model of [`MAX_MODEL_TRIANGLES`] drawn as a list
/// of triangles, three each. The loader makes room for as many elements as an accessor says it holds, a sparse one's
/// too, of which the file need hold none, so a count past what any model draws is refused before it is loaded.
pub const MAX_ACCESSOR_COUNT: u64 = 3 * MAX_MODEL_TRIANGLES;

/// The most bytes a model's accessors take as the loader reads them, each component counted as four bytes, the widest
/// the loader makes one: each accessor once, and again for each primitive that reads it, as the loader reads it anew
/// for each; with the bytes of the files it names ([`ModelFile`]), each as often as the model names it, which the
/// loader reads beside them; with its morph targets' bytes, which the loader copies into one list a primitive, 48 a
/// vertex a target ([`MAX_MODEL_MORPH`]); with its animations' keyframes, each channel's times and values read anew;
/// and with the path of names the loader builds to each node of its scenes, which it builds for an animation to find
/// the node by, 32 bytes a name beside its text, every name of the path held again for each node; and with a GLB's
/// binary chunk, which the loader holds beside what it reads from it, as it holds a file. 1 GiB is four times the
/// largest model file, [`MAX_PARTED_BYTES`] (owner, canvas #60): an honest model's accessors take in memory about what
/// they take in its file, and up to twice that once widened to four bytes a component and read again for each
/// primitive, so that a model of the largest file that is mostly geometry keeps within it with its chunk or its files
/// beside; while a model that claims elements its file does not hold, or nests long names deep, makes the canvas
/// allocate no more than this.
pub const MAX_MODEL_DECODED: u64 = 1024 * 1024 * 1024;

/// The most entities a model's scene spawns: one for each node, one for each primitive of a node's mesh, and one for
/// each light a node names, as the canvas's loader spawns a model's lights and takes them off a node that does not
/// load them. An exported building, machine or character spawns a few thousand.
pub const MAX_MODEL_ENTITIES: u64 = 10_000;

/// The most entities a scene's models spawn together, each model's counted for each node that shows it: each is an
/// entity of the canvas's world, which Bevy's transform propagation and visibility visit as its stage renders, so 1,000
/// nodes of the largest model cannot spawn ten million.
pub const MAX_SCENE_ENTITIES: u64 = 100_000;

/// The most levels a model's nodes nest: the loader spawns them, and Bevy propagates their transforms, one call
/// deeper per level, on threads of a fixed stack that a deeper chain could overflow. An exported character's skeleton
/// nests some 20 to 40 deep.
pub const MAX_MODEL_DEPTH: usize = 64;

/// The largest magnitude of a number a model's node transforms and positions give, and of a corner of what its scene
/// shows: ten thousand kilometres in metres. A 32-bit float, as the GPU holds a position, holds every whole number only
/// up to 2^24, about 1.7e7, so a model that reaches further draws no finer than a unit there; and every number held
/// of a scene stays finite, its own numbers held to [`MAX_SCENE_NUMBER`].
pub const MAX_MODEL_NUMBER: f64 = 10_000_000.0;

/// The largest magnitude a number of a scene may have.
pub const MAX_SCENE_NUMBER: f64 = 1_000_000.0;

/// The least magnitude of the scale a node of a scene ends up with on each axis, its own times its groups': the
/// renderer takes a light's direction from its placed axes, which a zero scale makes no direction at all, and Bevy
/// panics on it. Negative scales mirror and stay allowed.
pub const MIN_SCENE_SCALE: f64 = 1e-6;

/// The greatest magnitude of the scale a node of a scene ends up with on each axis, its own times its groups': seven
/// groups of the greatest scale each would put a box past what a 32-bit float holds, where the GPU and the shadows'
/// cascades reckon.
pub const MAX_SCENE_SCALE: f64 = 1e6;

/// The most triangles a scene's nodes draw a frame, each model's triangles counted for each node that shows it: five
/// models of the largest, or a thousand nodes of a model of ten thousand triangles. Each is drawn again for a sun's
/// shadow.
pub const MAX_SCENE_TRIANGLES: u64 = 10_000_000;

/// The most point and spot lights of a scene that cast shadows: each takes a layer of 2048 by 2048 depths, or a cube of
/// six of 1024 by 1024, in one texture the renderer sizes for the lights of every view it draws in a frame.
pub const MAX_SCENE_SHADOWED_LAMPS: usize = 4;

/// The most point and spot lights that cast shadows on a board, all its scenes together, as its scenes may all render
/// in one frame: eight layers of 16 MiB, or eight cubes of 24 MiB, at most.
pub const MAX_BOARD_SHADOWED_LAMPS: usize = 8;

/// The most triangles a board's scenes draw together, each as [`MAX_SCENE_TRIANGLES`] counts them.
pub const MAX_BOARD_TRIANGLES: u64 = 20_000_000;

/// The most bytes the models of a board's scenes take as the loader reads them together, each distinct model once,
/// each as [`ModelFacts::decoded`] counts them: two models of the largest ([`MAX_MODEL_DECODED`], owner, canvas #60).
/// The canvas holds each model once, however many nodes show it.
pub const MAX_BOARD_DECODED: u64 = 2 * 1024 * 1024 * 1024;

/// The most pixels the images of a board's models hold together, each distinct model once: 400 MB as the GPU holds
/// them, four bytes a pixel, before their mipmaps.
pub const MAX_BOARD_PIXELS: u64 = 100_000_000;

/// The most scenes a model file holds: the loader builds a world of every scene of the file, whichever the canvas
/// shows. An exported file holds one, or a few.
pub const MAX_MODEL_SCENES: u64 = 16;

/// The most meshes a model file holds: the loader makes an asset of each, shown or not.
pub const MAX_MODEL_MESHES: u64 = 10_000;

/// The most primitives a model file's meshes hold together: the loader makes a mesh asset of each, and a node that
/// shows a mesh spawns an entity of each, as [`MAX_MODEL_ENTITIES`] counts them.
pub const MAX_MODEL_PRIMITIVES: u64 = 10_000;

/// The most materials a model file holds: the loader makes an asset of each, and the renderer uploads each.
pub const MAX_MODEL_MATERIALS: u64 = 1_000;

/// The most accessors, and the most buffer views, a model file holds: a 16 MiB file of honest data holds a few
/// hundred, while each is an allocation as the file is read.
pub const MAX_MODEL_ACCESSORS: u64 = 65_536;

/// The most elements of each of a model file's other lists the loader reads: `buffers`, `images`, `textures`,
/// `samplers`, `skins`, `cameras` and `animations`; and the lights of its `KHR_lights_punctual`.
pub const MAX_MODEL_LIST: u64 = 1_024;

/// The most channels a model file's animations hold together, and the most samplers: the loader reads each channel's
/// keyframes anew, its times and its values, into a curve of its own, an allocation each, as it reads an accessor.
/// A character's skeleton of a hundred bones, each turned, moved and scaled, takes 300 channels an animation.
pub const MAX_MODEL_CHANNELS: u64 = 65_536;

/// The most morph targets a primitive of a model holds, and the most `weights` a mesh gives: Bevy's
/// `MAX_MORPH_WEIGHTS`, past which the loader fails to load a node that shows the mesh (bevy_mesh 0.20.1, `morph.rs`).
pub const MAX_MORPH_TARGETS: u64 = 256;

/// The most vertices a primitive with morph targets holds: where the GPU takes no storage buffer, Bevy holds its
/// targets in a texture of 2,048 by 2,048 floats a target, nine a vertex, and draws none past it (bevy_render 0.20.1,
/// `mesh/morph.rs`).
pub const MAX_MORPH_VERTICES: u64 = 2048 * 2048 / 9;

/// The most bytes a model's morph targets take as the loader reads them, each target 48 bytes a vertex, its position,
/// normal and tangent padded as the GPU reads them: a cap on the memory one model's targets take, in the loader's
/// mesh and again on the GPU. A face of 50 targets and 20,000 vertices takes 48 MB. It does not bound a binding on
/// the GPU: Bevy keeps the targets of every mesh of the app in its mesh allocator's slabs, which models, boards and
/// pictures share, each slab up to 512 MiB, and binds a slab whole (bevy_render 0.20.1, `mesh/allocator.rs` and
/// `slab_allocator.rs`; bevy_pbr 0.20.1, `render/mesh_bindings.rs`); and it opens the device with the adapter's own
/// limits, by its default settings (`renderer/mod.rs`), on a desktop GPU far past 128 MiB a binding.
pub const MAX_MODEL_MORPH: u64 = 128 * 1024 * 1024;

/// The bytes a morph target takes for each vertex as the loader holds it, Bevy's `MorphAttributes`.
const MORPH_BYTES: u64 = 48;

/// The bytes the loader's name of a node takes beside its text, Bevy's `Name`: its hash and the text's pointer, length
/// and capacity.
const NAME_BYTES: u64 = 32;

/// Each list of a model's JSON that is counted before it is read, with its cap: counted without holding its elements,
/// so that a file of a million empty nodes is refused before a million nodes are allocated. The lists inside their
/// elements, the primitives of the meshes, the children of the nodes, the nodes of the scenes and the channels and
/// samplers of the animations, are counted together with them ([`count_lists`]).
const MODEL_LISTS: [(&str, u64); 13] = [
    ("nodes", MAX_MODEL_ENTITIES),
    ("scenes", MAX_MODEL_SCENES),
    ("meshes", MAX_MODEL_MESHES),
    ("materials", MAX_MODEL_MATERIALS),
    ("accessors", MAX_MODEL_ACCESSORS),
    ("bufferViews", MAX_MODEL_ACCESSORS),
    ("buffers", MAX_MODEL_LIST),
    ("images", MAX_MODEL_LIST),
    ("textures", MAX_MODEL_LIST),
    ("samplers", MAX_MODEL_LIST),
    ("skins", MAX_MODEL_LIST),
    ("cameras", MAX_MODEL_LIST),
    ("animations", MAX_MODEL_LIST),
];

/// The extensions a model may require in its `extensionsRequired`: those the canvas's loader, bevy_gltf 0.20.1, lets a
/// file require. It reads a file with the gltf crate 1.4.1, which refuses a file that requires an extension its
/// features do not turn on (gltf-json's `ENABLED_EXTENSIONS`), and bevy_gltf turns on these six. It turns on
/// `KHR_materials_specular` and `KHR_materials_volume` too, which it reads where a file uses them, but gltf-json
/// lists neither as one a file may require. An extension a file uses without requiring it is the loader's to read or
/// pass over.
pub const MODEL_EXTENSIONS: [&str; 6] = [
    "KHR_lights_punctual",
    "KHR_materials_emissive_strength",
    "KHR_materials_ior",
    "KHR_materials_transmission",
    "KHR_materials_unlit",
    "KHR_texture_transform",
];

/// The media types the loader reads a model's image as, which an image's `mimeType`, or its `data:` URI's type, names:
/// PNG and JPEG, as the canvas builds its loader with those two decoders alone.
const IMAGE_TYPES: [(&str, ImageFormat); 2] = [
    ("image/png", ImageFormat::Png),
    ("image/jpeg", ImageFormat::Jpeg),
];

/// The media types the loader reads a buffer's `data:` URI as.
const BUFFER_TYPES: [&str; 2] = ["application/octet-stream", "application/gltf-buffer"];

/// The size a scene is drawn at when it gives none, `[w, h]` in points.
pub const SCENE_SIZE: [f64; 2] = [640.0, 400.0];

/// The camera's vertical field of view when it gives none, in degrees.
pub const SCENE_FOV: f64 = 45.0;

/// The camera's yaw when it gives none and frames the scene, in degrees.
pub const SCENE_YAW: f64 = 30.0;

/// The camera's pitch when it gives none and frames the scene, in degrees.
pub const SCENE_PITCH: f64 = 20.0;

/// The highest and lowest pitch of the camera, in degrees: it never looks straight down or up.
pub const MAX_PITCH: f64 = 89.0;

/// The least distance of the camera from its target: the person's zoom stops there, and a named distance below it is
/// drawn from there.
pub const MIN_DISTANCE: f64 = 0.001;

/// The narrowest and widest vertical field of view, in degrees.
pub const FOV_RANGE: [f64; 2] = [10.0, 120.0];

/// The yaw the neutral sun shines from, in degrees, as a camera's yaw is counted; and a sun that gives no `aim`.
/// It stands 60 degrees from the camera's own yaw when it frames a scene ([`SCENE_YAW`]), so that in a view nobody
/// turned the shadows fall beside what casts them, not behind it (the owner, at the window, 2026-12-13).
pub const SUN_YAW: f64 = -30.0;

/// How high the neutral sun stands, in degrees above the horizontal; and a sun that gives no `aim`.
pub const SUN_ELEVATION: f64 = 50.0;

/// How far a point or a spot light reaches when it gives no `range`, in metres: past it, it lights nothing.
pub const LAMP_RANGE: f64 = 20.0;

/// The angle from a spot light's axis to the edge of its cone when it gives no `angle`, in degrees.
pub const SPOT_ANGLE: f64 = 30.0;

/// How many times the radius of the scene's bounds the ground's radius is when it gives none.
pub const GROUND_REACH: f64 = 4.0;

/// The geometry keys of a node, in the order the protocol lists them: a model, the solids, a light, a group, and what
/// the Symbios family grows (M6, [`crate::grown`]).
pub const NODE_GEOMETRIES: [&str; 12] = [
    "model", "box", "sphere", "cylinder", "cone", "plane", "light", "group", "avatar", "plant",
    "building", "terrain",
];

/// Every field a node reads, its geometry keys first, as a message lists them.
pub const NODE_FIELDS: [&str; 30] = [
    "model",
    "box",
    "sphere",
    "cylinder",
    "cone",
    "plane",
    "light",
    "group",
    "avatar",
    "plant",
    "building",
    "terrain",
    "id",
    "move",
    "turn",
    "scale",
    "color",
    "roughness",
    "metallic",
    "unlit",
    "strength",
    "range",
    "angle",
    "aim",
    "shadows",
    "lights",
    "do",
    "drag",
    "animation",
    "texture",
];

/// A 3D view: its nodes, its camera, its size, its background, its ground, its ambient light, its tonemapping and
/// whether the person turns its camera.
///
/// ```json
/// {"kind": "scene", "size": [640, 400],
///  "nodes": [{"id": "chair", "model": "0e7d91c4b2f35a6819e2d3c4b5a69788", "move": [0, 0, 0], "turn": 30},
///            {"id": "plinth", "box": [1.2, 0.1, 1.2], "move": [0, -0.05, 0], "color": "gray"}],
///  "camera": {"yaw": 30, "pitch": 20, "distance": 4, "target": [0, 0.5, 0], "fov": 45},
///  "background": "#1e1e1e", "ground": {"color": "#303030"}, "ambient": 1, "tonemapping": true, "orbit": true}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Its nodes, 1 to [`MAX_SCENE_NODES`], groups and what they hold counted.
    pub nodes: Vec<SceneNode>,
    /// Its camera; none frames the scene's bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<SceneCamera>,
    /// The size it is drawn at, `[w, h]` in points, held to 2,048 a side and narrowed to the board, keeping its
    /// shape; [`SCENE_SIZE`] when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 2]>,
    /// The colour behind it ([`Color`]): a name the canvas shades for its theme, or `#rrggbb`; the theme's faint
    /// background when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// The ground under it: `false` for none, or a disc of the colour, at the height and of the radius it gives
    /// ([`Ground`]); the neutral disc when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<Ground>,
    /// The ambient light, a factor of the neutral one, at least 0: 0 for none, 1 when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient: Option<f64>,
    /// Whether its colours are tonemapped, as Bevy draws light by default, which keeps bright light from clipping and
    /// draws a colour a few steps off what it gives; `false` draws each colour exactly as given, for diagrams. True
    /// when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tonemapping: Option<bool>,
    /// Whether the person turns its camera, by hand or by keys: `false` keeps the person's hand off it. True when not
    /// given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbit: Option<bool>,
}

/// A scene's ground: none, or a disc under its bounds that receives shadows and casts none.
#[derive(Debug, Clone, PartialEq)]
pub enum Ground {
    /// No ground: `false`.
    None,
    /// A disc, each of its fields optional: `{"color": "#303030", "y": 0, "radius": 10}`.
    Disc(GroundDisc),
}

/// The ground's disc, each field optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroundDisc {
    /// Its colour ([`Color`]); a quiet grey when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The height it lies at; the lowest y of the scene's bounds when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Its radius, above 0, round the centre of the scene's bounds; [`GROUND_REACH`] times their radius when not
    /// given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<f64>,
}

impl Serialize for Ground {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::None => serializer.serialize_bool(false),
            Self::Disc(disc) => disc.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Ground {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl<'de> Visitor<'de> for Read {
            type Value = Ground;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a scene's ground: false for none, or {\"color\", \"y\", \"radius\"}")
            }

            fn visit_bool<E: de::Error>(self, shown: bool) -> Result<Ground, E> {
                if shown {
                    return Err(E::custom(
                        "a scene's ground is false for none, or {\"color\", \"y\", \"radius\"}; leave it out for \
                         the neutral one",
                    ));
                }
                Ok(Ground::None)
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Ground, A::Error> {
                GroundDisc::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(Ground::Disc)
            }
        }

        deserializer.deserialize_any(Read)
    }
}

/// A light node's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    /// A light from far away, as the sun's: its rays all one way, its strength the same everywhere.
    Sun,
    /// A light from a point, every way, fading with the square of the distance.
    Point,
    /// A light from a point in a cone, fading with the square of the distance.
    Spot,
}

impl LightKind {
    /// Its name, as `light` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Sun => "sun",
            Self::Point => "point",
            Self::Spot => "spot",
        }
    }
}

/// A model node's `lights`: whether the model's own lights load, the `KHR_lights_punctual` lights of the glTF scene
/// it shows, and whether they cast shadows. They are counted with the scene's own lights, against its caps and its
/// board's ([`Scene::check_models`], [`board_costs_past`]), and a scene whose model's lights load and hold one is not
/// lit by the neutral sun ([`Scene::neutral_sun`]). The canvas spawns them as Bevy's glTF loader converts them, their
/// intensities as the file gives them and their range 20 m where it gives none. A model's cameras never load.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelLights {
    /// `true`, its lights load, casting no shadows; `false`, none load, as when `lights` is not given.
    Load(bool),
    /// `{"shadows": true}`: its lights load, casting shadows as `shadows` says, none when it is not given.
    With(ModelLightsWith),
}

/// The fields of a model node's `lights` given as an object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelLightsWith {
    /// Whether the model's lights cast shadows; false when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<bool>,
}

impl ModelLights {
    /// Whether they load and, if they do, whether they cast shadows.
    pub fn shadows(&self) -> Option<bool> {
        match self {
            Self::Load(false) => None,
            Self::Load(true) => Some(false),
            Self::With(with) => Some(with.shadows.unwrap_or(false)),
        }
    }
}

impl Serialize for ModelLights {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Load(load) => serializer.serialize_bool(*load),
            Self::With(with) => with.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ModelLights {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl<'de> Visitor<'de> for Read {
            type Value = ModelLights;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a model's lights: true or false, or {\"shadows\": true}")
            }

            fn visit_bool<E: de::Error>(self, load: bool) -> Result<ModelLights, E> {
                Ok(ModelLights::Load(load))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<ModelLights, A::Error> {
                ModelLightsWith::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(ModelLights::With)
            }
        }

        deserializer.deserialize_any(Read)
    }
}

/// What a node is, by its one geometry key, with that key's numbers.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeGeometry {
    /// `model`: the hash of a GLB, or of a glTF, that the canvas's store holds, its files there too ([`ModelFile`]).
    Model(ContentHash),
    /// `box`: `[w, h, d]`, along x, y and z, centred on the node's origin.
    Box([f64; 3]),
    /// `sphere`: its radius, centred on the node's origin.
    Sphere(f64),
    /// `cylinder`: `[r, h]`, its radius and its height along y, centred on the node's origin.
    Cylinder([f64; 2]),
    /// `cone`: `[r, h]`, the radius of its base and its height along y, its tip up, centred on the node's origin.
    Cone([f64; 2]),
    /// `plane`: `[w, d]`, along x and z, facing up, through the node's origin.
    Plane([f64; 2]),
    /// `light`: a sun, a point or a spot light.
    Light(LightKind),
    /// `group`: nodes placed by the group's `move`, `turn` and `scale`, inside it.
    Group(Vec<SceneNode>),
    /// `avatar`: a body rolled from a seed, or a symbios-avatar record (canvas #27), standing on the node's origin.
    Avatar(Box<AvatarGiven>),
    /// `plant`: an L-system grown and drawn by a 3D turtle (canvas #28), from the node's origin up.
    Plant(Box<PlantGiven>),
    /// `building`: a CGA shape grammar derived on a lot centred on the node's origin (canvas #28).
    Building(Box<BuildingGiven>),
    /// `terrain`: a grid of heights, given or generated, centred on the node's origin (canvas #29).
    Terrain(Box<TerrainGiven>),
}

impl NodeGeometry {
    /// Its key, as a node carries it.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Model(_) => "model",
            Self::Box(_) => "box",
            Self::Sphere(_) => "sphere",
            Self::Cylinder(_) => "cylinder",
            Self::Cone(_) => "cone",
            Self::Plane(_) => "plane",
            Self::Light(_) => "light",
            Self::Group(_) => "group",
            Self::Avatar(_) => "avatar",
            Self::Plant(_) => "plant",
            Self::Building(_) => "building",
            Self::Terrain(_) => "terrain",
        }
    }

    /// Whether the canvas grows it with a Symbios engine: an avatar, a plant, a building or a terrain (M6).
    pub fn is_grown(&self) -> bool {
        matches!(
            self,
            Self::Avatar(_) | Self::Plant(_) | Self::Building(_) | Self::Terrain(_)
        )
    }

    /// Whether it is a solid: a box, a sphere, a cylinder, a cone or a plane.
    pub fn is_solid(&self) -> bool {
        matches!(
            self,
            Self::Box(_) | Self::Sphere(_) | Self::Cylinder(_) | Self::Cone(_) | Self::Plane(_)
        )
    }

    /// What it is called in a message: the kind of light for a light, its key for anything else.
    fn called(&self) -> &'static str {
        match self {
            Self::Light(LightKind::Sun) => "sun",
            Self::Light(LightKind::Point) => "point light",
            Self::Light(LightKind::Spot) => "spot light",
            other => other.key(),
        }
    }

    /// The fields beside the ones every node takes that it takes.
    fn takes(&self) -> &'static [&'static str] {
        match self {
            Self::Model(_) => &["lights", "do", "drag", "animation"],
            Self::Group(_) => &["do", "drag"],
            Self::Box(_)
            | Self::Sphere(_)
            | Self::Cylinder(_)
            | Self::Cone(_)
            | Self::Plane(_)
            | Self::Plant(_)
            | Self::Building(_)
            | Self::Terrain(_) => &[
                "color",
                "roughness",
                "metallic",
                "unlit",
                "do",
                "drag",
                "texture",
            ],
            Self::Avatar(_) => &["do", "drag", "animation"],
            Self::Light(LightKind::Sun) => &["color", "strength", "aim", "shadows"],
            Self::Light(LightKind::Point) => &["color", "strength", "range", "shadows"],
            Self::Light(LightKind::Spot) => {
                &["color", "strength", "range", "angle", "aim", "shadows"]
            }
        }
    }
}

/// A node of a scene: its geometry ([`NodeGeometry`]), the fields its geometry takes, and those every node takes,
/// `id`, `move`, `turn` and `scale`, each optional.
///
/// ```json
/// {"id": "chair", "model": "0e7d91c4b2f35a6819e2d3c4b5a69788", "move": [0, 0, 0], "turn": 30}
/// {"box": [1.2, 0.1, 1.2], "move": [0, -0.05, 0], "color": "gray", "roughness": 0.8}
/// {"group": [{"light": "spot", "move": [2, 3, 2], "aim": [0, 0.5, 0], "strength": 2}], "turn": 45}
/// {"id": "crate", "box": [1, 1, 1], "move": ["x", 0.5, "z"], "turn": "spin", "drag": true, "do": [{"send": "crate"}]}
/// ```
///
/// Each component of its `move`, `turn` and `scale`, and a light's `strength`, is a number or the name of a number of
/// the board's state, which it follows (canvas #56, [`SceneNode::follows`]). A model, a solid or a group may give `do`,
/// the actions a click on it runs, and `drag`, whether a drag moves it; a model `animation`, one of its model's
/// animations played on a clock ([`NodeAnimation`]). A field its geometry does not take, such as `range` on a box,
/// reads, and is [`Code::BadContent`] at its place ([`Scene::check`]).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneNode {
    /// What it is.
    pub geometry: NodeGeometry,
    /// Its id, unique in its item, its groups' nodes included.
    pub id: Option<Id>,
    /// Where it stands, `[x, y, z]`, in its parent's units: `move` on the wire; the origin when not given. Each a
    /// number, or the name of a number of the board's state.
    pub at: Option<[CameraValue; 3]>,
    /// How it is turned, in degrees: a number about y, or `[x, y, z]` applied about the parent's x, then y, then z.
    pub turn: Option<Triple>,
    /// How it is scaled: a number for all three axes, or `[sx, sy, sz]`.
    pub scale: Option<Triple>,
    /// A solid's or a light's colour ([`Color`]): a name the canvas shades for its theme, or `#rrggbb`; a solid's is a
    /// light grey and a light's white when not given.
    pub color: Option<String>,
    /// A solid's roughness, 0, a mirror, to 1, matte, as PBR's: 0.5 when not given.
    pub roughness: Option<f64>,
    /// A solid's metalness, 0 to 1, as PBR's: 0 when not given.
    pub metallic: Option<f64>,
    /// Whether a solid is drawn in its colour as it is, unlit and unshaded: for diagrams. False when not given.
    pub unlit: Option<bool>,
    /// A light's strength, a factor of the neutral light of its kind, at least 0: 1 when not given. A number, or the
    /// name of a number of the board's state.
    pub strength: Option<CameraValue>,
    /// How far a point or a spot light reaches, in metres, above 0: [`LAMP_RANGE`] when not given.
    pub range: Option<f64>,
    /// The angle from a spot light's axis to the edge of its cone, in degrees, above 0 to 90: [`SPOT_ANGLE`] when not
    /// given.
    pub angle: Option<f64>,
    /// The point a sun or a spot light shines at, `[x, y, z]`, in its parent's units, from where it stands, in place
    /// of its `turn`. A sun without it shines from where the neutral sun does, a spot light straight down, each turned
    /// by its `turn`.
    pub aim: Option<[f64; 3]>,
    /// Whether a light casts shadows: true for a sun, false for a point or a spot light when not given.
    pub shadows: Option<bool>,
    /// Whether a model's own lights load, its `KHR_lights_punctual` lights, and whether they cast shadows
    /// ([`ModelLights`]): none load when not given.
    pub lights: Option<ModelLights>,
    /// What a click on it runs, `do` on the wire (canvas #56): in place of its item's `do`, with the point the click
    /// picked, as the innermost node round the surface hit that gives one. Empty when not given.
    pub actions: Vec<Action>,
    /// Whether a drag on it moves it, writing its `move`, three names of the board's state (canvas #56); false when not
    /// given.
    pub drag: Option<bool>,
    /// A model's animation it plays on a clock of the board (canvas #56), or an avatar's motion (canvas #27).
    pub animation: Option<NodeAnimation>,
    /// The generated texture of a solid's, a plant's, a building's or a terrain's surface (canvas #29).
    pub texture: Option<Box<TextureGiven>>,
}

/// An animation of a model a model node plays (canvas #56): its name, one the model's file gives an animation, and the
/// clock it plays on, whose position in beats is the animation's time in seconds, round the animation's own length,
/// so that it plays at its own speed at a tempo of 60.
///
/// ```json
/// {"name": "Walk", "clock": "c"}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeAnimation {
    /// The animation's name, as the model's file gives it ([`ModelFacts::animation_names`]).
    pub name: String,
    /// The clock it plays on, which the board's document declares.
    pub clock: Id,
}

impl SceneNode {
    /// A node of `geometry` with none of the other fields.
    pub fn new(geometry: NodeGeometry) -> Self {
        Self {
            geometry,
            id: None,
            at: None,
            turn: None,
            scale: None,
            color: None,
            roughness: None,
            metallic: None,
            unlit: None,
            strength: None,
            range: None,
            angle: None,
            aim: None,
            shadows: None,
            lights: None,
            actions: Vec::new(),
            drag: None,
            animation: None,
            texture: None,
        }
    }

    /// Where it stands at rest, as it was put: each name of the board's state counted as 0.
    pub fn place(&self) -> [f64; 3] {
        self.place_with(&|_| None)
    }

    /// Where it stands, each name read with `number`, which gives the number a value of the board's state holds: a
    /// name that holds none counts as 0, and the number a name holds is held within [`MAX_SCENE_NUMBER`] either side
    /// ([`held_number`]), as a put holds a number given.
    pub fn place_with(&self, number: &dyn Fn(&Id) -> Option<f64>) -> [f64; 3] {
        self.at.as_ref().map_or([0.0; 3], |at| {
            at.each_ref()
                .map(|value| value.read_held(number, 0.0, |read| held_number(read, 0.0)))
        })
    }

    /// Its turn at rest as degrees about x, y and z, applied in that order about the parent's axes: each name counted
    /// as 0.
    pub fn turn_degrees(&self) -> [f64; 3] {
        self.turn_with(&|_| None)
    }

    /// Its turn as degrees about x, y and z, each name read with `number`, one that holds none counted as 0, and the
    /// number a name holds held within [`MAX_SCENE_NUMBER`] either side ([`held_number`]), as a put holds one given.
    pub fn turn_with(&self, number: &dyn Fn(&Id) -> Option<f64>) -> [f64; 3] {
        let read = |turn: &CameraValue| turn.read_held(number, 0.0, |read| held_number(read, 0.0));
        match &self.turn {
            None => [0.0; 3],
            Some(Triple::One(about_y)) => [0.0, read(about_y), 0.0],
            Some(Triple::Three(turns)) => turns.each_ref().map(read),
        }
    }

    /// Its scale along x, y and z at rest: each name counted as 1.
    pub fn scale_factors(&self) -> [f64; 3] {
        self.scale_with(&|_| None)
    }

    /// Its scale along x, y and z, each name read with `number`, one that holds none counted as 1, and the factor a
    /// name holds held to [`MIN_SCENE_SCALE`] to [`MAX_SCENE_SCALE`] in magnitude ([`held_scale`]), as a track's are. A
    /// factor given as a number is as the put checked it, its own times its groups' within that range.
    pub fn scale_with(&self, number: &dyn Fn(&Id) -> Option<f64>) -> [f64; 3] {
        let read = |factor: &CameraValue| factor.read_held(number, 1.0, held_scale);
        match &self.scale {
            None => [1.0; 3],
            Some(Triple::One(all)) => [read(all); 3],
            Some(Triple::Three(each)) => each.each_ref().map(read),
        }
    }

    /// A light's strength, its name read with `number`: 1 when not given, or for a name that holds no number; the
    /// number a name holds held to 0 to [`MAX_SCENE_NUMBER`] ([`held_strength`]), as a put holds one given.
    pub fn strength_with(&self, number: &dyn Fn(&Id) -> Option<f64>) -> f64 {
        self.strength.as_ref().map_or(1.0, |strength| {
            strength.read_held(number, 1.0, held_strength)
        })
    }

    /// The values of the board's state its fields name, each with the place of the field in the node, such as
    /// `move[1]`, `turn`, `scale[2]` or `strength`, in that order, then those of what it grows and of its texture, such
    /// as `plant.steps` ([`SceneNode::grown_numbers`]).
    pub fn follows<'s>(&'s self) -> Vec<(String, &'s Id)> {
        let mut found = Vec::new();
        let mut three = |field: &str, values: &'s [CameraValue], one: bool| {
            for (index, value) in values.iter().enumerate() {
                if let Some(name) = value.name() {
                    let place = if one {
                        field.to_owned()
                    } else {
                        format!("{field}[{index}]")
                    };
                    found.push((place, name));
                }
            }
        };
        if let Some(at) = &self.at {
            three("move", at, false);
        }
        for (field, triple) in [("turn", &self.turn), ("scale", &self.scale)] {
            match triple {
                Some(Triple::One(one)) => three(field, std::slice::from_ref(one), true),
                Some(Triple::Three(each)) => three(field, each, false),
                None => {}
            }
        }
        if let Some(strength) = &self.strength {
            three("strength", std::slice::from_ref(strength), true);
        }
        for number in self.grown_numbers() {
            if let Some(name) = number.value.name() {
                found.push((number.place, name));
            }
        }
        found
    }

    /// Whether the field a track would move as `property`, `move`, `turn`, `scale` or `strength`, names a value of
    /// the board's state: a field a track moves names none.
    pub fn names(&self, property: &str) -> bool {
        self.follows()
            .iter()
            .any(|(place, _)| place.split('[').next() == Some(property))
    }

    /// The names its `move` gives, when each of its three components is one: what a drag writes.
    pub fn dragged_names(&self) -> Option<[&Id; 3]> {
        let at = self.at.as_ref()?;
        Some([at[0].name()?, at[1].name()?, at[2].name()?])
    }

    /// The model it shows, when it is a model.
    pub fn model(&self) -> Option<&ContentHash> {
        match &self.geometry {
            NodeGeometry::Model(hash) => Some(hash),
            _ => None,
        }
    }

    /// The nodes it holds, when it is a group; none otherwise.
    pub fn held(&self) -> &[SceneNode] {
        match &self.geometry {
            NodeGeometry::Group(nodes) => nodes,
            _ => &[],
        }
    }

    /// Whether a light casts shadows: as it says, or a sun.
    pub fn casts_shadows(&self) -> bool {
        self.shadows
            .unwrap_or(self.geometry == NodeGeometry::Light(LightKind::Sun))
    }

    /// Whether a model's own lights load and, if they do, whether they cast shadows: none for a model whose `lights`
    /// is not given or `false`, and for any other node.
    pub fn model_lights(&self) -> Option<bool> {
        match (&self.geometry, &self.lights) {
            (NodeGeometry::Model(_), Some(lights)) => lights.shadows(),
            _ => None,
        }
    }

    /// Whether it is the same as `other` but for where it stands, how it is turned and scaled and where a light aims,
    /// its groups' nodes alike: what moves in place, as nothing else of it changed.
    pub fn same_but_placed(&self, other: &Self) -> bool {
        let unplaced = |node: &Self| Self {
            geometry: match &node.geometry {
                NodeGeometry::Group(_) => NodeGeometry::Group(Vec::new()),
                geometry => geometry.clone(),
            },
            at: None,
            turn: None,
            scale: None,
            aim: None,
            // What a click or a drag does changes nothing of what the stage holds.
            actions: Vec::new(),
            drag: None,
            ..node.clone()
        };
        unplaced(self) == unplaced(other)
            && self.held().len() == other.held().len()
            && self
                .held()
                .iter()
                .zip(other.held())
                .all(|(one, other)| one.same_but_placed(other))
    }

    /// Its fields as they are written, with whether each is given, but its geometry: those every node takes, then
    /// those some take.
    fn fields(&self) -> [(&'static str, bool); 18] {
        [
            ("id", self.id.is_some()),
            ("move", self.at.is_some()),
            ("turn", self.turn.is_some()),
            ("scale", self.scale.is_some()),
            ("color", self.color.is_some()),
            ("roughness", self.roughness.is_some()),
            ("metallic", self.metallic.is_some()),
            ("unlit", self.unlit.is_some()),
            ("strength", self.strength.is_some()),
            ("range", self.range.is_some()),
            ("angle", self.angle.is_some()),
            ("aim", self.aim.is_some()),
            ("shadows", self.shadows.is_some()),
            ("lights", self.lights.is_some()),
            ("do", !self.actions.is_empty()),
            ("drag", self.drag.is_some()),
            ("animation", self.animation.is_some()),
            ("texture", self.texture.is_some()),
        ]
    }
}

/// A number of a node's `move` or `turn` as a scene holds it, read from the board's state or a track (canvas #56):
/// within [`MAX_SCENE_NUMBER`] either side, the bounds a put holds a number the node gives to, and a track's keys;
/// `rest` for one that is no number.
pub fn held_number(number: f64, rest: f64) -> f64 {
    if number.is_nan() {
        rest
    } else {
        number.clamp(-MAX_SCENE_NUMBER, MAX_SCENE_NUMBER)
    }
}

/// A node's own scale along an axis as a scene holds it, read from the board's state or a track (canvas #56): its
/// magnitude within [`MIN_SCENE_SCALE`] to [`MAX_SCENE_SCALE`], as a put holds a scale and a track's keys, and its sign
/// kept, so that 0 is the least scale and a mirror stays one; 1 for one that is no number.
pub fn held_scale(factor: f64) -> f64 {
    if factor.is_nan() {
        1.0
    } else {
        factor
            .abs()
            .clamp(MIN_SCENE_SCALE, MAX_SCENE_SCALE)
            .copysign(factor)
    }
}

/// A light's strength as a scene holds it, read from the board's state or a track (canvas #56): 0 to
/// [`MAX_SCENE_NUMBER`], as a put holds a strength and a track's keys; 1 for one that is no number.
pub fn held_strength(strength: f64) -> f64 {
    if strength.is_nan() {
        1.0
    } else {
        strength.clamp(0.0, MAX_SCENE_NUMBER)
    }
}

impl CameraValue {
    /// Its number: as given, or as `number` reads its name; `rest` for a name that holds none.
    pub fn read(&self, number: &dyn Fn(&Id) -> Option<f64>, rest: f64) -> f64 {
        match self {
            Self::Number(given) => *given,
            Self::Named(name) => number(name).unwrap_or(rest),
        }
    }

    /// Its number: as given, which a put checked, or as `number` reads its name, `rest` for a name that holds none,
    /// held by `hold` to what a put lets the field give (canvas #56).
    pub fn read_held(
        &self,
        number: &dyn Fn(&Id) -> Option<f64>,
        rest: f64,
        hold: impl Fn(f64) -> f64,
    ) -> f64 {
        match self {
            Self::Number(given) => *given,
            Self::Named(name) => hold(number(name).unwrap_or(rest)),
        }
    }

    /// Its number when it is given as one.
    pub fn given(&self) -> Option<f64> {
        match self {
            Self::Number(given) => Some(*given),
            Self::Named(_) => None,
        }
    }
}

/// Every node of `nodes` with its place in an item, from `content.nodes`: `content.nodes[3]`, and a group's nodes
/// after it, at `content.nodes[3].group[0]`; groups before what they hold, in the order [`walk_nodes`] visits them.
pub fn node_places(nodes: &[SceneNode]) -> Vec<(String, &SceneNode)> {
    fn walk<'a>(nodes: &'a [SceneNode], at: &str, found: &mut Vec<(String, &'a SceneNode)>) {
        for (index, node) in nodes.iter().enumerate() {
            let place = format!("{at}[{index}]");
            let inner = format!("{place}.group");
            found.push((place, node));
            walk(node.held(), &inner, found);
        }
    }
    let mut found = Vec::new();
    walk(nodes, "content.nodes", &mut found);
    found
}

/// The node of `nodes` whose id is `id`, groups' nodes included, and the nodes round it, outermost first: none when no
/// node gives the id.
pub fn node_path<'a>(nodes: &'a [SceneNode], id: &Id) -> Option<Vec<&'a SceneNode>> {
    for node in nodes {
        if node.id.as_ref() == Some(id) {
            return Some(vec![node]);
        }
        if let Some(mut path) = node_path(node.held(), id) {
            path.insert(0, node);
            return Some(path);
        }
    }
    None
}

/// The innermost of the node `id` of `nodes` and the nodes round it, itself first, of which `which` holds: the node
/// whose `do` a click on the node runs, or the one a drag on it moves. None when none is, or no node gives the id.
pub fn node_round<'a>(
    nodes: &'a [SceneNode],
    id: &Id,
    which: impl Fn(&SceneNode) -> bool,
) -> Option<&'a SceneNode> {
    node_path(nodes, id)?
        .into_iter()
        .rev()
        .find(|node| which(node))
}

/// The values of the board's state the nodes of a scene name ([`SceneNode::follows`]), each with the place of the
/// field that names it in its item, such as `content.nodes[2].move[1]`, and what it needs to be, a number ([`Shows`]),
/// its kind `node`: what a board's state must declare while the scene is there.
pub fn nodes_shows(nodes: &[SceneNode]) -> Vec<(String, Shows<'_>)> {
    node_places(nodes)
        .into_iter()
        .flat_map(|(place, node)| {
            node.follows().into_iter().map(move |(field, name)| {
                (
                    format!("{place}.{field}"),
                    Shows {
                        kind: "node",
                        name,
                        needs: StateType::Number,
                    },
                )
            })
        })
        .collect()
}

/// Every node of `nodes`, groups before what they hold, in their order.
pub fn walk_nodes<'a>(nodes: &'a [SceneNode], visit: &mut impl FnMut(&'a SceneNode)) {
    for node in nodes {
        visit(node);
        walk_nodes(node.held(), visit);
    }
}

/// How many nodes `nodes` hold, groups and what they hold counted.
pub fn count_nodes(nodes: &[SceneNode]) -> usize {
    let mut count = 0;
    walk_nodes(nodes, &mut |_| count += 1);
    count
}

impl Serialize for SceneNode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let given = 1 + self.fields().iter().filter(|(_, given)| *given).count();
        let mut map = serializer.serialize_map(Some(given))?;
        let key = self.geometry.key();
        match &self.geometry {
            NodeGeometry::Model(hash) => map.serialize_entry(key, hash)?,
            NodeGeometry::Box(sides) => map.serialize_entry(key, sides)?,
            NodeGeometry::Sphere(radius) => map.serialize_entry(key, radius)?,
            NodeGeometry::Cylinder(two) | NodeGeometry::Cone(two) | NodeGeometry::Plane(two) => {
                map.serialize_entry(key, two)?;
            }
            NodeGeometry::Light(kind) => map.serialize_entry(key, kind)?,
            NodeGeometry::Group(nodes) => map.serialize_entry(key, nodes)?,
            NodeGeometry::Avatar(avatar) => map.serialize_entry(key, avatar)?,
            NodeGeometry::Plant(plant) => map.serialize_entry(key, plant)?,
            NodeGeometry::Building(building) => map.serialize_entry(key, building)?,
            NodeGeometry::Terrain(terrain) => map.serialize_entry(key, terrain)?,
        }
        if let Some(id) = &self.id {
            map.serialize_entry("id", id)?;
        }
        if let Some(at) = &self.at {
            map.serialize_entry("move", &at.each_ref().map(NodeNumber))?;
        }
        if let Some(turn) = &self.turn {
            map.serialize_entry("turn", turn)?;
        }
        if let Some(scale) = &self.scale {
            map.serialize_entry("scale", scale)?;
        }
        if let Some(color) = &self.color {
            map.serialize_entry("color", color)?;
        }
        if let Some(roughness) = &self.roughness {
            map.serialize_entry("roughness", roughness)?;
        }
        if let Some(metallic) = &self.metallic {
            map.serialize_entry("metallic", metallic)?;
        }
        if let Some(unlit) = &self.unlit {
            map.serialize_entry("unlit", unlit)?;
        }
        if let Some(strength) = &self.strength {
            map.serialize_entry("strength", &NodeNumber(strength))?;
        }
        if let Some(range) = &self.range {
            map.serialize_entry("range", range)?;
        }
        if let Some(angle) = &self.angle {
            map.serialize_entry("angle", angle)?;
        }
        if let Some(aim) = &self.aim {
            map.serialize_entry("aim", aim)?;
        }
        if let Some(shadows) = &self.shadows {
            map.serialize_entry("shadows", shadows)?;
        }
        if let Some(lights) = &self.lights {
            map.serialize_entry("lights", lights)?;
        }
        if !self.actions.is_empty() {
            map.serialize_entry("do", &self.actions)?;
        }
        if let Some(drag) = &self.drag {
            map.serialize_entry("drag", drag)?;
        }
        if let Some(animation) = &self.animation {
            map.serialize_entry("animation", animation)?;
        }
        if let Some(texture) = &self.texture {
            map.serialize_entry("texture", texture)?;
        }
        map.end()
    }
}

/// A key of a node, by its place in [`NODE_FIELDS`].
struct NodeKey(usize);

impl<'de> Deserialize<'de> for NodeKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl Visitor<'_> for Read {
            type Value = NodeKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a field of a scene's node")
            }

            fn visit_str<E: de::Error>(self, key: &str) -> Result<NodeKey, E> {
                NODE_FIELDS
                    .iter()
                    .position(|field| *field == key)
                    .map(NodeKey)
                    .ok_or_else(|| {
                        E::custom(format!(
                            "unknown field `{key}` in a scene's node, which takes one of {} and its fields, and {}",
                            NODE_GEOMETRIES.join(", "),
                            NODE_FIELDS[NODE_GEOMETRIES.len()..].join(", ")
                        ))
                    })
            }
        }

        deserializer.deserialize_identifier(Read)
    }
}

impl<'de> Deserialize<'de> for SceneNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;

        impl<'de> Visitor<'de> for Read {
            type Value = SceneNode;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a scene's node: an object of one geometry key and its fields")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SceneNode, A::Error> {
                let mut geometry: Option<NodeGeometry> = None;
                let mut node = SceneNode::new(NodeGeometry::Group(Vec::new()));
                let mut seen = [false; NODE_FIELDS.len()];
                while let Some(NodeKey(key)) = map.next_key::<NodeKey>()? {
                    let name = NODE_FIELDS[key];
                    if std::mem::replace(&mut seen[key], true) {
                        return Err(de::Error::custom(format!("a node gives `{name}` twice")));
                    }
                    if key < NODE_GEOMETRIES.len()
                        && let Some(given) = &geometry
                    {
                        return Err(de::Error::custom(format!(
                            "a node gives `{}` and `{name}`, and it is exactly one of {}",
                            given.key(),
                            NODE_GEOMETRIES.join(", ")
                        )));
                    }
                    match name {
                        "model" => geometry = Some(NodeGeometry::Model(map.next_value()?)),
                        "box" => geometry = Some(NodeGeometry::Box(map.next_value()?)),
                        "sphere" => geometry = Some(NodeGeometry::Sphere(map.next_value()?)),
                        "cylinder" => geometry = Some(NodeGeometry::Cylinder(map.next_value()?)),
                        "cone" => geometry = Some(NodeGeometry::Cone(map.next_value()?)),
                        "plane" => geometry = Some(NodeGeometry::Plane(map.next_value()?)),
                        "light" => geometry = Some(NodeGeometry::Light(map.next_value()?)),
                        "group" => geometry = Some(NodeGeometry::Group(map.next_value()?)),
                        "avatar" => geometry = Some(NodeGeometry::Avatar(map.next_value()?)),
                        "plant" => geometry = Some(NodeGeometry::Plant(map.next_value()?)),
                        "building" => geometry = Some(NodeGeometry::Building(map.next_value()?)),
                        "terrain" => geometry = Some(NodeGeometry::Terrain(map.next_value()?)),
                        "id" => node.id = Some(map.next_value()?),
                        "move" => node.at = Some(map.next_value()?),
                        "turn" => node.turn = Some(map.next_value()?),
                        "scale" => node.scale = Some(map.next_value()?),
                        "color" => node.color = Some(map.next_value()?),
                        "roughness" => node.roughness = Some(map.next_value()?),
                        "metallic" => node.metallic = Some(map.next_value()?),
                        "unlit" => node.unlit = Some(map.next_value()?),
                        "strength" => node.strength = Some(map.next_value()?),
                        "range" => node.range = Some(map.next_value()?),
                        "angle" => node.angle = Some(map.next_value()?),
                        "aim" => node.aim = Some(map.next_value()?),
                        "shadows" => node.shadows = Some(map.next_value()?),
                        "lights" => node.lights = Some(map.next_value()?),
                        "do" => node.actions = map.next_value()?,
                        "drag" => node.drag = Some(map.next_value()?),
                        "animation" => node.animation = Some(map.next_value()?),
                        _ => node.texture = Some(map.next_value()?),
                    }
                }
                node.geometry = geometry.ok_or_else(|| {
                    de::Error::custom(format!(
                        "a node needs one geometry key: one of {}",
                        NODE_GEOMETRIES.join(", ")
                    ))
                })?;
                Ok(node)
            }
        }

        deserializer.deserialize_map(Read)
    }
}

/// A number, or three: a node's `turn` and `scale` take either. Each is a number, or the name of a number of the
/// board's state (canvas #56).
#[derive(Debug, Clone, PartialEq)]
pub enum Triple {
    /// One number.
    One(CameraValue),
    /// Three numbers, x, y and z.
    Three([CameraValue; 3]),
}

impl Triple {
    /// The numbers it gives as numbers, its names left out.
    fn numbers(&self) -> Vec<f64> {
        let values = match self {
            Self::One(one) => std::slice::from_ref(one),
            Self::Three(three) => three.as_slice(),
        };
        values.iter().filter_map(CameraValue::given).collect()
    }
}

impl Serialize for Triple {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::One(one) => NodeNumber(one).serialize(serializer),
            Self::Three(three) => three.each_ref().map(NodeNumber).serialize(serializer),
        }
    }
}

/// A node's number as its wire form writes it: a number always as a floating-point one, as node fields were written
/// before they could name values of the board's state, so that a scene put before reads back the same; a name as
/// itself.
struct NodeNumber<'a>(&'a CameraValue);

impl Serialize for NodeNumber<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            CameraValue::Number(number) => serializer.serialize_f64(*number),
            CameraValue::Named(name) => name.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Triple {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Either;

        impl<'de> Visitor<'de> for Either {
            type Value = Triple;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a number, or three numbers [x, y, z], each a number or the name of a number of the board's state",
                )
            }

            fn visit_f64<E: de::Error>(self, number: f64) -> Result<Triple, E> {
                Ok(Triple::One(CameraValue::Number(number)))
            }

            fn visit_i64<E: de::Error>(self, number: i64) -> Result<Triple, E> {
                // INTENTIONAL: a whole number this large is past the scene's numbers anyway, which the check tells.
                Ok(Triple::One(CameraValue::Number(number as f64)))
            }

            fn visit_u64<E: de::Error>(self, number: u64) -> Result<Triple, E> {
                // INTENTIONAL: as above.
                Ok(Triple::One(CameraValue::Number(number as f64)))
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<Triple, E> {
                CameraValue::deserialize(de::value::StrDeserializer::<E>::new(name))
                    .map(Triple::One)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Triple, A::Error> {
                let mut three = [
                    CameraValue::Number(0.0),
                    CameraValue::Number(0.0),
                    CameraValue::Number(0.0),
                ];
                for (index, slot) in three.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                }
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(4, &self));
                }
                Ok(Triple::Three(three))
            }
        }

        deserializer.deserialize_any(Either)
    }
}

/// A scene's camera, which orbits its target. Each field it leaves out is the framing's ([`Scene::pose`]). Each of
/// `yaw`, `pitch`, `distance` and each element of `target` is a number, or the name of a number of the board's state,
/// which the camera follows both ways ([`CameraValue`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneCamera {
    /// Degrees about y: 0 looks from +z toward -z, growing toward +x.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw: Option<CameraValue>,
    /// Degrees above the horizontal, -89 to 89.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<CameraValue>,
    /// How far the camera is from its target, above 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<CameraValue>,
    /// The point it looks at, `[x, y, z]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<[CameraValue; 3]>,
    /// Its vertical field of view in degrees, 10 to 120.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov: Option<f64>,
}

/// A number of a scene's camera: given as it is, or the name of a number of the board's state, which the camera
/// follows both ways, as a slider follows its `value`: the view shows the camera the value says, and the person's
/// orbit, pan and zoom set it, as the person's change.
#[derive(Debug, Clone, PartialEq)]
pub enum CameraValue {
    /// A number, where the camera starts: the person's turn of it is the window's own.
    Number(f64),
    /// The name of a number of the board's state.
    Named(Id),
}

impl CameraValue {
    /// The name it follows; none for a number.
    pub fn name(&self) -> Option<&Id> {
        match self {
            Self::Number(_) => None,
            Self::Named(name) => Some(name),
        }
    }
}

impl Serialize for CameraValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Number(number) => crate::StateValue::Number(*number).serialize(serializer),
            Self::Named(name) => name.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for CameraValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Either;

        impl Visitor<'_> for Either {
            type Value = CameraValue;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a number, or the name of a number of the board's state")
            }

            fn visit_f64<E: de::Error>(self, number: f64) -> Result<CameraValue, E> {
                Ok(CameraValue::Number(number))
            }

            fn visit_i64<E: de::Error>(self, number: i64) -> Result<CameraValue, E> {
                Ok(CameraValue::Number(number as f64))
            }

            fn visit_u64<E: de::Error>(self, number: u64) -> Result<CameraValue, E> {
                Ok(CameraValue::Number(number as f64))
            }

            fn visit_str<E: de::Error>(self, name: &str) -> Result<CameraValue, E> {
                Id::new(name).map(CameraValue::Named).map_err(|error| {
                    E::custom(format!(
                        "a scene's number names a value of the board's state, and `{name}` is no name: {error}"
                    ))
                })
            }
        }

        deserializer.deserialize_any(Either)
    }
}

/// A field of a scene's camera that may name a value of the board's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CameraField {
    /// `yaw`.
    Yaw,
    /// `pitch`.
    Pitch,
    /// `distance`.
    Distance,
    /// The element of `target` of this index, 0 to 2.
    Target(usize),
}

impl CameraField {
    /// Its place in a camera, as a failure names it: `yaw`, `pitch`, `distance`, or `target[1]`.
    pub fn place(self) -> String {
        match self {
            Self::Yaw => "yaw".to_owned(),
            Self::Pitch => "pitch".to_owned(),
            Self::Distance => "distance".to_owned(),
            Self::Target(index) => format!("target[{index}]"),
        }
    }
}

/// A camera's numbers as a pass has them: each as given, as the value of the board's state it names holds, or as the
/// person turned it; none where the camera frames the scene's bounds ([`pose`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraAt {
    /// Degrees about y.
    pub yaw: Option<f64>,
    /// Degrees above the horizontal.
    pub pitch: Option<f64>,
    /// How far it is from its target.
    pub distance: Option<f64>,
    /// Each element of the point it looks at.
    pub target: [Option<f64>; 3],
    /// Its vertical field of view in degrees.
    pub fov: Option<f64>,
}

impl CameraAt {
    /// The number of `field`, if it has one.
    pub fn get(&self, field: CameraField) -> Option<f64> {
        match field {
            CameraField::Yaw => self.yaw,
            CameraField::Pitch => self.pitch,
            CameraField::Distance => self.distance,
            CameraField::Target(index) => self.target.get(index).copied().flatten(),
        }
    }

    /// Sets the number of `field` to `number`, or to none.
    pub fn set(&mut self, field: CameraField, number: Option<f64>) {
        match field {
            CameraField::Yaw => self.yaw = number,
            CameraField::Pitch => self.pitch = number,
            CameraField::Distance => self.distance = number,
            CameraField::Target(index) => {
                if let Some(element) = self.target.get_mut(index) {
                    *element = number;
                }
            }
        }
    }
}

/// The fields of a camera that may name a value of the board's state, in the order a camera lists them.
pub const CAMERA_FIELDS: [CameraField; 6] = [
    CameraField::Yaw,
    CameraField::Pitch,
    CameraField::Distance,
    CameraField::Target(0),
    CameraField::Target(1),
    CameraField::Target(2),
];

impl SceneCamera {
    /// The value it gives `field`, if it gives one.
    pub fn value(&self, field: CameraField) -> Option<&CameraValue> {
        match field {
            CameraField::Yaw => self.yaw.as_ref(),
            CameraField::Pitch => self.pitch.as_ref(),
            CameraField::Distance => self.distance.as_ref(),
            CameraField::Target(index) => self.target.as_ref().and_then(|target| target.get(index)),
        }
    }

    /// The values of the board's state it names, each with its field, in the order of [`CAMERA_FIELDS`]: a name given
    /// twice is listed twice.
    pub fn follows(&self) -> Vec<(CameraField, &Id)> {
        CAMERA_FIELDS
            .into_iter()
            .filter_map(|field| Some((field, self.value(field)?.name()?)))
            .collect()
    }

    /// Its numbers, each name read with `number`, which gives the number a value of the board's state holds; a name
    /// that holds none leaves its field to the framing.
    pub fn at(&self, number: impl Fn(&Id) -> Option<f64>) -> CameraAt {
        let mut at = CameraAt {
            fov: self.fov,
            ..CameraAt::default()
        };
        for field in CAMERA_FIELDS {
            let value = match self.value(field) {
                Some(CameraValue::Number(given)) => Some(*given),
                Some(CameraValue::Named(name)) => number(name),
                None => None,
            };
            at.set(field, value);
        }
        at
    }

    /// The values of the board's state its fields name, each with the place in an item of the field that names it,
    /// such as `content.camera.target[1]`, and what it needs to be, a number ([`Shows`]): what a board's state must
    /// declare while the scene is there.
    pub fn shows(&self) -> Vec<(String, Shows<'_>)> {
        self.follows()
            .into_iter()
            .map(|(field, name)| {
                (
                    format!("content.camera.{}", field.place()),
                    Shows {
                        kind: "scene",
                        name,
                        needs: StateType::Number,
                    },
                )
            })
            .collect()
    }
}

/// Where a scene's camera is, every field given: what [`Scene::pose`] works out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Degrees about y.
    pub yaw: f64,
    /// Degrees above the horizontal.
    pub pitch: f64,
    /// How far it is from its target.
    pub distance: f64,
    /// The point it looks at.
    pub target: [f64; 3],
    /// Its vertical field of view in degrees.
    pub fov: f64,
}

impl Pose {
    /// Where the camera stands: `distance` from the target, at `yaw` about y and `pitch` above the horizontal.
    pub fn eye(&self) -> [f64; 3] {
        let [x, y, z] = self.target;
        let [dx, dy, dz] = from_angles(self.yaw, self.pitch);
        [
            x + self.distance * dx,
            y + self.distance * dy,
            z + self.distance * dz,
        ]
    }

    /// Turned about its target, `yaw` degrees more about y and `pitch` degrees higher: its yaw wrapped to -180 to
    /// 180 ([`wrap_yaw`]), its pitch held within [`MAX_PITCH`] each way.
    pub fn orbited(self, yaw: f64, pitch: f64) -> Self {
        Self {
            yaw: wrap_yaw(self.yaw + yaw),
            pitch: (self.pitch + pitch).clamp(-MAX_PITCH, MAX_PITCH),
            ..self
        }
    }

    /// Its target moved in the plane of its view, facing it: `right` metres to the right of the view and `up` metres
    /// up it, each element held to [`MAX_SCENE_NUMBER`].
    pub fn panned(self, right: f64, up: f64) -> Self {
        let (yaw, pitch) = (self.yaw.to_radians(), self.pitch.to_radians());
        let rightward = [yaw.cos(), 0.0, -yaw.sin()];
        let upward = [
            -pitch.sin() * yaw.sin(),
            pitch.cos(),
            -pitch.sin() * yaw.cos(),
        ];
        let mut target = self.target;
        for (axis, element) in target.iter_mut().enumerate() {
            *element = (*element + right * rightward[axis] + up * upward[axis])
                .clamp(-MAX_SCENE_NUMBER, MAX_SCENE_NUMBER);
        }
        Self { target, ..self }
    }

    /// Nearer its target by `factor`, above 0: its distance divided by it, held from [`MIN_DISTANCE`] to
    /// [`MAX_SCENE_NUMBER`].
    pub fn zoomed(self, factor: f64) -> Self {
        Self {
            distance: (self.distance / factor).clamp(MIN_DISTANCE, MAX_SCENE_NUMBER),
            ..self
        }
    }

    /// How many metres a point of its view spans at its target's distance, the view `height` points high: how far a
    /// pan moves the target, so that what is under the pointer there stays under it.
    pub fn metres_per_point(&self, height: f64) -> f64 {
        2.0 * self.distance * (self.fov.to_radians() / 2.0).tan() / height.max(1.0)
    }
}

/// `yaw` degrees wrapped to -180 to 180, as the person's turn writes a yaw: 190 is -170.
pub fn wrap_yaw(yaw: f64) -> f64 {
    (yaw + 180.0).rem_euclid(360.0) - 180.0
}

/// The unit vector toward `yaw` degrees about y, 0 toward +z, growing toward +x, and `elevation` degrees above the
/// horizontal: where a camera stands from its target, and where the neutral sun shines from.
pub fn from_angles(yaw: f64, elevation: f64) -> [f64; 3] {
    let (yaw, elevation) = (yaw.to_radians(), elevation.to_radians());
    [
        yaw.sin() * elevation.cos(),
        elevation.sin(),
        yaw.cos() * elevation.cos(),
    ]
}

/// A box that holds what a scene or a model shows: its least and its greatest corner.
pub type Bounds = [[f64; 3]; 2];

/// What a scene's lights and its nodes add up to, as [`Scene::check`] counts them.
#[derive(Default)]
struct Tally {
    ids: HashSet<String>,
    suns: usize,
    lamps: usize,
    shadowed: usize,
}

impl Scene {
    /// The size it is drawn at before the canvas holds it to its largest and the board narrows it: `size`, or
    /// [`SCENE_SIZE`].
    pub fn drawn_size(&self) -> [f64; 2] {
        self.size.unwrap_or(SCENE_SIZE)
    }

    /// The distinct models its nodes show, its groups' among them, in order of their hashes.
    pub fn models(&self) -> BTreeSet<&ContentHash> {
        let mut models = BTreeSet::new();
        walk_nodes(&self.nodes, &mut |node| {
            if let Some(hash) = node.model() {
                models.insert(hash);
            }
        });
        models
    }

    /// Whether it keeps its rules: 1 to [`MAX_SCENE_NODES`] nodes, groups and what they hold counted, at most
    /// [`MAX_SCENE_MODELS`] models, [`MAX_SCENE_SUNS`] suns and [`MAX_SCENE_LAMPS`] point and spot lights, of which
    /// [`MAX_SCENE_SHADOWED_LAMPS`] cast shadows, [`Code::TooLarge`] past them; each node as its rules say
    /// ([`SceneNode`]), groups at most [`MAX_GROUP_DEPTH`] deep, each id given once, and each node's scale, its own
    /// times its groups', [`MIN_SCENE_SCALE`] to [`MAX_SCENE_SCALE`] in magnitude along each axis; every number finite
    /// and at most [`MAX_SCENE_NUMBER`] in magnitude; the camera's pitch
    /// within [`MAX_PITCH`] each way, its distance above 0 and its field of view within [`FOV_RANGE`]; a size above 0
    /// each way; a background and a ground's colour that name a colour, a ground's radius above 0, and an ambient
    /// light at least 0. Each fault but the caps is [`Code::BadContent`] at its place, such as
    /// `content.nodes[3].range`.
    pub fn check(&self) -> Result<(), Failure> {
        if self.nodes.is_empty() {
            return Err(bad(
                "`content.nodes` is empty, and a scene shows at least one node",
                "give the scene a node: {\"box\": [1, 1, 1]}, or {\"model\": \"<hash>\"}, the hash `canvas content \
                 put --kind model --file chair.glb` answers, or in a document {\"file\": \"chair.glb\"}, which the \
                 command line puts first",
            ));
        }
        let count = count_nodes(&self.nodes);
        if count > MAX_SCENE_NODES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the scene holds {count} nodes, its groups and what they hold counted, and a scene holds at \
                     most {MAX_SCENE_NODES}"
                ),
                "show fewer nodes, or join models into one GLB",
            ));
        }
        let mut grown = 0;
        walk_nodes(&self.nodes, &mut |node| {
            grown += usize::from(node.geometry.is_grown())
        });
        if grown > MAX_SCENE_GROWN {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the scene holds {grown} avatars, plants, buildings and terrains, its groups' counted, and a \
                     scene holds at most {MAX_SCENE_GROWN}"
                ),
                "grow fewer nodes in one scene, or split them over several items",
            ));
        }
        let mut textured = 0;
        walk_nodes(&self.nodes, &mut |node| {
            textured += usize::from(node.texture.is_some());
        });
        if textured > MAX_SCENE_TEXTURES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the scene holds {textured} textures, its groups' counted, and a scene holds at most \
                     {MAX_SCENE_TEXTURES}"
                ),
                "texture fewer nodes in one scene, or split them over several items",
            ));
        }
        let models = self.models().len();
        if models > MAX_SCENE_MODELS {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the scene shows {models} distinct models, and a scene shows at most {MAX_SCENE_MODELS}"
                ),
                "join models into one GLB, or split the scene over several items",
            ));
        }
        let mut tally = Tally::default();
        for (index, node) in self.nodes.iter().enumerate() {
            check_node(
                node,
                &format!("content.nodes[{index}]"),
                (0, [1.0; 3]),
                &mut tally,
            )?;
        }
        if let Some(camera) = &self.camera {
            camera.check()?;
        }
        if let Some(size) = &self.size {
            check_numbers("content.size", size)?;
            if size[0] <= 0.0 || size[1] <= 0.0 {
                return Err(bad(
                    format!("`content.size` is {size:?}, and a scene's size is above 0 each way"),
                    "give the size the scene is drawn at as [w, h] in points, or leave it out for 640 by 400",
                ));
            }
        }
        if let Some(background) = &self.background {
            check_color("content.background", background)?;
        }
        if let Some(Ground::Disc(disc)) = &self.ground {
            if let Some(color) = &disc.color {
                check_color("content.ground.color", color)?;
            }
            if let Some(y) = disc.y {
                check_numbers("content.ground.y", &[y])?;
            }
            if let Some(radius) = disc.radius {
                check_numbers("content.ground.radius", &[radius])?;
                if radius <= 0.0 {
                    return Err(bad(
                        format!(
                            "`content.ground.radius` is {radius}, and a ground's radius is above 0"
                        ),
                        "give the ground's radius in metres, or leave it out for four times the radius of what the \
                         scene shows",
                    ));
                }
            }
        }
        if let Some(ambient) = self.ambient {
            check_numbers("content.ambient", &[ambient])?;
            if ambient < 0.0 {
                return Err(bad(
                    format!("`content.ambient` is {ambient}, and the ambient light is at least 0"),
                    "give the ambient light as a factor of the neutral one: 0 for none, 1 for the neutral light",
                ));
            }
        }
        Ok(())
    }

    /// Whether `nodes` light themselves with the neutral sun: they hold no light node, and no model node whose own
    /// lights load ([`ModelLights`]) and that holds one, `models` the facts of each model by its hash.
    pub fn neutral_sun(nodes: &[SceneNode], models: &BTreeMap<String, ModelFacts>) -> bool {
        let mut lit = false;
        walk_nodes(nodes, &mut |node| {
            lit |= match &node.geometry {
                NodeGeometry::Light(_) => true,
                NodeGeometry::Model(hash) => {
                    node.model_lights().is_some()
                        && models
                            .get(hash.as_str())
                            .is_some_and(|facts| facts.lights() > 0)
                }
                _ => false,
            };
        });
        !lit
    }

    /// What its nodes show together, each model's bounds and each solid's through its node's transform and its groups'
    /// transforms, its eight corners each; none when no node is a solid or a model of `models`, the facts of each model
    /// by its hash. Lights show nothing and count for none.
    pub fn bounds(&self, models: &BTreeMap<String, ModelFacts>) -> Option<Bounds> {
        nodes_bounds(&self.nodes, models)
    }

    /// The bounds of what its nodes show, `models` the facts of each model they name, by its hash, each read already:
    /// the entities its nodes' models spawn together at most [`MAX_SCENE_ENTITIES`], the triangles they draw at most
    /// [`MAX_SCENE_TRIANGLES`] ([`drawn_triangles`]), and its lights, its own and those of each model node whose own
    /// lights load, each node's as its model's scene instances them, at most [`MAX_SCENE_SUNS`] suns and
    /// [`MAX_SCENE_LAMPS`] point and spot lights, of which [`MAX_SCENE_SHADOWED_LAMPS`] cast shadows
    /// ([`scene_lights`]), [`Code::TooLarge`] past them; and every corner of the bounds finite, [`Code::BadContent`] if
    /// not, so that no number held of a scene is lost as it is saved and read back. None for a scene that shows
    /// nothing, of lights alone.
    pub fn check_models(
        &self,
        models: &BTreeMap<String, ModelFacts>,
    ) -> Result<Option<Bounds>, Failure> {
        self.check_models_with(models, &|_| None)
    }

    /// The bounds of what its nodes show, as [`Scene::check_models`] checks them, with the bounds `grown` gives of each
    /// node the canvas grows, at rest, round its node's origin ([`nodes_bounds_with`]): those of an avatar, a plant, a
    /// building or a terrain, which the canvas knows from its engine as the scene is put (M6).
    pub fn check_models_with(
        &self,
        models: &BTreeMap<String, ModelFacts>,
        grown: &dyn Fn(&SceneNode) -> Option<Bounds>,
    ) -> Result<Option<Bounds>, Failure> {
        let mut entities = 0_u64;
        walk_nodes(&self.nodes, &mut |node| {
            if let Some(facts) = node.model().and_then(|hash| models.get(hash.as_str())) {
                entities = entities.saturating_add(facts.entities);
            }
        });
        if entities > MAX_SCENE_ENTITIES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the scene's nodes spawn {entities} entities with their models, and a scene spawns at most \
                     {MAX_SCENE_ENTITIES}"
                ),
                "show fewer nodes, or models of fewer nodes and primitives",
            ));
        }
        let triangles = drawn_triangles(&self.nodes, models);
        if triangles > MAX_SCENE_TRIANGLES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the scene's nodes draw {triangles} triangles with their models, each model's for each node \
                     that shows it, and a scene draws at most {MAX_SCENE_TRIANGLES}"
                ),
                format!("show fewer nodes of the larger models, or {DECIMATE_HINT}"),
            ));
        }
        let lights = scene_lights(&self.nodes, models);
        let lights_hint = "load the lights of fewer models, leave their shadows off, or give the scene fewer lights \
                           of its own";
        for (count, most, what) in [
            (lights.suns, MAX_SCENE_SUNS, "suns"),
            (lights.lamps, MAX_SCENE_LAMPS, "point and spot lights"),
            (
                lights.shadowed,
                MAX_SCENE_SHADOWED_LAMPS,
                "point and spot lights that cast shadows",
            ),
        ] {
            if count > most as u64 {
                return Err(Failure::new(
                    Code::TooLarge,
                    format!(
                        "the scene holds {count} {what}, its own and those of the models whose lights load, each \
                         model's for each node that shows it, and a scene holds at most {most}"
                    ),
                    lights_hint,
                ));
            }
        }
        for (place, node) in node_places(&self.nodes) {
            if let (Some(animation), Some(hash)) = (&node.animation, node.model())
                && let Some(facts) = models.get(hash.as_str())
                && !facts.animation_names.contains(&animation.name)
            {
                let named: Vec<&str> = facts
                    .animation_names
                    .iter()
                    .filter(|name| !name.is_empty())
                    .map(String::as_str)
                    .collect();
                let has = if named.is_empty() {
                    "it names none".to_owned()
                } else {
                    format!("it names {}", named.join(", "))
                };
                return Err(bad(
                    format!(
                        "`{place}.animation.name` is `{}`, and the node's model has no animation of that name: {has}",
                        animation.name
                    ),
                    "name one of the model's animations, as `canvas board get` lists them in its models' \
                     `animation_names`",
                ));
            }
        }
        let bounds = nodes_bounds_with(&self.nodes, models, grown);
        if bounds.is_some_and(|bounds| {
            bounds
                .as_flattened()
                .iter()
                .any(|number| !number.is_finite())
        }) {
            return Err(bad(
                "the scene's nodes put what they show where no number reaches",
                "give its nodes a smaller `move` or `scale`",
            ));
        }
        Ok(bounds)
    }

    /// Where its camera is, drawn `aspect` times as wide as high, framing `bounds` where its camera leaves a field
    /// out, or names a value of the board's state ([`pose`]).
    pub fn pose(&self, bounds: Option<Bounds>, aspect: f64) -> Pose {
        let camera = self
            .camera
            .as_ref()
            .map(|camera| camera.at(|_| None))
            .unwrap_or_default();
        pose(&camera, bounds, aspect)
    }
}

/// The failure of a board that would hold more than [`MAX_BOARD_SCENES`] scenes, [`Code::TooLarge`]: told of the
/// scene that takes it past them.
pub fn board_scenes_failure() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "the board would hold more than {MAX_BOARD_SCENES} scenes, the most a board holds, and this scene takes \
             it past them"
        ),
        "show more in one scene, which holds up to 1,000 nodes, remove a scene the board no longer needs, or put \
         the rest on a board of their own",
    )
}

/// The problem of a document that holds more than [`MAX_BOARD_SCENES`] scenes: told at the scene that takes it past
/// them, by its place among the document's items, such as `items[17]`. `items` are the document's items, each with
/// its place, its id and whether it is a scene. The canvas and the command line both check a document with it.
pub fn board_scenes_problem<'a>(
    items: impl IntoIterator<Item = (usize, &'a Id, bool)>,
) -> Option<crate::Problem> {
    items
        .into_iter()
        .filter(|(_, _, scene)| *scene)
        .nth(MAX_BOARD_SCENES)
        .map(|(index, id, _)| {
            crate::Problem::new(format!("items[{index}]"), Some(id), board_scenes_failure())
        })
}

/// The lights of a scene's nodes, its own and its models', as [`scene_lights`] counts them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SceneLights {
    /// Its suns.
    pub suns: u64,
    /// Its point and spot lights.
    pub lamps: u64,
    /// Its point and spot lights that cast shadows.
    pub shadowed: u64,
}

/// The lights of `nodes`, `models` the facts of each model by its hash: each light node, and the lights of each model
/// node whose own lights load ([`SceneNode::model_lights`]), as many as its model's scene instances
/// ([`ModelFacts::suns`], [`ModelFacts::point_lights`], [`ModelFacts::spot_lights`]), its point and spot lights
/// casting shadows when it says so.
pub fn scene_lights(nodes: &[SceneNode], models: &BTreeMap<String, ModelFacts>) -> SceneLights {
    let mut lights = SceneLights::default();
    walk_nodes(nodes, &mut |node| match &node.geometry {
        NodeGeometry::Light(LightKind::Sun) => lights.suns += 1,
        NodeGeometry::Light(_) => {
            lights.lamps += 1;
            if node.casts_shadows() {
                lights.shadowed += 1;
            }
        }
        NodeGeometry::Model(hash) => {
            if let Some(shadows) = node.model_lights()
                && let Some(facts) = models.get(hash.as_str())
            {
                let lamps = facts.point_lights.saturating_add(facts.spot_lights);
                lights.suns = lights.suns.saturating_add(facts.suns);
                lights.lamps = lights.lamps.saturating_add(lamps);
                if shadows {
                    lights.shadowed = lights.shadowed.saturating_add(lamps);
                }
            }
        }
        _ => {}
    });
    lights
}

/// How many triangles `nodes` draw with their models, `models` the facts of each by its hash: each model's
/// [`ModelFacts::triangles`] for each node that shows it, its groups' nodes included.
pub fn drawn_triangles(nodes: &[SceneNode], models: &BTreeMap<String, ModelFacts>) -> u64 {
    let mut triangles = 0_u64;
    walk_nodes(nodes, &mut |node| {
        if let Some(facts) = node.model().and_then(|hash| models.get(hash.as_str())) {
            triangles = triangles.saturating_add(facts.triangles);
        }
    });
    triangles
}

/// The hint of a board whose scenes' models cost more together than a board's take.
const FEWER_MODELS_HINT: &str = "show fewer or smaller models on this board, or put the rest of its scenes on a \
                                 board of their own";

/// The failure of a board whose scenes show models that take `decoded` bytes together as the loader reads them, each
/// distinct model once, past [`MAX_BOARD_DECODED`], [`Code::TooLarge`]. The canvas also gives it as soon as the models
/// a call has read pass the cap, before it reads another: a board that holds them all is refused anyway.
pub fn board_decoded_failure(decoded: u64) -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "the board's scenes show models that take {decoded} bytes as the canvas reads them, each model once, and \
             a board's take at most {MAX_BOARD_DECODED}"
        ),
        FEWER_MODELS_HINT,
    )
}

/// The first of a board's scenes, `scenes` in their order, each with its key, its nodes and the facts of each model
/// they show by its hash, that takes the board past what its scenes cost together, [`Code::TooLarge`]: the bytes its
/// models take as the loader reads them past [`MAX_BOARD_DECODED`] and their images' pixels past [`MAX_BOARD_PIXELS`],
/// each distinct model of the board once, as the canvas holds it once; the triangles its scenes draw past
/// [`MAX_BOARD_TRIANGLES`], as [`drawn_triangles`] counts them; and its point and spot lights that cast shadows past
/// [`MAX_BOARD_SHADOWED_LAMPS`], its scenes' own and those of their models whose lights load casting shadows, as
/// [`scene_lights`] counts them. Each of its scenes may render in the same frame, as the window shows the board or a
/// snapshot takes it.
pub fn board_costs_past<'a, K>(
    scenes: impl IntoIterator<Item = (K, &'a [SceneNode], &'a BTreeMap<String, ModelFacts>)>,
) -> Option<(K, Failure)> {
    let mut held: BTreeSet<&'a str> = BTreeSet::new();
    let (mut decoded, mut pixels, mut triangles, mut shadowed) = (0_u64, 0_u64, 0_u64, 0_u64);
    let past = |what: String, hint: &str| Failure::new(Code::TooLarge, what, hint);
    for (key, nodes, models) in scenes {
        walk_nodes(nodes, &mut |node| {
            if let NodeGeometry::Model(hash) = &node.geometry
                && let Some(facts) = models.get(hash.as_str())
            {
                triangles = triangles.saturating_add(facts.triangles);
                if held.insert(hash.as_str()) {
                    decoded = decoded.saturating_add(facts.decoded);
                    pixels = pixels.saturating_add(facts.pixels);
                }
            }
        });
        shadowed = shadowed.saturating_add(scene_lights(nodes, models).shadowed);
        let failure = if decoded > MAX_BOARD_DECODED {
            board_decoded_failure(decoded)
        } else if pixels > MAX_BOARD_PIXELS {
            past(
                format!(
                    "the board's scenes show models whose images hold {pixels} pixels, each model once, and a \
                     board's hold at most {MAX_BOARD_PIXELS}"
                ),
                FEWER_MODELS_HINT,
            )
        } else if triangles > MAX_BOARD_TRIANGLES {
            past(
                format!(
                    "the board's scenes draw {triangles} triangles with their models, each model's for each node \
                     that shows it, and a board's draw at most {MAX_BOARD_TRIANGLES}"
                ),
                FEWER_MODELS_HINT,
            )
        } else if shadowed > MAX_BOARD_SHADOWED_LAMPS as u64 {
            past(
                format!(
                    "the board's scenes hold {shadowed} point and spot lights that cast shadows, their models' \
                     among them, and a board's hold at most {MAX_BOARD_SHADOWED_LAMPS}"
                ),
                "let suns cast the shadows, or give more lamps `\"shadows\": false` and fewer models' lights \
                 `{\"shadows\": true}`",
            )
        } else {
            continue;
        };
        return Some((key, failure));
    }
    None
}

/// What `nodes` show together, as [`Scene::bounds`] says.
pub fn nodes_bounds(nodes: &[SceneNode], models: &BTreeMap<String, ModelFacts>) -> Option<Bounds> {
    nodes_bounds_with(nodes, models, &|_| None)
}

/// What `nodes` show together, as [`nodes_bounds`] says, with the bounds `grown` gives of each node the canvas grows,
/// round its node's origin, at rest (M6): none for one it gives none of, which then counts for none.
pub fn nodes_bounds_with(
    nodes: &[SceneNode],
    models: &BTreeMap<String, ModelFacts>,
    grown_bounds: &dyn Fn(&SceneNode) -> Option<Bounds>,
) -> Option<Bounds> {
    let mut together: Option<Bounds> = None;
    walk_placed(nodes, &IDENTITY, &mut |node, matrix| {
        let shows = match &node.geometry {
            NodeGeometry::Model(hash) => models.get(hash.as_str()).map(|facts| facts.bounds),
            geometry if geometry.is_grown() => grown_bounds(node),
            geometry => solid_bounds(geometry),
        };
        if let Some(shows) = shows {
            for corner in corners(&shows) {
                together = Some(grown(together, transformed(matrix, corner)));
            }
        }
    });
    together
}

/// The bounds of a solid round its node's origin; none for anything but a solid.
pub fn solid_bounds(geometry: &NodeGeometry) -> Option<Bounds> {
    let half = |side: f64| side / 2.0;
    Some(match *geometry {
        NodeGeometry::Box([w, h, d]) => {
            [[-half(w), -half(h), -half(d)], [half(w), half(h), half(d)]]
        }
        NodeGeometry::Sphere(r) => [[-r; 3], [r; 3]],
        NodeGeometry::Cylinder([r, h]) | NodeGeometry::Cone([r, h]) => {
            [[-r, -half(h), -r], [r, half(h), r]]
        }
        NodeGeometry::Plane([w, d]) => [[-half(w), 0.0, -half(d)], [half(w), 0.0, half(d)]],
        _ => return None,
    })
}

/// Visits every node of `nodes` with the matrix that places it, through its groups' from `parent`, groups before what
/// they hold.
fn walk_placed<'a>(
    nodes: &'a [SceneNode],
    parent: &Matrix,
    visit: &mut impl FnMut(&'a SceneNode, &Matrix),
) {
    for node in nodes {
        let matrix = times(parent, &node_matrix(node));
        visit(node, &matrix);
        walk_placed(node.held(), &matrix, visit);
    }
}

/// Whether `node`, at `place`, inside `depth` groups whose scales come to `scaled` on each axis, keeps its rules, and
/// those of the nodes it holds, counting its id, its suns, its lamps and those that cast shadows into `tally`.
fn check_node(
    node: &SceneNode,
    place: &str,
    (depth, scaled): (usize, [f64; 3]),
    tally: &mut Tally,
) -> Result<(), Failure> {
    let called = node.geometry.called();
    let takes = node.geometry.takes();
    if let Some((field, _)) = node
        .fields()
        .iter()
        .skip(4)
        .find(|(field, given)| *given && !takes.contains(field))
    {
        return Err(bad(
            format!("`{place}.{field}` is given, and a {called} takes no `{field}`"),
            node_field_hint(field),
        ));
    }
    if let Some(id) = &node.id
        && !tally.ids.insert(id.to_string())
    {
        return Err(bad(
            format!("`{place}.id` is `{id}`, which an earlier node of the scene gives too"),
            "give each node its own id, its groups' nodes included, or leave it out",
        ));
    }
    if let Some(at) = &node.at {
        let given: Vec<f64> = at.iter().filter_map(CameraValue::given).collect();
        check_numbers(&format!("{place}.move"), &given)?;
    }
    if let Some(turn) = &node.turn {
        check_numbers(&format!("{place}.turn"), &turn.numbers())?;
    }
    if let Some(scale) = &node.scale {
        check_numbers(&format!("{place}.scale"), &scale.numbers())?;
    }
    let own = node.scale_factors();
    let scaled = [0, 1, 2].map(|axis| scaled[axis] * own[axis]);
    if let Some(axis) =
        (0..3).find(|&axis| !(MIN_SCENE_SCALE..=MAX_SCENE_SCALE).contains(&scaled[axis].abs()))
    {
        return Err(bad(
            format!(
                "`{place}` ends up scaled by {} along {}, its own scale times its groups', and a node's scale \
                 comes to {MIN_SCENE_SCALE:e} to {MAX_SCENE_SCALE:e} in magnitude along each axis",
                scaled[axis],
                ["x", "y", "z"][axis]
            ),
            "give the node and its groups scales nearer 1, a negative one to mirror; to hide a node, leave it out",
        ));
    }
    if let Some(color) = &node.color {
        check_color(&format!("{place}.color"), color)?;
    }
    for (field, number) in [("roughness", node.roughness), ("metallic", node.metallic)] {
        if let Some(number) = number
            && !(0.0..=1.0).contains(&number)
        {
            return Err(bad(
                format!("`{place}.{field}` is {number}, and a solid's {field} is 0 to 1"),
                "give `roughness` from 0, a mirror, to 1, matte, and `metallic` from 0, not metal, to 1, metal",
            ));
        }
    }
    if let Some(strength) = node.strength.as_ref().and_then(CameraValue::given) {
        check_numbers(&format!("{place}.strength"), &[strength])?;
        if strength < 0.0 {
            return Err(bad(
                format!("`{place}.strength` is {strength}, and a light's strength is at least 0"),
                "give a light's strength as a factor of the neutral light of its kind: 1 for the neutral light, 0 \
                 for none",
            ));
        }
    }
    if let Some(range) = node.range {
        check_numbers(&format!("{place}.range"), &[range])?;
        if range <= 0.0 {
            return Err(bad(
                format!("`{place}.range` is {range}, and a light's range is above 0"),
                "give how far the light reaches in metres, or leave it out for 20",
            ));
        }
    }
    if let Some(angle) = node.angle
        && !(angle > 0.0 && angle <= 90.0)
    {
        return Err(bad(
            format!(
                "`{place}.angle` is {angle}, and a spot light's angle is above 0 to 90 degrees"
            ),
            "give the angle from the spot light's axis to the edge of its cone, in degrees, or leave it out for 30",
        ));
    }
    if let Some(aim) = &node.aim {
        check_numbers(&format!("{place}.aim"), aim)?;
        if node.turn.is_some() {
            return Err(bad(
                format!("`{place}` gives both `turn` and `aim`, and a light's `aim` turns it"),
                "give `aim`, the point the light shines at, or `turn`, and not both",
            ));
        }
        // A name of the board's state counts as 0 here, where the light stands as it was put.
        let at = node.place();
        if (0..3).all(|axis| (aim[axis] - at[axis]).abs() < 1e-9) {
            return Err(bad(
                format!("`{place}.aim` is where the light stands, which gives it no way to shine"),
                "aim the light at a point away from its `move`",
            ));
        }
    }
    check_moving(node, place)?;
    crate::grown::check_grown(node, place)?;
    let at = format!("{place}.{}", node.geometry.key());
    let positive = |numbers: &[f64], what: &str, hint: &str| -> Result<(), Failure> {
        check_numbers(&at, numbers)?;
        if numbers.iter().any(|number| *number <= 0.0) {
            return Err(bad(
                format!("`{at}` is {numbers:?}, and {what} above 0"),
                hint,
            ));
        }
        Ok(())
    };
    match &node.geometry {
        NodeGeometry::Model(_)
        | NodeGeometry::Avatar(_)
        | NodeGeometry::Plant(_)
        | NodeGeometry::Building(_)
        | NodeGeometry::Terrain(_) => {}
        NodeGeometry::Box(sides) => positive(
            sides,
            "a box's sides are",
            "give a box as [w, h, d], its sides along x, y and z in metres",
        )?,
        NodeGeometry::Sphere(radius) => positive(
            std::slice::from_ref(radius),
            "a sphere's radius is",
            "give a sphere as its radius in metres",
        )?,
        NodeGeometry::Cylinder(two) | NodeGeometry::Cone(two) => positive(
            two,
            "its radius and its height are",
            "give a cylinder or a cone as [r, h], its radius and its height along y in metres",
        )?,
        NodeGeometry::Plane(two) => positive(
            two,
            "a plane's width and depth are",
            "give a plane as [w, d], its sides along x and z in metres",
        )?,
        NodeGeometry::Light(kind) => {
            let (count, most, what) = match kind {
                LightKind::Sun => (&mut tally.suns, MAX_SCENE_SUNS, "suns"),
                LightKind::Point | LightKind::Spot => {
                    (&mut tally.lamps, MAX_SCENE_LAMPS, "point and spot lights")
                }
            };
            *count += 1;
            if *count > most {
                return Err(Failure::new(
                    Code::TooLarge,
                    format!(
                        "`{place}` is one of {count} {what} in the scene, and a scene holds at most {most}"
                    ),
                    "light the scene with fewer lights: one sun and a few point lights light most scenes",
                ));
            }
            if *kind != LightKind::Sun && node.casts_shadows() {
                tally.shadowed += 1;
                if tally.shadowed > MAX_SCENE_SHADOWED_LAMPS {
                    return Err(Failure::new(
                        Code::TooLarge,
                        format!(
                            "`{place}` is one of {} point and spot lights that cast shadows in the scene, and a \
                             scene holds at most {MAX_SCENE_SHADOWED_LAMPS}",
                            tally.shadowed
                        ),
                        "let a sun cast the scene's shadows, or give the other lamps `\"shadows\": false`",
                    ));
                }
            }
        }
        NodeGeometry::Group(nodes) => {
            if depth >= MAX_GROUP_DEPTH {
                return Err(bad(
                    format!(
                        "`{place}` is a group inside {depth} groups, and groups go at most {MAX_GROUP_DEPTH} deep"
                    ),
                    "hold the scene's nodes in fewer groups inside one another",
                ));
            }
            for (index, inner) in nodes.iter().enumerate() {
                check_node(inner, &format!("{at}[{index}]"), (depth + 1, scaled), tally)?;
            }
        }
    }
    Ok(())
}

/// Whether what moves `node`, at `place`, keeps its rules (canvas #56): a node with a `do` or a `drag` gives an `id`,
/// which a click names; its `do` as an item's ([`crate::action::check_actions`]), at `<place>.do`; a node that a drag
/// moves gives its `move` as three names of the board's state, which the drag writes; and an animation names one, of
/// at most [`MAX_LABEL_BYTES`]. Each fault is [`Code::BadContent`] at its place, but an action's, which has its own.
fn check_moving(node: &SceneNode, place: &str) -> Result<(), Failure> {
    let clicked = !node.actions.is_empty() || node.drag == Some(true);
    if clicked && node.id.is_none() {
        let field = if node.actions.is_empty() {
            "drag"
        } else {
            "do"
        };
        return Err(bad(
            format!(
                "`{place}` gives `{field}` and no `id`, and a node a click or a drag reaches gives one"
            ),
            "give the node an `id`, unique in the item, which the click's event names as its `node`",
        ));
    }
    if !node.actions.is_empty() {
        crate::action::check_actions(&format!("{place}.do"), &node.actions)?;
    }
    if node.drag == Some(true) && node.dragged_names().is_none() {
        return Err(bad(
            format!(
                "`{place}.drag` is true, and a node a drag moves gives its `move` as three names of the board's \
                 state, which the drag writes"
            ),
            "give the node `\"move\": [\"x\", \"y\", \"z\"]`, three numbers the board's `state` declares, or leave \
             `drag` out",
        ));
    }
    if let Some(animation) = &node.animation
        && (animation.name.is_empty() || animation.name.len() > MAX_LABEL_BYTES)
    {
        return Err(bad(
            format!(
                "`{place}.animation.name` holds {} bytes, and an animation's name holds 1 to {MAX_LABEL_BYTES}",
                animation.name.len()
            ),
            "name one of the model's animations, as `canvas board get` lists them in its models' `animation_names`",
        ));
    }
    Ok(())
}

/// What to do about a field a node's geometry does not take.
fn node_field_hint(field: &str) -> &'static str {
    match field {
        "do" | "drag" => {
            "`do` and `drag` are a model's, a solid's or a group's, which a click reaches: leave them out of a light"
        }
        "animation" => {
            "`animation` plays a model's own animation or an avatar's motion: leave it out of other nodes"
        }
        "color" => {
            "`color` is a solid's, a light's, a plant's, a building's or a terrain's: leave it out of a model, an \
             avatar or a group"
        }
        "roughness" | "metallic" | "unlit" => {
            "`roughness`, `metallic` and `unlit` are the surface of a solid, a plant, a building or a terrain: leave \
             them out of other nodes"
        }
        "texture" => {
            "`texture` is the surface of a solid, a plant, a building or a terrain: leave it out of other nodes"
        }
        "strength" => "`strength` is a light's: leave it out of other nodes",
        "shadows" => {
            "`shadows` is a light's: leave it out of other nodes, and give a model's own lights shadows with \
             `\"lights\": {\"shadows\": true}`"
        }
        "range" => "`range` is a point or a spot light's: leave it out of other nodes",
        "angle" => "`angle` is a spot light's cone: leave it out of other nodes",
        "lights" => "`lights` loads a model's own lights: leave it out of other nodes",
        _ => "`aim` is the point a sun or a spot light shines at: leave it out of other nodes",
    }
}

/// Whether `color`, at `place`, names a colour.
fn check_color(place: &str, color: &str) -> Result<(), Failure> {
    if Color::parse(color).is_some() {
        return Ok(());
    }
    Err(bad(
        format!("`{place}` is `{color}`, which names no colour"),
        "name a colour the canvas shades for its theme, such as `gray`, or give #rrggbb in hexadecimal digits, drawn \
         as given",
    ))
}

/// Where a scene's camera is, its numbers `camera` as a pass has them, drawn `aspect` times as wide as high: each
/// number it has, and for each it has not the framing of `bounds`: the target at their centre, the distance at which
/// the sphere round them fills the narrower of the two fields of view, yaw [`SCENE_YAW`], pitch [`SCENE_PITCH`] and
/// field of view [`SCENE_FOV`]. A scene with no bounds is framed as a box of a metre round the origin. A number of the
/// board's state may be any number, so each is held where a camera can be: the pitch within [`MAX_PITCH`] each way,
/// the distance from [`MIN_DISTANCE`], the field of view within [`FOV_RANGE`] and every number to
/// [`MAX_SCENE_NUMBER`]; one that is not finite is the framing's.
pub fn pose(camera: &CameraAt, bounds: Option<Bounds>, aspect: f64) -> Pose {
    let finite = |number: Option<f64>| {
        number
            .filter(|number| number.is_finite())
            .map(|number| number.clamp(-MAX_SCENE_NUMBER, MAX_SCENE_NUMBER))
    };
    let (centre, radius) = sphere_of(bounds);
    let fov = finite(camera.fov)
        .unwrap_or(SCENE_FOV)
        .clamp(FOV_RANGE[0], FOV_RANGE[1]);
    let half = (fov.to_radians() / 2.0).tan();
    // The horizontal field is narrower than the vertical one in a view taller than wide.
    let narrower = half.min(half * aspect.max(f64::MIN_POSITIVE)).atan();
    let framing = (radius.max(1e-3) / narrower.sin()).min(MAX_SCENE_NUMBER);
    let mut target = centre;
    for (element, given) in target.iter_mut().zip(camera.target) {
        if let Some(given) = finite(given) {
            *element = given;
        }
    }
    Pose {
        yaw: finite(camera.yaw).unwrap_or(SCENE_YAW),
        pitch: finite(camera.pitch)
            .unwrap_or(SCENE_PITCH)
            .clamp(-MAX_PITCH, MAX_PITCH),
        distance: finite(camera.distance).unwrap_or(framing).max(MIN_DISTANCE),
        target,
        fov,
    }
}

/// The centre of `bounds` and the radius of the sphere round them; a box of a metre round the origin's for none.
pub fn sphere_of(bounds: Option<Bounds>) -> ([f64; 3], f64) {
    let [low, high] = bounds.unwrap_or([[-0.5; 3], [0.5; 3]]);
    let centre = [
        (low[0] + high[0]) / 2.0,
        (low[1] + high[1]) / 2.0,
        (low[2] + high[2]) / 2.0,
    ];
    let radius =
        ((high[0] - low[0]).powi(2) + (high[1] - low[1]).powi(2) + (high[2] - low[2]).powi(2))
            .sqrt()
            / 2.0;
    (centre, radius)
}

/// Where a scene's ground lies: its centre, under the centre of `bounds`, at the height its `ground` gives or their
/// lowest y, and its radius, as given or [`GROUND_REACH`] times the radius round them; none for a scene whose ground
/// is `false`.
pub fn ground_disc(ground: Option<&Ground>, bounds: Option<Bounds>) -> Option<([f64; 3], f64)> {
    let given = match ground {
        Some(Ground::None) => return None,
        Some(Ground::Disc(disc)) => disc.clone(),
        None => GroundDisc::default(),
    };
    let (centre, radius) = sphere_of(bounds);
    let lowest = bounds.map_or(-0.5, |[low, _]| low[1]);
    Some((
        [centre[0], given.y.unwrap_or(lowest), centre[2]],
        given
            .radius
            .unwrap_or(GROUND_REACH * radius.max(1e-3))
            .min(MAX_SCENE_NUMBER),
    ))
}

impl SceneCamera {
    /// Whether it keeps its rules, as [`Scene::check`] says, for the numbers it gives: a name is checked against the
    /// board's state, as a control's value is ([`SceneCamera::shows`]).
    fn check(&self) -> Result<(), Failure> {
        let hint = "give the camera's `yaw` and `pitch` in degrees, its `distance` from its `target` [x, y, z], \
                    and its vertical `fov` in degrees, each a number or the name of a number of the board's state; \
                    leave out what the scene's bounds should frame";
        let number = |field: CameraField| match self.value(field) {
            Some(CameraValue::Number(number)) => Some(*number),
            _ => None,
        };
        for field in CAMERA_FIELDS {
            if let Some(number) = number(field) {
                check_numbers(&format!("content.camera.{}", field.place()), &[number])?;
            }
        }
        if let Some(fov) = self.fov {
            check_numbers("content.camera.fov", &[fov])?;
        }
        if let Some(pitch) = number(CameraField::Pitch)
            && pitch.abs() > MAX_PITCH
        {
            return Err(bad(
                format!(
                    "`content.camera.pitch` is {pitch}, and a camera's pitch is -{MAX_PITCH} to {MAX_PITCH}"
                ),
                hint,
            ));
        }
        if let Some(distance) = number(CameraField::Distance)
            && distance <= 0.0
        {
            return Err(bad(
                format!(
                    "`content.camera.distance` is {distance}, and a camera's distance is above 0"
                ),
                hint,
            ));
        }
        if let Some(fov) = self.fov
            && !(FOV_RANGE[0]..=FOV_RANGE[1]).contains(&fov)
        {
            return Err(bad(
                format!(
                    "`content.camera.fov` is {fov}, and a camera's field of view is {} to {} degrees",
                    FOV_RANGE[0], FOV_RANGE[1]
                ),
                hint,
            ));
        }
        Ok(())
    }
}

/// The failure for a fault of a scene or a model, [`Code::BadContent`].
fn bad(message: impl Into<String>, hint: impl Into<String>) -> Failure {
    Failure::new(Code::BadContent, message, hint)
}

/// Whether each of `numbers`, at `place`, is finite and at most [`MAX_SCENE_NUMBER`] in magnitude.
fn check_numbers(place: &str, numbers: &[f64]) -> Result<(), Failure> {
    match numbers
        .iter()
        .find(|number| !number.is_finite() || number.abs() > MAX_SCENE_NUMBER)
    {
        None => Ok(()),
        Some(number) => Err(bad(
            format!(
                "`{place}` holds {number}, and a scene's numbers are at most 1,000,000 in magnitude"
            ),
            "give a scene's places in metres, and its turns in degrees",
        )),
    }
}

/// A 4 by 4 matrix, column after column, as glTF writes one.
type Matrix = [f64; 16];

/// The matrix that changes nothing.
const IDENTITY: Matrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// `a` times `b`: `b` applied first.
fn times(a: &Matrix, b: &Matrix) -> Matrix {
    let mut product = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            product[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
        }
    }
    product
}

/// The point `point` through `matrix`.
fn transformed(matrix: &Matrix, [x, y, z]: [f64; 3]) -> [f64; 3] {
    let at =
        |row: usize| matrix[row] * x + matrix[4 + row] * y + matrix[8 + row] * z + matrix[12 + row];
    [at(0), at(1), at(2)]
}

/// The matrix of a translation, a rotation as the quaternion `[x, y, z, w]`, and a scale, applied scale first.
fn trs(translation: [f64; 3], [x, y, z, w]: [f64; 4], scale: [f64; 3]) -> Matrix {
    let [sx, sy, sz] = scale;
    [
        (1.0 - 2.0 * (y * y + z * z)) * sx,
        2.0 * (x * y + z * w) * sx,
        2.0 * (x * z - y * w) * sx,
        0.0,
        2.0 * (x * y - z * w) * sy,
        (1.0 - 2.0 * (x * x + z * z)) * sy,
        2.0 * (y * z + x * w) * sy,
        0.0,
        2.0 * (x * z + y * w) * sz,
        2.0 * (y * z - x * w) * sz,
        (1.0 - 2.0 * (x * x + y * y)) * sz,
        0.0,
        translation[0],
        translation[1],
        translation[2],
        1.0,
    ]
}

/// The quaternion `[x, y, z, w]` of a turn of `degrees` about x, then y, then z, each about the parent's axes.
pub fn turn_quaternion(degrees: [f64; 3]) -> [f64; 4] {
    let half = |angle: f64| (angle.to_radians() / 2.0).sin_cos();
    let (sx, cx) = half(degrees[0]);
    let (sy, cy) = half(degrees[1]);
    let (sz, cz) = half(degrees[2]);
    // z times y times x: x applied first.
    [
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
        cx * cy * cz + sx * sy * sz,
    ]
}

/// The matrix of a node's `move`, `turn` and `scale`. A light's `aim` turns it too, but a light shows nothing, so it
/// counts for no bounds.
fn node_matrix(node: &SceneNode) -> Matrix {
    trs(
        node.place(),
        turn_quaternion(node.turn_degrees()),
        node.scale_factors(),
    )
}

/// The eight corners of `bounds`.
fn corners([low, high]: &Bounds) -> impl Iterator<Item = [f64; 3]> + '_ {
    (0..8).map(move |bits| {
        let pick = |axis: usize| {
            if bits & (1 << axis) == 0 {
                low[axis]
            } else {
                high[axis]
            }
        };
        [pick(0), pick(1), pick(2)]
    })
}

/// `bounds`, or none, grown to hold `point`; a number that is none, NaN, stays one, where `min` and `max` would pass
/// it over.
fn grown(bounds: Option<Bounds>, point: [f64; 3]) -> Bounds {
    let [mut low, mut high] = bounds.unwrap_or([point, point]);
    let either = |one: f64, other: f64, pick: fn(f64, f64) -> f64| {
        if one.is_nan() || other.is_nan() {
            f64::NAN
        } else {
            pick(one, other)
        }
    };
    for axis in 0..3 {
        low[axis] = either(low[axis], point[axis], f64::min);
        high[axis] = either(high[axis], point[axis], f64::max);
    }
    [low, high]
}

/// A model file's format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFormat {
    /// A GLB, binary glTF: its JSON and its buffer in one file.
    Glb,
    /// A glTF, its JSON alone, its buffers and images in `data:` URIs or in files of the store ([`ModelFile`]).
    Gltf,
}

impl ModelFormat {
    /// Its extension, which the canvas's loader reads the model by.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Glb => "glb",
            Self::Gltf => "gltf",
        }
    }
}

/// A file of the canvas's store that a model's glTF names in a buffer's or an image's `uri`, by its store name: the
/// content's hash and the extension of its use, `<hash>.bin` for a buffer, `<hash>.png` or `<hash>.jpg` for an image.
/// The canvas's loader resolves such a name against the model's own, `store://<hash>.gltf`, so that it reads the file
/// from the store as it reads the model, and reads an image by the type its extension says. The command line puts the
/// files a `.gltf` names beside it and writes their store names in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelFile {
    /// A buffer's bytes, `<hash>.bin`.
    Buffer,
    /// An image, `<hash>.png` or `<hash>.jpg`, of the format its extension says.
    Image(ImageFormat),
}

impl ModelFile {
    /// Its extension in a store name.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Buffer => "bin",
            Self::Image(ImageFormat::Png) => "png",
            Self::Image(ImageFormat::Jpeg) => "jpg",
        }
    }

    /// The store name of the content `hash` in this use: `<hash>.bin`, `<hash>.png` or `<hash>.jpg`.
    pub fn name(self, hash: &ContentHash) -> String {
        format!("{hash}.{}", self.extension())
    }

    /// The content and the use a store name `name` gives, exactly as [`ModelFile::name`] writes one; none for any other
    /// text, a path, a URL or a hash in capitals among them.
    pub fn read(name: &str) -> Option<(ContentHash, Self)> {
        let (stem, extension) = name.split_once('.')?;
        let used = [
            Self::Buffer,
            Self::Image(ImageFormat::Png),
            Self::Image(ImageFormat::Jpeg),
        ]
        .into_iter()
        .find(|used| used.extension() == extension)?;
        Some((ContentHash::new(stem).ok()?, used))
    }

    /// The media type of an image of this use, as a `mimeType` names it; none for a buffer.
    fn media(self) -> Option<&'static str> {
        match self {
            Self::Buffer => None,
            Self::Image(format) => IMAGE_TYPES
                .iter()
                .find(|(_, of)| *of == format)
                .map(|(media, _)| *media),
        }
    }
}

/// Where [`read_model`] finds a file of the store its model names ([`ModelFile`]): the file's bytes, none when the
/// lookup lacks it, or the failure that kept it from reading it. The canvas gives its store; the command line, which
/// checks a model before it puts it, the files beside the model it read.
pub type ModelFiles<'a> = dyn FnMut(&ContentHash) -> Result<Option<Vec<u8>>, Failure> + 'a;

/// The lookup of a caller that holds no file for a model, such as one that checks a GLB or a glTF from stdin: every
/// file a model names is lacking.
pub fn no_files(_: &ContentHash) -> Result<Option<Vec<u8>>, Failure> {
    Ok(None)
}

/// What a model file says of itself, read as it is put ([`read_model`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFacts {
    /// Its format.
    pub format: ModelFormat,
    /// Its length in bytes.
    pub size: u64,
    /// The glTF scene the canvas shows of it: its default scene, or its first.
    pub scene: u64,
    /// How many triangles that scene draws, each node's mesh counted as often as nodes show it.
    pub triangles: u64,
    /// How many entities that scene spawns: one for each node, one for each primitive of a node's mesh, and one for
    /// each light a node names.
    pub entities: u64,
    /// How many images it holds.
    pub images: u64,
    /// How many pixels its images hold together, as their headers say, each image counted once; 0 for a model of no
    /// image, and in a fact kept before the canvas read it.
    #[serde(default)]
    pub pixels: u64,
    /// How many bytes its accessors take as the loader reads them, with the bytes of a GLB's binary chunk, of the files
    /// it names, its morph targets', its animations' keyframes' and its nodes' paths of names, as [`MAX_MODEL_DECODED`]
    /// counts them; 0 in a fact kept before the canvas counted them.
    #[serde(default)]
    pub decoded: u64,
    /// How many animations it holds.
    pub animations: u64,
    /// The name of each of its animations, in the file's order, an animation without one as an empty string (canvas
    /// #56): what a model node's `animation` names. Left out for a model of no animation, and empty in a fact kept
    /// before the canvas read them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animation_names: Vec<String>,
    /// What that scene shows: its least and greatest corner, `[[x, y, z], [x, y, z]]`.
    pub bounds: Bounds,
    /// How many suns, its `KHR_lights_punctual` lights of the type `directional`, that scene instances through its
    /// nodes, which load where a model node's `lights` says ([`ModelLights`]); 0 in a fact kept before the canvas
    /// counted them.
    #[serde(default)]
    pub suns: u64,
    /// How many point lights that scene instances, as [`ModelFacts::suns`] counts suns.
    #[serde(default)]
    pub point_lights: u64,
    /// How many spot lights that scene instances, as [`ModelFacts::suns`] counts suns.
    #[serde(default)]
    pub spot_lights: u64,
}

impl ModelFacts {
    /// How many lights its scene instances, of every kind.
    pub fn lights(&self) -> u64 {
        self.suns
            .saturating_add(self.point_lights)
            .saturating_add(self.spot_lights)
    }
}

/// The first four bytes of a GLB.
const GLB_MAGIC: &[u8; 4] = b"glTF";

/// The type of a GLB's JSON chunk.
const JSON_CHUNK: u32 = 0x4E4F_534A;

/// The type of a GLB's binary chunk.
const BIN_CHUNK: u32 = 0x004E_4942;

/// The hint of a model that names a file beside it by other than its store name, or whose buffer or image the file
/// does not hold.
const ONE_FILE_HINT: &str = "give the command line the .gltf with its files beside it, which it puts and names by \
                             their store names, or pack it into one GLB: Blender's glTF Binary (.glb) export, or \
                             `gltf-transform copy model.gltf model.glb`";

/// The hint of a model that names a file of the store the lookup lacks.
const PUT_FILE_HINT: &str = "put the file first, with `content_put`, which keeps any bytes: the command line does so \
                             for a .gltf whose files are beside it, in its folder";

/// The hint of a model past a cap of its size.
const DECIMATE_HINT: &str =
    "decimate it first, such as with Blender's Decimate modifier or `gltf-transform simplify`";

/// The hint of a model whose image is in a format the canvas does not read, or that holds a texture only in one.
const IMAGE_HINT: &str = "export the model with its images as PNG or JPEG, such as with Blender's glTF Binary (.glb) \
                          export, its Images set to Automatic or JPEG";

/// The hint of a model whose images are past an image's caps.
const IMAGE_SIZE_HINT: &str = "scale its images down, such as with `gltf-transform resize model.glb small.glb --width \
                               4096 --height 4096`: a model's images are at most 16,384 pixels a side and 50,000,000 \
                               together";

/// What a model's JSON gives that the canvas reads: the rest is the loader's.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Gltf {
    asset: Asset,
    #[serde(default)]
    extensions_required: Vec<String>,
    scene: Option<usize>,
    #[serde(default)]
    scenes: Vec<GltfScene>,
    #[serde(default)]
    nodes: Vec<GltfNode>,
    #[serde(default)]
    meshes: Vec<Mesh>,
    #[serde(default)]
    accessors: Vec<Accessor>,
    #[serde(default)]
    buffer_views: Vec<BufferView>,
    #[serde(default)]
    buffers: Vec<Buffer>,
    #[serde(default)]
    images: Vec<GltfImage>,
    #[serde(default)]
    textures: Vec<Texture>,
    #[serde(default)]
    animations: Vec<Animation>,
    extensions: Option<RootExtensions>,
}

/// The extensions of a model's JSON the canvas reads: its punctual lights.
#[derive(Deserialize)]
struct RootExtensions {
    #[serde(rename = "KHR_lights_punctual")]
    lights: Option<PunctualLights>,
}

/// A model's `KHR_lights_punctual`: its lights, which its nodes name.
#[derive(Deserialize)]
struct PunctualLights {
    #[serde(default)]
    lights: Vec<PunctualLight>,
}

/// A light of a model's `KHR_lights_punctual`, as the loader reads it.
#[derive(Deserialize)]
struct PunctualLight {
    #[serde(rename = "type")]
    kind: PunctualType,
    color: Option<[f64; 3]>,
    intensity: Option<f64>,
    range: Option<f64>,
    spot: Option<SpotCone>,
}

/// A punctual light's type; any other name is one glTF does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PunctualType {
    Directional,
    Point,
    Spot,
    #[serde(other)]
    Other,
}

/// A spot light's cone, in radians from its axis.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpotCone {
    inner_cone_angle: Option<f64>,
    outer_cone_angle: Option<f64>,
}

/// An animation of a model: its channels, each a node's property it moves, and its samplers, each the accessors of
/// its keyframes' times and values.
#[derive(Deserialize)]
struct Animation {
    name: Option<String>,
    #[serde(default)]
    channels: Vec<Channel>,
    #[serde(default)]
    samplers: Vec<AnimationSampler>,
}

#[derive(Deserialize)]
struct Channel {
    sampler: usize,
    target: ChannelTarget,
}

#[derive(Deserialize)]
struct ChannelTarget {
    node: usize,
    path: AnimatedPath,
}

/// The property of a node an animation's channel moves; any other name is one the loader does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum AnimatedPath {
    Translation,
    Rotation,
    Scale,
    Weights,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct AnimationSampler {
    input: usize,
    output: usize,
    #[serde(default)]
    interpolation: Interpolation,
}

/// How an animation's sampler runs between its keyframes; any other name is one glTF does not have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Interpolation {
    #[default]
    Linear,
    Step,
    CubicSpline,
    #[serde(other)]
    Other,
}

/// The length of a text of a model's JSON, read without holding the text.
struct TextLength(u64);

impl<'de> Deserialize<'de> for TextLength {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;
        impl Visitor<'_> for Read {
            type Value = TextLength;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }
            fn visit_str<E: de::Error>(self, text: &str) -> Result<TextLength, E> {
                Ok(TextLength(u64::try_from(text.len()).unwrap_or(u64::MAX)))
            }
        }
        deserializer.deserialize_str(Read)
    }
}

/// The length of a list of a model's JSON, counted without holding its elements.
struct ListLength(u64);

impl<'de> Deserialize<'de> for ListLength {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        de::DeserializeSeed::deserialize(Counted(&[]), deserializer)
            .map(|(count, _)| ListLength(count))
    }
}

#[derive(Deserialize)]
struct Texture {
    source: Option<usize>,
}

#[derive(Deserialize)]
struct Asset {
    version: String,
}

#[derive(Deserialize)]
struct GltfScene {
    #[serde(default)]
    nodes: Vec<usize>,
}

#[derive(Deserialize)]
struct GltfNode {
    #[serde(default)]
    children: Vec<usize>,
    mesh: Option<usize>,
    matrix: Option<Matrix>,
    translation: Option<[f64; 3]>,
    rotation: Option<[f64; 4]>,
    scale: Option<[f64; 3]>,
    name: Option<TextLength>,
    extensions: Option<NodeExtensions>,
}

impl GltfNode {
    /// The light of the model's `KHR_lights_punctual` it names, if any.
    fn light(&self) -> Option<usize> {
        self.extensions
            .as_ref()
            .and_then(|extensions| extensions.light.as_ref())
            .map(|light| light.light)
    }
}

/// The extensions of a node the canvas reads: the light it names.
#[derive(Deserialize)]
struct NodeExtensions {
    #[serde(rename = "KHR_lights_punctual")]
    light: Option<NodeLight>,
}

#[derive(Deserialize)]
struct NodeLight {
    light: usize,
}

#[derive(Deserialize)]
struct Mesh {
    primitives: Vec<Primitive>,
    weights: Option<ListLength>,
}

#[derive(Deserialize)]
struct Primitive {
    attributes: BTreeMap<String, usize>,
    indices: Option<usize>,
    mode: Option<u32>,
    #[serde(default)]
    targets: Vec<BTreeMap<String, usize>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Accessor {
    buffer_view: Option<usize>,
    #[serde(default)]
    byte_offset: u64,
    component_type: u32,
    count: u64,
    #[serde(rename = "type")]
    of: String,
    min: Option<Vec<f64>>,
    max: Option<Vec<f64>>,
    sparse: Option<Sparse>,
}

/// The elements a sparse accessor changes, which the loader writes over its elements, or over zeros when it has no
/// buffer view.
#[derive(Deserialize)]
struct Sparse {
    count: u64,
    indices: SparseIndices,
    values: SparseValues,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparseIndices {
    buffer_view: usize,
    #[serde(default)]
    byte_offset: u64,
    component_type: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparseValues {
    buffer_view: usize,
    #[serde(default)]
    byte_offset: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BufferView {
    buffer: usize,
    #[serde(default)]
    byte_offset: u64,
    byte_length: u64,
    byte_stride: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Buffer {
    uri: Option<String>,
    byte_length: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GltfImage {
    uri: Option<String>,
    buffer_view: Option<usize>,
    mime_type: Option<String>,
}

/// How long the lists of a model's JSON are, counted without holding their elements ([`count_lists`]): each list of
/// [`MODEL_LISTS`] in its order, the primitives of all its meshes together, the children of all its nodes together, the
/// nodes all its scenes name together, and the channels and the samplers of all its animations together.
#[derive(Default)]
struct ListLengths {
    lists: [u64; MODEL_LISTS.len()],
    primitives: u64,
    children: u64,
    roots: u64,
    channels: u64,
    samplers: u64,
}

/// A key of the object a model's JSON is: which of [`MODEL_LISTS`] it names, if any.
struct ListKey(Option<usize>);

impl<'de> Deserialize<'de> for ListKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl Visitor<'_> for KeyVisitor {
            type Value = ListKey;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a key")
            }
            fn visit_str<E: de::Error>(self, key: &str) -> Result<ListKey, E> {
                Ok(ListKey(
                    MODEL_LISTS.iter().position(|(name, _)| *name == key),
                ))
            }
        }
        deserializer.deserialize_str(KeyVisitor)
    }
}

/// Which of the keys `0`, at most two, a key of an element of a list is, if any.
struct WhichKey(&'static [&'static str]);

impl<'de> de::DeserializeSeed<'de> for WhichKey {
    type Value = Option<usize>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<usize>, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for WhichKey {
    type Value = Option<usize>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E: de::Error>(self, key: &str) -> Result<Option<usize>, E> {
        Ok(self.0.iter().position(|named| *named == key))
    }
}

/// A list, counted: how many elements it holds, and, for each key `0` names, at most two, how many elements the lists
/// of that key of its elements hold together, each element an object.
struct Counted(&'static [&'static str]);

impl<'de> de::DeserializeSeed<'de> for Counted {
    type Value = (u64, [u64; 2]);
    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<(u64, [u64; 2]), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for Counted {
    type Value = (u64, [u64; 2]);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(u64, [u64; 2]), A::Error> {
        let (mut count, mut inner) = (0_u64, [0_u64; 2]);
        if self.0.is_empty() {
            while seq.next_element::<de::IgnoredAny>()?.is_some() {
                count = count.saturating_add(1);
            }
        } else {
            while let Some(held) = seq.next_element_seed(Element(self.0))? {
                count = count.saturating_add(1);
                for (sum, held) in inner.iter_mut().zip(held) {
                    *sum = sum.saturating_add(held);
                }
            }
        }
        Ok((count, inner))
    }
}

/// An element of a list, an object: how many elements its lists of the keys `0`, at most two, hold.
struct Element(&'static [&'static str]);

impl<'de> de::DeserializeSeed<'de> for Element {
    type Value = [u64; 2];
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<[u64; 2], D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Element {
    type Value = [u64; 2];
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<[u64; 2], A::Error> {
        let mut held = [0_u64; 2];
        while let Some(which) = map.next_key_seed(WhichKey(self.0))? {
            match which.and_then(|which| held.get_mut(which)) {
                Some(sum) => *sum = sum.saturating_add(map.next_value_seed(Counted(&[]))?.0),
                None => {
                    map.next_value::<de::IgnoredAny>()?;
                }
            }
        }
        Ok(held)
    }
}

impl<'de> Deserialize<'de> for ListLengths {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LengthsVisitor;
        impl<'de> Visitor<'de> for LengthsVisitor {
            type Value = ListLengths;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a glTF object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ListLengths, A::Error> {
                let mut lengths = ListLengths::default();
                while let Some(ListKey(list)) = map.next_key()? {
                    let Some(list) = list else {
                        map.next_value::<de::IgnoredAny>()?;
                        continue;
                    };
                    let inner: &'static [&'static str] = match MODEL_LISTS[list].0 {
                        "meshes" => &["primitives"],
                        "nodes" => &["children"],
                        "scenes" => &["nodes"],
                        "animations" => &["channels", "samplers"],
                        _ => &[],
                    };
                    let (count, [first, second]) = map.next_value_seed(Counted(inner))?;
                    let add = |sum: &mut u64, held: u64| *sum = sum.saturating_add(held);
                    match MODEL_LISTS[list].0 {
                        "meshes" => add(&mut lengths.primitives, first),
                        "nodes" => add(&mut lengths.children, first),
                        "scenes" => add(&mut lengths.roots, first),
                        "animations" => {
                            add(&mut lengths.channels, first);
                            add(&mut lengths.samplers, second);
                        }
                        _ => {}
                    }
                    lengths.lists[list] = lengths.lists[list].saturating_add(count);
                }
                Ok(lengths)
            }
        }
        deserializer.deserialize_map(LengthsVisitor)
    }
}

/// Whether the lists of a model's JSON, `json`, keep their caps, counted before the JSON is read into lists, without
/// holding an element of them: each list of [`MODEL_LISTS`] at most its cap, the primitives of all its meshes at most
/// [`MAX_MODEL_PRIMITIVES`], the children all its nodes name, and the nodes all its scenes name, at most
/// [`MAX_MODEL_ENTITIES`] each, as a node is the child of at most one node and each node a scene names spawns an
/// entity, and the channels and the samplers of all its animations at most [`MAX_MODEL_CHANNELS`] each. `what` names
/// the JSON in a fault.
fn count_lists(json: &[u8], what: &str) -> Result<(), Failure> {
    let lengths: ListLengths =
        serde_json::from_slice(json).map_err(|error| not_gltf(what, &error))?;
    let too_many = |message: String| {
        Failure::new(
            Code::TooLarge,
            message,
            "export the model with fewer objects, materials and parts, such as with `gltf-transform dedup` and \
             `gltf-transform join`",
        )
    };
    for ((name, most), count) in MODEL_LISTS.iter().zip(lengths.lists) {
        if count > *most {
            return Err(too_many(format!(
                "the model's `{name}` holds {count} elements, and a model's holds at most {most}"
            )));
        }
    }
    let ListLengths {
        primitives,
        children,
        roots,
        channels,
        samplers,
        ..
    } = lengths;
    if primitives > MAX_MODEL_PRIMITIVES {
        return Err(too_many(format!(
            "the model's meshes hold {primitives} primitives together, and a model's hold at most \
             {MAX_MODEL_PRIMITIVES}"
        )));
    }
    if children > MAX_MODEL_ENTITIES {
        return Err(too_many(format!(
            "the model's nodes name {children} children together, and as a node is the child of at most one node, \
             a model's name at most {MAX_MODEL_ENTITIES}"
        )));
    }
    if roots > MAX_MODEL_ENTITIES {
        return Err(too_many(format!(
            "the model's scenes name {roots} nodes together, each of which spawns an entity, and a model's name at \
             most {MAX_MODEL_ENTITIES}"
        )));
    }
    for (count, what) in [(channels, "channels"), (samplers, "samplers")] {
        if count > MAX_MODEL_CHANNELS {
            return Err(too_many(format!(
                "the model's animations hold {count} {what} together, and a model's hold at most \
                 {MAX_MODEL_CHANNELS}"
            )));
        }
    }
    Ok(())
}

/// The failure of a model's JSON, `what`, that serde_json does not read as glTF: `error` says why.
fn not_gltf(what: &str, error: &serde_json::Error) -> Failure {
    bad(
        format!("{what} does not read as glTF 2.0: {error}"),
        "give a GLB, or a glTF whose buffers and images are inside it as `data:` URIs or, through the command line, \
         in files beside it",
    )
}

/// What the model file `bytes` says of itself, as a put of a model reads it: the file at most [`MAX_PARTED_BYTES`] and
/// its JSON at most [`MAX_CONTENT_BYTES`] ([`check_model_size`]); a GLB's header, magic, version 2 and length, and its
/// JSON and binary chunks, or a glTF's JSON; its lists counted before it is read, without holding an
/// element, each at most its cap ([`MAX_MODEL_SCENES`], [`MAX_MODEL_ENTITIES`] nodes, [`MAX_MODEL_MESHES`],
/// [`MAX_MODEL_PRIMITIVES`], [`MAX_MODEL_MATERIALS`], [`MAX_MODEL_ACCESSORS`] and [`MAX_MODEL_LIST`], and
/// [`MAX_MODEL_CHANNELS`] for its animations' channels and samplers together); its nodes, every node of the file,
/// trees, each the child of at most one node, nested at most [`MAX_MODEL_DEPTH`] deep, and all its scenes spawning at
/// most [`MAX_MODEL_ENTITIES`] together, as the loader builds every scene of the file; no extension required but
/// [`MODEL_EXTENSIONS`]; its punctual lights as the loader reads them (`check_lights`), whether a node shows them or
/// not, as glTF's checks read them all; every buffer and image inside the file, in a `data:` URI or in a file of the
/// store it names by its store name ([`ModelFile`]), which `files` gives, one at a time, a name `files` lacks refused;
/// every buffer's file at least its `byteLength`; every buffer view inside its buffer, its stride as glTF bounds it;
/// every image a PNG or a JPEG by its first bytes, as the type it says it is and its file's name says, of a size its
/// header says, at most [`MAX_IMAGE_SIDE`] a side and [`MAX_IMAGE_PIXELS`] for all of them together, and for all the
/// textures that show them, as the loader decodes an image for each; every texture's `source` one of its images; every
/// accessor of at least one element and at most [`MAX_ACCESSOR_COUNT`], inside its buffer view, its sparse elements
/// too; every mesh of the file, as the loader loads them all, its accessors there and its triangles at most
/// [`MAX_MODEL_TRIANGLES`], and every primitive's morph targets as the loader reads them (`read_meshes`); its
/// animations' channels as the loader reads them (`check_animations`); the bytes the loader reads it into, its
/// accessors' as it reads them, a GLB's binary chunk's, its files', its morph targets', its animations' keyframes' and
/// its nodes' paths of names', at most [`MAX_MODEL_DECODED`] together; and its scene's nodes nested at most [`MAX_MODEL_DEPTH`] deep and
/// spawning at most [`MAX_MODEL_ENTITIES`], every number of their transforms and positions, and every corner of what
/// they show, at most [`MAX_MODEL_NUMBER`] in magnitude, and the lights that scene's nodes show counted by their kind.
/// A fault is [`Code::BadContent`], a cap passed [`Code::TooLarge`], and a failure `files` gives is passed on. Nothing
/// is decoded but its JSON and its `data:` URIs, and of its files nothing but their images' headers: the canvas's
/// loader reads the rest as it shows the model. The check holds one file at most beside the model at a time, and reads
/// each distinct file once, for its length and the headers of every image in it, however often the model names it
/// (`read_files`); its bytes count towards what the model takes once for each naming of it.
pub fn read_model(bytes: &[u8], files: &mut ModelFiles<'_>) -> Result<ModelFacts, Failure> {
    check_model_size(bytes)?;
    let (format, json, bin) = if bytes.starts_with(GLB_MAGIC) {
        let (json, bin) = glb_chunks(bytes)?;
        (ModelFormat::Glb, json, bin)
    } else {
        (ModelFormat::Gltf, bytes, None)
    };
    let what = match format {
        ModelFormat::Glb => "the GLB's JSON chunk",
        ModelFormat::Gltf => "the file",
    };
    count_lists(json, what)?;
    let gltf: Gltf = serde_json::from_slice(json).map_err(|error| not_gltf(what, &error))?;
    if !gltf.asset.version.starts_with("2.") {
        return Err(bad(
            format!(
                "the model is glTF {}, and the canvas reads glTF 2.0",
                gltf.asset.version
            ),
            "export it again as glTF 2.0, such as with Blender's glTF Binary (.glb) export",
        ));
    }
    check_extensions(&gltf)?;
    let lights = check_lights(&gltf)?;
    let named = check_forest(&gltf)?;
    let buffers = read_buffers(&gltf, format, bin)?;
    let lengths: Vec<u64> = buffers.iter().map(|(length, _)| *length).collect();
    check_views(&gltf, &lengths)?;
    let mut filed = 0_u64;
    let pixels = read_images(&gltf, &buffers, files, &mut filed)?;
    let sizes = check_accessors(&gltf)?;
    let meshes = read_meshes(&gltf, &sizes)?;
    let animated = check_animations(&gltf, &sizes)?;
    let sum = |sizes: &mut dyn Iterator<Item = u64>| sizes.fold(0_u64, u64::saturating_add);
    let accessed = sum(&mut sizes
        .iter()
        .copied()
        .chain(meshes.iter().map(|mesh| mesh.decoded)));
    let morphed = sum(&mut meshes.iter().map(|mesh| mesh.morph));
    if morphed > MAX_MODEL_MORPH {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's morph targets take {morphed} bytes as the canvas reads them, 48 a vertex a target, and a \
                 model's take at most {MAX_MODEL_MORPH}"
            ),
            MORPH_HINT,
        ));
    }
    // The loader holds a GLB's binary chunk whole beside what it reads from it, as it holds a file beside a glTF.
    let binned = bin.map_or(0, |bin| u64::try_from(bin.len()).unwrap_or(u64::MAX));
    let decoded = sum(&mut [accessed, binned, filed, morphed, animated, named].into_iter());
    if decoded > MAX_MODEL_DECODED {
        let parts: Vec<String> = [
            (accessed, "its accessors"),
            (binned, "its binary chunk"),
            (filed, "its files"),
            (morphed, "its morph targets"),
            (animated, "its animations' keyframes"),
            (named, "its nodes' paths of names"),
        ]
        .into_iter()
        .filter(|(bytes, _)| *bytes > 0)
        .map(|(bytes, what)| format!("{bytes} for {what}"))
        .collect();
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model takes {decoded} bytes as the canvas reads it, {}, and a model takes at most \
                 {MAX_MODEL_DECODED}",
                parts.join(", ")
            ),
            DECIMATE_HINT,
        ));
    }
    let loaded = meshes
        .iter()
        .fold(0_u64, |sum, mesh| sum.saturating_add(mesh.triangles));
    if loaded > MAX_MODEL_TRIANGLES {
        return Err(too_many_triangles("the model's meshes hold", loaded));
    }
    let scene = gltf.scene.unwrap_or(0);
    let Some(roots) = gltf.scenes.get(scene) else {
        return Err(bad(
            "the model holds no scene, and the canvas shows a model's scene",
            "export the model with its objects in a scene",
        ));
    };
    let drawn = walk(&gltf, (&meshes, &lights), &roots.nodes)?;
    let Some(bounds) = drawn.bounds else {
        return Err(bad(
            "the model's scene shows no mesh",
            "export the model with its meshes in its scene",
        ));
    };
    Ok(ModelFacts {
        format,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        scene: u64::try_from(scene).unwrap_or(u64::MAX),
        triangles: drawn.triangles,
        entities: drawn.entities,
        images: u64::try_from(gltf.images.len()).unwrap_or(u64::MAX),
        pixels,
        decoded,
        animations: u64::try_from(gltf.animations.len()).unwrap_or(u64::MAX),
        animation_names: gltf
            .animations
            .iter()
            .map(|animation| animation.name.clone().unwrap_or_default())
            .collect(),
        bounds,
        suns: drawn.lights[0],
        point_lights: drawn.lights[1],
        spot_lights: drawn.lights[2],
    })
}

/// Whether the model file `bytes` keeps to the sizes a model's file has (canvas #60): the file at most
/// [`MAX_PARTED_BYTES`], and its JSON at most [`MAX_CONTENT_BYTES`], a `.gltf` whole or a GLB's JSON chunk by the
/// length its header gives, checked before any of it is read, as JSON costs many times its size in memory while it is
/// read. Past either, [`Code::TooLarge`]. The JSON chunk's length is read only from a GLB of version 2 whose first
/// chunk says it is JSON: in any other GLB, such as one of glTF 1.0, whose word there is the whole content's length, or
/// one whose binary chunk comes first, that word is no JSON's length, and the GLB is left to [`read_model`], which
/// says what is wrong with it, as it does with a GLB whose header is cut short.
pub fn check_model_size(bytes: &[u8]) -> Result<(), Failure> {
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if size > MAX_PARTED_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("the model holds {size} bytes, past the cap of {MAX_PARTED_BYTES}"),
            "decimate it, or scale its textures down, until its file keeps to the cap",
        ));
    }
    let (json, what) = if bytes.starts_with(GLB_MAGIC) {
        // The JSON chunk's length is the first word after the GLB's header of twelve bytes, and its type the second.
        if u32_at(bytes, 4) != Some(2) || u32_at(bytes, 16) != Some(JSON_CHUNK) {
            return Ok(());
        }
        let said =
            u32_at(bytes, 12).map_or(0, |length| usize::try_from(length).unwrap_or(usize::MAX));
        (said, "the GLB's JSON chunk")
    } else {
        (bytes.len(), "the glTF")
    };
    if json > MAX_CONTENT_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "{what} holds {json} bytes of JSON, and a model's JSON holds at most {MAX_CONTENT_BYTES}"
            ),
            "keep the model's geometry and images out of its JSON: in a GLB's binary chunk, or in files beside the \
             .gltf rather than `data:` URIs; Blender's glTF Binary (.glb) export does so",
        ));
    }
    Ok(())
}

/// The failure of a model that holds or draws `count` triangles, past [`MAX_MODEL_TRIANGLES`]: `what` says which.
fn too_many_triangles(what: &str, count: u64) -> Failure {
    Failure::new(
        Code::TooLarge,
        format!("{what} {count} triangles, and a model holds at most {MAX_MODEL_TRIANGLES}"),
        DECIMATE_HINT,
    )
}

/// A little-endian `u32` of `bytes` at `at`, if the bytes reach that far.
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_le_bytes(bytes.get(at..end)?.try_into().ok()?))
}

/// A chunk of a GLB: its type, its data, and where the next one starts.
type Chunk<'a> = (u32, &'a [u8], usize);

/// A GLB's JSON chunk and its binary chunk, if it has one, its header checked: version 2, and the length it says the
/// file's.
fn glb_chunks(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), Failure> {
    let cut = || {
        bad(
            "the GLB is cut short: its header or a chunk says more bytes than the file holds",
            "export the model again; a GLB says its length in its header, and this one is not whole",
        )
    };
    let version = u32_at(bytes, 4).ok_or_else(cut)?;
    if version != 2 {
        return Err(bad(
            format!("the GLB is of version {version}, and the canvas reads version 2"),
            "export it again as glTF 2.0, such as with Blender's glTF Binary (.glb) export",
        ));
    }
    let length = usize::try_from(u32_at(bytes, 8).ok_or_else(cut)?).unwrap_or(usize::MAX);
    if length != bytes.len() {
        return Err(bad(
            format!(
                "the GLB's header says {length} bytes, and the file holds {}",
                bytes.len()
            ),
            "export the model again; a GLB says its length in its header, and this one is not whole",
        ));
    }
    let chunk = |at: usize| -> Result<Option<Chunk<'_>>, Failure> {
        if at >= bytes.len() {
            return Ok(None);
        }
        let size = usize::try_from(u32_at(bytes, at).ok_or_else(cut)?).unwrap_or(usize::MAX);
        let kind = u32_at(bytes, at + 4).ok_or_else(cut)?;
        let start = at + 8;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(cut)?;
        Ok(Some((kind, &bytes[start..end], end)))
    };
    let Some((JSON_CHUNK, json, next)) = chunk(12)? else {
        return Err(bad(
            "the GLB does not start with its JSON chunk",
            "export the model again; a GLB's first chunk is its JSON",
        ));
    };
    let bin = match chunk(next)? {
        Some((BIN_CHUNK, bin, _)) => Some(bin),
        Some((kind, ..)) => {
            return Err(bad(
                format!(
                    "the GLB's second chunk is of type {kind:#010x}, and a GLB's second chunk is its binary"
                ),
                "export the model again",
            ));
        }
        None => None,
    };
    Ok((json, bin))
}

/// Whether the model requires no extension but [`MODEL_EXTENSIONS`]: one it requires that the loader does not read is
/// refused by its name, at its place, with what it is when it is one an exporter writes, such as Draco or WebP.
fn check_extensions(gltf: &Gltf) -> Result<(), Failure> {
    for (index, name) in gltf.extensions_required.iter().enumerate() {
        if MODEL_EXTENSIONS.contains(&name.as_str()) {
            continue;
        }
        let what = match name.as_str() {
            "KHR_draco_mesh_compression" => ", Draco mesh compression,",
            "EXT_meshopt_compression" | "KHR_meshopt_compression" => ", meshopt compression,",
            "KHR_mesh_quantization" => ", quantized vertex data,",
            "KHR_texture_basisu" => ", textures in KTX2,",
            "EXT_texture_webp" => ", textures in WebP,",
            "EXT_texture_avif" => ", textures in AVIF,",
            "MSFT_texture_dds" => ", textures in DDS,",
            "KHR_materials_pbrSpecularGlossiness" => ", the old specular-glossiness materials,",
            _ => "",
        };
        return Err(bad(
            format!(
                "the model requires `{name}`{what} at `extensionsRequired[{index}]`, and the canvas does not read it"
            ),
            format!(
                "export the model without it, such as with Blender's glTF Binary (.glb) export, its Compression off \
                 and its Images set to Automatic or JPEG; a model may require only {}",
                MODEL_EXTENSIONS.join(", ")
            ),
        ));
    }
    Ok(())
}

/// The type of each of the model's punctual lights, `KHR_lights_punctual`, which the canvas's loader spawns where a
/// model node's `lights` says ([`ModelLights`]), each checked as glTF's checks and the loader read it, whatever node
/// shows it: at most [`MAX_MODEL_LIST`] of them, each of a type glTF has, a spot light with its cone, from 0 to below
/// its outer angle and that to at most a right angle, its intensity at least 0, its range above 0, and its numbers at
/// most [`MAX_MODEL_NUMBER`] in magnitude; and the light every node of the file names one of them.
fn check_lights(gltf: &Gltf) -> Result<Vec<PunctualType>, Failure> {
    let lights: &[PunctualLight] = gltf
        .extensions
        .as_ref()
        .and_then(|extensions| extensions.lights.as_ref())
        .map_or(&[], |lights| &lights.lights);
    let count = u64::try_from(lights.len()).unwrap_or(u64::MAX);
    if count > MAX_MODEL_LIST {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's `KHR_lights_punctual` holds {count} lights, and a model's holds at most {MAX_MODEL_LIST}"
            ),
            "export the model with fewer lights",
        ));
    }
    let again = "export the model again, its lights as glTF's `KHR_lights_punctual` gives them";
    for (index, light) in lights.iter().enumerate() {
        let place = format!("`extensions.KHR_lights_punctual.lights[{index}]`");
        let cone = light.spot.as_ref();
        let numbers: Vec<f64> = light
            .color
            .iter()
            .flatten()
            .chain(&light.intensity)
            .chain(&light.range)
            .chain(cone.and_then(|cone| cone.inner_cone_angle.as_ref()))
            .chain(cone.and_then(|cone| cone.outer_cone_angle.as_ref()))
            .copied()
            .collect();
        check_model_numbers(|| place.clone(), &numbers)?;
        if light.kind == PunctualType::Other {
            return Err(bad(
                format!(
                    "the model's {place} is of a type glTF does not have, and a light's is `directional`, `point` or \
                     `spot`"
                ),
                again,
            ));
        }
        if let Some(intensity) = light.intensity
            && intensity < 0.0
        {
            return Err(bad(
                format!(
                    "the model's {place} has an intensity of {intensity}, and a light's is at least 0"
                ),
                again,
            ));
        }
        if let Some(range) = light.range
            && range <= 0.0
        {
            return Err(bad(
                format!("the model's {place} has a range of {range}, and a light's is above 0"),
                again,
            ));
        }
        if light.kind == PunctualType::Spot {
            let Some(cone) = cone else {
                return Err(bad(
                    format!(
                        "the model's {place} is a spot light without its `spot`, which glTF asks of one"
                    ),
                    again,
                ));
            };
            let inner = cone.inner_cone_angle.unwrap_or(0.0);
            let outer = cone.outer_cone_angle.unwrap_or(std::f64::consts::FRAC_PI_4);
            if !(0.0 <= inner && inner < outer && outer <= std::f64::consts::FRAC_PI_2) {
                return Err(bad(
                    format!(
                        "the model's {place} has a cone of {inner} to {outer} radians, and a spot light's inner angle \
                         is from 0 to below its outer, and its outer at most a right angle"
                    ),
                    again,
                ));
            }
        }
    }
    for (index, node) in gltf.nodes.iter().enumerate() {
        if let Some(light) = node.light()
            && light >= lights.len()
        {
            return Err(outside(format!(
                "node {index} names light {light}, and the model has {}",
                lights.len()
            )));
        }
    }
    Ok(lights.iter().map(|light| light.kind).collect())
}

/// The bytes the canvas's loader reads the model's animations into: each channel's keyframes, its sampler's times and
/// values, read anew for each channel that uses the sampler, as `sizes` says each accessor takes. Each is checked as
/// glTF's checks and the loader read it, since the loader stops at a node or a property it does not have, or a
/// keyframe of another type than it reads, as a fault of the canvas: each channel's sampler one of its animation's,
/// its node one of the model's and its property a node's translation, rotation, scale or weights; each sampler's
/// accessors the model's and its interpolation one glTF has; and each accessor a channel reads of the type glTF gives
/// it, its times `SCALAR` floats, its values `VEC3` floats for a translation or a scale, `VEC4` for a rotation and
/// `SCALAR` for weights, floats or integers of 8 or 16 bits, and each with a buffer view or sparse elements, which the
/// loader reads its keyframes from.
fn check_animations(gltf: &Gltf, sizes: &[u64]) -> Result<u64, Failure> {
    const FLOAT: &[u32] = &[5126];
    const ANY: &[u32] = &[5126, 5120, 5121, 5122, 5123];
    let again = "export the model again, such as with Blender's glTF Binary (.glb) export";
    let mut bytes = 0_u64;
    for (number, animation) in gltf.animations.iter().enumerate() {
        for (index, sampler) in animation.samplers.iter().enumerate() {
            let place = format!("`animations[{number}].samplers[{index}]`");
            for accessor in [sampler.input, sampler.output] {
                if accessor >= sizes.len() {
                    return Err(outside(format!(
                        "{place} names accessor {accessor}, and the model has {}",
                        sizes.len()
                    )));
                }
            }
            if sampler.interpolation == Interpolation::Other {
                return Err(bad(
                    format!(
                        "the model's {place} gives an `interpolation` glTF does not have, and a sampler's is `LINEAR`, \
                         `STEP` or `CUBICSPLINE`"
                    ),
                    again,
                ));
            }
        }
        for (index, channel) in animation.channels.iter().enumerate() {
            let place = format!("`animations[{number}].channels[{index}]`");
            let Some(sampler) = animation.samplers.get(channel.sampler) else {
                return Err(outside(format!(
                    "{place} names sampler {}, and its animation has {}",
                    channel.sampler,
                    animation.samplers.len()
                )));
            };
            if channel.target.node >= gltf.nodes.len() {
                return Err(outside(format!(
                    "{place} moves node {}, and the model has {}",
                    channel.target.node,
                    gltf.nodes.len()
                )));
            }
            let (values, of, read_as) = match channel.target.path {
                AnimatedPath::Translation | AnimatedPath::Scale => ("VEC3", FLOAT, "`VEC3` floats"),
                AnimatedPath::Rotation => {
                    ("VEC4", ANY, "`VEC4` floats or integers of 8 or 16 bits")
                }
                AnimatedPath::Weights => {
                    ("SCALAR", ANY, "`SCALAR` floats or integers of 8 or 16 bits")
                }
                AnimatedPath::Other => {
                    return Err(bad(
                        format!(
                            "the model's {place} moves a property the canvas's loader does not read, and a channel \
                             moves a node's `translation`, `rotation`, `scale` or `weights`"
                        ),
                        again,
                    ));
                }
            };
            for (part, accessor, of_type, components, read_as) in [
                ("times", sampler.input, "SCALAR", FLOAT, "`SCALAR` floats"),
                ("values", sampler.output, values, of, read_as),
            ] {
                let held = &gltf.accessors[accessor];
                if held.of != of_type || !components.contains(&held.component_type) {
                    return Err(bad(
                        format!(
                            "the model's {place} reads its {part} from accessor {accessor}, of type `{}` and component \
                             type {}, and the canvas reads them as {read_as}",
                            held.of, held.component_type
                        ),
                        again,
                    ));
                }
                if held.buffer_view.is_none() && held.sparse.is_none() {
                    return Err(bad(
                        format!(
                            "the model's {place} reads its {part} from accessor {accessor}, which has neither a \
                             buffer view nor sparse elements, and the canvas reads a channel's keyframes from them"
                        ),
                        again,
                    ));
                }
                bytes = bytes.saturating_add(sizes[accessor]);
            }
        }
    }
    Ok(bytes)
}

/// A buffer of a model: its length as it says it, and as much of it as the model holds, or the file of the store that
/// holds it, which [`read_files`] reads once with every other use of that file.
type HeldBuffer<'a> = (u64, Held<'a>);

/// Where a model's buffer is: in the model, or in a file of the store ([`ModelFile::Buffer`]).
enum Held<'a> {
    /// As much of it as the model holds.
    Bytes(Cow<'a, [u8]>),
    /// The file that holds it, as much of it as its `byteLength` says at least.
    File(ContentHash),
}

/// The model's buffers, each its length as it says it and where it is: the GLB's binary chunk for its first buffer
/// when that names no file, the bytes of a `data:` URI of a type the loader reads a buffer as, or a file of the store
/// named `<hash>.bin`, which [`read_files`] reads later, once for all the model's uses of it. A buffer that names a
/// file by other than its store name, or one inside the model that says more bytes than it holds, is refused.
fn read_buffers<'a>(
    gltf: &Gltf,
    format: ModelFormat,
    bin: Option<&'a [u8]>,
) -> Result<Vec<HeldBuffer<'a>>, Failure> {
    let mut buffers = Vec::with_capacity(gltf.buffers.len());
    for (index, buffer) in gltf.buffers.iter().enumerate() {
        let place = format!("buffers[{index}]");
        let held = match (&buffer.uri, format, bin) {
            (Some(uri), ..) => match model_uri(uri, &place, ModelFile::Buffer)? {
                FromUri::Data(media, bytes) => {
                    if !BUFFER_TYPES.contains(&media) {
                        return Err(bad(
                            format!(
                                "the model's `{place}` is a `data:` URI of the type `{media}`, and a buffer's is {}",
                                BUFFER_TYPES.map(|media| format!("`{media}`")).join(" or ")
                            ),
                            ONE_FILE_HINT,
                        ));
                    }
                    Held::Bytes(Cow::Owned(bytes))
                }
                FromUri::File(hash) => Held::File(hash),
            },
            (None, ModelFormat::Glb, Some(bin)) if index == 0 => Held::Bytes(Cow::Borrowed(bin)),
            (None, ..) => {
                return Err(bad(
                    format!("the model's `{place}` has no `uri` and is not the GLB's binary chunk"),
                    ONE_FILE_HINT,
                ));
            }
        };
        if let Held::Bytes(bytes) = &held {
            short_buffer(&place, buffer.byte_length, bytes.len(), "holds")?;
        }
        buffers.push((buffer.byte_length, held));
    }
    Ok(buffers)
}

/// What a buffer's or an image's `uri` gives ([`model_uri`]).
enum FromUri<'a> {
    /// A `data:` URI: its media type and its bytes.
    Data(&'a str, Vec<u8>),
    /// A file of the store, by its store name.
    File(ContentHash),
}

/// What the `uri` of the model's `place` gives, used as `used` says, a buffer or an image: the media type and the bytes
/// of a `data:` URI, or a file of the store named by its store name, [`ModelFile::name`], as a buffer's file is named
/// or an image's of either format. Any other URI, a path or a URL, is refused, and so is a store name of another use,
/// and a `data:` URI that is not base64 or does not decode.
fn model_uri<'a>(uri: &'a str, place: &str, used: ModelFile) -> Result<FromUri<'a>, Failure> {
    if let Some((hash, named)) = ModelFile::read(uri) {
        if !matches!(
            (used, named),
            (ModelFile::Buffer, ModelFile::Buffer) | (ModelFile::Image(_), ModelFile::Image(_))
        ) {
            let (what, names) = match used {
                ModelFile::Buffer => ("a buffer's", "`<hash>.bin`"),
                ModelFile::Image(_) => ("an image's", "`<hash>.png` or `<hash>.jpg`"),
            };
            return Err(bad(
                format!("the model's `{place}` names `{uri}`, and {what} file is named {names}"),
                ONE_FILE_HINT,
            ));
        }
        return Ok(FromUri::File(hash));
    }
    let Some(data) = uri.strip_prefix("data:") else {
        return Err(bad(
            format!(
                "the model names a file beside it, `{uri}`, and the canvas reads a model's files from its store, by \
                 their store names alone"
            ),
            ONE_FILE_HINT,
        ));
    };
    let Some((media, payload)) = data.split_once(";base64,") else {
        return Err(bad(
            format!("the model's `{place}` is a `data:` URI that is not base64"),
            ONE_FILE_HINT,
        ));
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|error| {
            bad(
                format!(
                    "the model's `{place}` is a `data:` URI whose base64 does not read: {error}"
                ),
                ONE_FILE_HINT,
            )
        })?;
    Ok(FromUri::Data(media, bytes))
}

/// The bytes of the file of the store `hash`, which the model's `place` names as `name`, as `files` gives them: a file
/// `files` lacks is refused, as the canvas cannot show a model without it.
fn fetch(
    files: &mut ModelFiles<'_>,
    hash: &ContentHash,
    name: &str,
    place: &str,
) -> Result<Vec<u8>, Failure> {
    files(hash)?.ok_or_else(|| {
        bad(
            format!(
                "the model's `{place}` names `{name}`, a file the canvas's store does not hold"
            ),
            PUT_FILE_HINT,
        )
    })
}

/// The bytes of a file the model names, `length`, counted into `filed`, the bytes of the model's files so far, at
/// its naming at `place`: each file as often as the model names it, as the loader reads it for each, which may not
/// pass [`MAX_MODEL_DECODED`].
fn count_file(filed: &mut u64, length: u64, place: &str) -> Result<(), Failure> {
    *filed = filed.saturating_add(length);
    if *filed > MAX_MODEL_DECODED {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the files the model names hold {} bytes by its `{place}`, and a model's files and accessors take at \
                 most {MAX_MODEL_DECODED} as the canvas reads them",
                *filed
            ),
            DECIMATE_HINT,
        ));
    }
    Ok(())
}

/// The failure of the model's buffer at `place` that says `said` bytes, when it or its file, as `holds` says which,
/// holds fewer, `length`.
fn short_buffer(place: &str, said: u64, length: usize, holds: &str) -> Result<(), Failure> {
    let length = u64::try_from(length).unwrap_or(u64::MAX);
    if said > length {
        return Err(bad(
            format!("the model's `{place}` says {said} bytes, and {holds} {length}"),
            "export the model again; this one is not whole",
        ));
    }
    Ok(())
}

/// The images of a model in files of the store, which [`read_files`] checks as it reads each file: those named by a
/// file's store name, and those in buffer views of buffers in files.
struct ImagesInFiles<'a> {
    /// The images named by a file's store name, `<hash>.png` or `<hash>.jpg`, in their order: each its index, the
    /// file's hash and the name.
    named: Vec<(usize, ContentHash, &'a str)>,
    /// The images in buffer views of buffers in files, each with its view, by their buffer's index.
    viewed: BTreeMap<usize, Vec<(usize, &'a BufferView)>>,
}

/// The model's images in files of the store, `buffers` its buffers ([`read_buffers`]): each whose `uri` is an image's
/// store name, and each in a buffer view of a buffer in a file. An image's `uri` of another kind, or a buffer view the
/// model lacks, is left to [`read_images`] to refuse.
fn images_in_files<'a>(gltf: &'a Gltf, buffers: &[HeldBuffer<'_>]) -> ImagesInFiles<'a> {
    let mut images = ImagesInFiles {
        named: Vec::new(),
        viewed: BTreeMap::new(),
    };
    for (index, image) in gltf.images.iter().enumerate() {
        match (&image.uri, image.buffer_view) {
            (Some(uri), _) => {
                if let Some((hash, ModelFile::Image(_))) = ModelFile::read(uri) {
                    images.named.push((index, hash, uri.as_str()));
                }
            }
            (None, Some(view_index)) => {
                if let Some(view) = gltf.buffer_views.get(view_index)
                    && let Some((_, Held::File(_))) = buffers.get(view.buffer)
                {
                    images
                        .viewed
                        .entry(view.buffer)
                        .or_default()
                        .push((index, view));
                }
            }
            (None, None) => {}
        }
    }
    images
}

/// Reads the files of the store the model names, `buffers` its buffers ([`read_buffers`]) and `images` its images in
/// files, and sets each such image's pixels in `sizes`. Each distinct file is asked of `files` once, at the first place
/// the model names it, its buffers before its images, and checked then for every use the model makes of it: each
/// buffer that names it at least as long as its `byteLength`, each image that names it as [`check_image`] checks it,
/// its bytes also as its name's extension says, by which the loader picks its decoder, and each image in a buffer view
/// of a buffer that names it. Its bytes are counted into `filed` at every naming of it, as the loader reads a buffer
/// for each ([`count_file`]), and the images in a buffer's file are not counted again, as the loader reads them from
/// the buffer it holds. One file at most is held at a time, and none is read twice: a model that names one file in
/// many buffers costs the reading of it once.
fn read_files(
    gltf: &Gltf,
    buffers: &[HeldBuffer<'_>],
    images: &ImagesInFiles<'_>,
    files: &mut ModelFiles<'_>,
    filed: &mut u64,
    sizes: &mut [u64],
) -> Result<(), Failure> {
    // Each naming of a file, in the model's order, buffers first: its place, the name it gives and the file's hash.
    let buffers_named =
        gltf.buffers
            .iter()
            .zip(buffers)
            .enumerate()
            .filter_map(|(index, (buffer, (_, held)))| match (held, &buffer.uri) {
                (Held::File(hash), Some(uri)) => {
                    Some((format!("buffers[{index}]"), uri.as_str(), hash))
                }
                _ => None,
            });
    let images_named = images
        .named
        .iter()
        .map(|(index, hash, uri)| (format!("images[{index}]"), *uri, hash));
    // The length of each file read so far.
    let mut lengths: BTreeMap<&ContentHash, u64> = BTreeMap::new();
    for (place, name, hash) in buffers_named.chain(images_named) {
        if let Some(&length) = lengths.get(hash) {
            count_file(filed, length, &place)?;
            continue;
        }
        let bytes = fetch(files, hash, name, &place)?;
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        count_file(filed, length, &place)?;
        check_file(gltf, buffers, images, hash, &bytes, sizes)?;
        lengths.insert(hash, length);
    }
    Ok(())
}

/// Checks the file of the store `hash`, `bytes`, for every use the model makes of it, as [`read_files`] says, and sets
/// the pixels of each image of it in `sizes`.
fn check_file(
    gltf: &Gltf,
    buffers: &[HeldBuffer<'_>],
    images: &ImagesInFiles<'_>,
    hash: &ContentHash,
    bytes: &[u8],
    sizes: &mut [u64],
) -> Result<(), Failure> {
    // The buffers it holds, by their index.
    let held: Vec<usize> = buffers
        .iter()
        .enumerate()
        .filter(|(_, (_, held))| matches!(held, Held::File(file) if file == hash))
        .map(|(index, _)| index)
        .collect();
    for &index in &held {
        short_buffer(
            &format!("buffers[{index}]"),
            buffers[index].0,
            bytes.len(),
            "its file holds",
        )?;
    }
    for (index, _, uri) in images.named.iter().filter(|(_, file, _)| file == hash) {
        let place = format!("images[{index}]");
        // The loader picks an image file's decoder by the name's extension, so its bytes are of the format the name
        // says.
        let named = ModelFile::read(uri).map(|(_, named)| named);
        if let (Some(ModelFile::Image(named)), Some(sniffed)) = (named, ImageFormat::sniff(bytes))
            && named != sniffed
        {
            return Err(bad(
                format!(
                    "the model's `{place}` names `{uri}`, a {}'s name, and the file's bytes are a {}'s",
                    format_name(named),
                    format_name(sniffed)
                ),
                "name a PNG `<hash>.png` and a JPEG `<hash>.jpg`, as the command line names them",
            ));
        }
        let said = gltf.images[*index]
            .mime_type
            .as_deref()
            .or(named.and_then(ModelFile::media));
        sizes[*index] = check_image(&place, said, bytes)?;
    }
    for buffer in held {
        for (index, view) in images.viewed.get(&buffer).into_iter().flatten() {
            let place = format!("images[{index}]");
            let image = view_bytes(bytes, view).ok_or_else(|| reaches_past(&place))?;
            sizes[*index] = check_image(&place, gltf.images[*index].mime_type.as_deref(), image)?;
        }
    }
    Ok(())
}

/// The pixels of the model's images together: each image inside it, a buffer view of it, which gives its `mimeType`
/// as glTF asks, or a `data:` URI, or in a file of the store, named `<hash>.png` or `<hash>.jpg` or a buffer view of a
/// buffer in a file, which [`read_files`] reads from what `files` gives, counted into `filed` as it says; each as
/// [`check_image`] checks it; and all of them at most [`MAX_IMAGE_PIXELS`] together, each counted once, and as the
/// loader decodes them, once for each texture that shows one; each texture's `source` one of them. `buffers` are the
/// model's buffers ([`read_buffers`]), its buffer views inside them ([`check_views`]). The model's files are read
/// first, each once for all the model's uses of it, its buffers' before its images', then the images inside the
/// model are checked, and each image's `uri` that names no file of the store.
fn read_images(
    gltf: &Gltf,
    buffers: &[HeldBuffer<'_>],
    files: &mut ModelFiles<'_>,
    filed: &mut u64,
) -> Result<u64, Failure> {
    let mut sizes = vec![0_u64; gltf.images.len()];
    read_files(
        gltf,
        buffers,
        &images_in_files(gltf, buffers),
        files,
        filed,
        &mut sizes,
    )?;
    for (index, image) in gltf.images.iter().enumerate() {
        let place = format!("images[{index}]");
        let (said, bytes): (Option<&str>, Cow<'_, [u8]>) = match (&image.uri, image.buffer_view) {
            (Some(uri), _) => match model_uri(uri, &place, ModelFile::Image(ImageFormat::Png))? {
                FromUri::Data(media, bytes) => (
                    image.mime_type.as_deref().or(Some(media)),
                    Cow::Owned(bytes),
                ),
                // Checked as its file was read.
                FromUri::File(_) => continue,
            },
            (None, Some(view_index)) => {
                let Some(view) = gltf.buffer_views.get(view_index) else {
                    return Err(outside(format!(
                        "`{place}` names buffer view {view_index}, and the model has {}",
                        gltf.buffer_views.len()
                    )));
                };
                let held = match buffers.get(view.buffer) {
                    Some((_, Held::Bytes(buffer))) => {
                        view_bytes(buffer, view).ok_or_else(|| reaches_past(&place))?
                    }
                    // Checked as its buffer's file was read.
                    Some((_, Held::File(_))) => continue,
                    None => return Err(reaches_past(&place)),
                };
                (image.mime_type.as_deref(), Cow::Borrowed(held))
            }
            (None, None) => {
                return Err(bad(
                    format!(
                        "the model's `{place}` names neither a buffer view of it, nor a `data:` URI, nor a file"
                    ),
                    ONE_FILE_HINT,
                ));
            }
        };
        sizes[index] = check_image(&place, said, &bytes)?;
    }
    let pixels = sizes
        .iter()
        .fold(0_u64, |sum, size| sum.saturating_add(*size));
    if pixels > MAX_IMAGE_PIXELS {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's images hold {pixels} pixels together, and a model's hold at most {MAX_IMAGE_PIXELS}"
            ),
            IMAGE_SIZE_HINT,
        ));
    }
    let mut decoded = 0_u64;
    for (index, texture) in gltf.textures.iter().enumerate() {
        let Some(source) = texture.source else {
            return Err(bad(
                format!(
                    "the model's `textures[{index}]` gives no `source`, an image of the model, which the canvas \
                     reads it from"
                ),
                IMAGE_HINT,
            ));
        };
        let Some(size) = sizes.get(source) else {
            return Err(outside(format!(
                "`textures[{index}].source` names image {source}, and the model has {}",
                sizes.len()
            )));
        };
        decoded = decoded.saturating_add(*size);
    }
    if decoded > MAX_IMAGE_PIXELS {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's textures make the canvas decode {decoded} pixels, an image once for each texture that \
                 shows it, and a model's make it decode at most {MAX_IMAGE_PIXELS}"
            ),
            "show each image by one texture, or scale the images down: a model's images are at most 50,000,000 \
             pixels together, as the canvas decodes them",
        ));
    }
    Ok(pixels)
}

/// The bytes of `buffer` that `view` holds, if the buffer holds them: [`check_views`] checked that the buffer holds
/// what its length says.
fn view_bytes<'a>(buffer: &'a [u8], view: &BufferView) -> Option<&'a [u8]> {
    let start = usize::try_from(view.byte_offset).ok()?;
    let end = start.checked_add(usize::try_from(view.byte_length).ok()?)?;
    buffer.get(start..end)
}

/// The failure of the model's image at `place` whose buffer view reaches past its buffer.
fn reaches_past(place: &str) -> Failure {
    outside(format!("`{place}` reaches past its buffer"))
}

/// The pixels of the model's image at `place`, `bytes`, of the type `said` says, its `mimeType`, or else its URI's
/// type or its file's extension: a PNG or a JPEG by its first bytes, as the type the loader decodes it as says, of a
/// size its header says, at most [`MAX_IMAGE_SIDE`] a side.
fn check_image(place: &str, said: Option<&str>, bytes: &[u8]) -> Result<u64, Failure> {
    let Some(said) = said else {
        return Err(bad(
            format!(
                "the model's `{place}` is in a buffer view and gives no `mimeType`, which glTF asks of one"
            ),
            "export the model again",
        ));
    };
    let Some(format) = ImageFormat::sniff(bytes) else {
        return Err(bad(
            format!(
                "the model's `{place}` is {}, and the canvas shows a model's images in PNG or JPEG",
                image_kind(bytes)
            ),
            IMAGE_HINT,
        ));
    };
    let named = IMAGE_TYPES
        .iter()
        .find(|(media, _)| said.eq_ignore_ascii_case(media))
        .map(|(_, format)| *format);
    if named != Some(format) {
        let is = match format {
            ImageFormat::Png => "a PNG's",
            ImageFormat::Jpeg => "a JPEG's",
        };
        return Err(bad(
            format!(
                "the model's `{place}` says it is of the type `{said}`, and its bytes are {is}"
            ),
            format!(
                "export the model again; a model's image is {}, as its bytes are",
                IMAGE_TYPES
                    .map(|(media, _)| format!("`{media}`"))
                    .join(" or ")
            ),
        ));
    }
    let Some([width, height]) = image_size(format, bytes).filter(|[w, h]| *w > 0 && *h > 0) else {
        return Err(bad(
            format!(
                "the model's `{place}` is a {} whose header does not say its size",
                format_name(format)
            ),
            "export the model again; this image is not whole",
        ));
    };
    if width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's `{place}` is {width} by {height} pixels, and a model's image is at most \
                 {MAX_IMAGE_SIDE} a side"
            ),
            IMAGE_SIZE_HINT,
        ));
    }
    Ok(u64::from(width) * u64::from(height))
}

/// The name of an image format, as a refusal says it: `PNG` or `JPEG`.
fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
    }
}

/// What an image of `bytes`, neither a PNG nor a JPEG, is, by its first bytes, as a refusal names it.
fn image_kind(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "a WebP"
    } else if bytes.starts_with(b"\xabKTX 20\xbb") {
        "a KTX2"
    } else if bytes.starts_with(b"DDS ") {
        "a DDS"
    } else if bytes.get(4..12) == Some(b"ftypavif") {
        "an AVIF"
    } else if bytes.starts_with(b"GIF8") {
        "a GIF"
    } else if bytes.starts_with(b"BM") {
        "a BMP"
    } else {
        "neither a PNG nor a JPEG"
    }
}

/// The width and height an image's header says, `[w, h]`: a PNG's in its first chunk, its IHDR, and a JPEG's in its
/// frame header, the first of its SOF markers; none when the header does not say it within the bytes. `canvas compare`
/// reads its pictures' sizes so too (canvas #24).
pub fn image_size(format: ImageFormat, bytes: &[u8]) -> Option<[u32; 2]> {
    let be16 = |at: usize| -> Option<u32> {
        let end = at.checked_add(2)?;
        Some(u32::from(u16::from_be_bytes(
            bytes.get(at..end)?.try_into().ok()?,
        )))
    };
    match format {
        ImageFormat::Png => {
            // The 8 bytes of the signature, then the chunk's length and its type, then its width and height.
            if bytes.get(12..16) != Some(b"IHDR") {
                return None;
            }
            let be32 =
                |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
            Some([be32(16)?, be32(20)?])
        }
        ImageFormat::Jpeg => {
            // Past the start of image, each marker is 0xff and its code, with 0xff fill bytes before the code allowed;
            // all but a few have a length of two bytes, counting itself, and then their data.
            let mut at = 2;
            loop {
                if *bytes.get(at)? != 0xff {
                    return None;
                }
                while *bytes.get(at)? == 0xff {
                    at += 1;
                }
                let marker = *bytes.get(at)?;
                at += 1;
                match marker {
                    // The start of image, a temporary marker and the restart markers have no length.
                    0xd8 | 0x01 | 0xd0..=0xd7 => continue,
                    // The end of the image, or its scan, before any frame header: it says no size.
                    0xd9 | 0xda => return None,
                    _ => {}
                }
                let length = usize::try_from(be16(at)?).ok()?;
                if length < 2 {
                    return None;
                }
                // The frame headers: every SOF marker but 0xc4, 0xc8 and 0xcc, which are others. Its data is the
                // precision, a byte, then the height and the width.
                if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                    return Some([be16(at + 5)?, be16(at + 3)?]);
                }
                at = at.checked_add(length)?;
            }
        }
    }
}

/// Whether each of the model's buffer views is inside its buffer, whose lengths are `buffers`, and gives a stride as
/// glTF bounds one: 4 to 252 bytes, a multiple of 4.
fn check_views(gltf: &Gltf, buffers: &[u64]) -> Result<(), Failure> {
    for (index, view) in gltf.buffer_views.iter().enumerate() {
        let Some(&length) = buffers.get(view.buffer) else {
            return Err(outside(format!(
                "`bufferViews[{index}]` names buffer {}, and the model has {}",
                view.buffer,
                buffers.len()
            )));
        };
        if view
            .byte_offset
            .checked_add(view.byte_length)
            .is_none_or(|end| end > length)
        {
            return Err(outside(format!(
                "`bufferViews[{index}]` reaches past its buffer of {length} bytes"
            )));
        }
        if let Some(stride) = view.byte_stride
            && (!(4..=252).contains(&stride) || !stride.is_multiple_of(4))
        {
            return Err(bad(
                format!(
                    "the model's `bufferViews[{index}]` has a `byteStride` of {stride}, and glTF's is 4 to 252, a \
                     multiple of 4"
                ),
                "export the model again",
            ));
        }
    }
    Ok(())
}

/// The bytes one component of type `component` takes in a file.
fn component_bytes(component: u32) -> Option<u64> {
    match component {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}

/// How many components an element of the accessor type `of` holds.
fn components(of: &str) -> Option<u64> {
    match of {
        "SCALAR" => Some(1),
        "VEC2" => Some(2),
        "VEC3" => Some(3),
        "VEC4" | "MAT2" => Some(4),
        "MAT3" => Some(9),
        "MAT4" => Some(16),
        _ => None,
    }
}

/// Whether each of the model's accessors holds 1 to [`MAX_ACCESSOR_COUNT`] elements, inside its buffer view, its
/// offset, then its elements a stride apart, the stride at least an element; and its sparse elements inside theirs
/// ([`check_sparse`]): the bytes each takes as the loader reads it, each component counted as four, the widest the
/// loader makes one.
fn check_accessors(gltf: &Gltf) -> Result<Vec<u64>, Failure> {
    let mut sizes = Vec::with_capacity(gltf.accessors.len());
    for (index, accessor) in gltf.accessors.iter().enumerate() {
        let (Some(size), Some(components)) = (
            component_bytes(accessor.component_type),
            components(&accessor.of),
        ) else {
            return Err(bad(
                format!(
                    "the model's `accessors[{index}]` is of component type {} and type `{}`, which glTF does not have",
                    accessor.component_type, accessor.of
                ),
                "export the model again",
            ));
        };
        let element = size * components;
        if accessor.count == 0 {
            return Err(bad(
                format!(
                    "the model's `accessors[{index}]` holds no element, and a glTF accessor holds at least one"
                ),
                "export the model again",
            ));
        }
        if accessor.count > MAX_ACCESSOR_COUNT {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the model's `accessors[{index}]` says it holds {} elements, and an accessor holds at most \
                     {MAX_ACCESSOR_COUNT}",
                    accessor.count
                ),
                DECIMATE_HINT,
            ));
        }
        if let Some(view_index) = accessor.buffer_view {
            let Some(view) = gltf.buffer_views.get(view_index) else {
                return Err(outside(format!(
                    "`accessors[{index}]` names buffer view {view_index}, and the model has {}",
                    gltf.buffer_views.len()
                )));
            };
            let stride = view.byte_stride.unwrap_or(element);
            if stride < element {
                return Err(bad(
                    format!(
                        "the model's `accessors[{index}]` takes {element} bytes an element, and the `byteStride` of \
                         its buffer view, {stride}, is less"
                    ),
                    "export the model again",
                ));
            }
            let end = stride
                .checked_mul(accessor.count - 1)
                .and_then(|span| span.checked_add(element))
                .and_then(|span| span.checked_add(accessor.byte_offset));
            if end.is_none_or(|end| end > view.byte_length) {
                return Err(outside(format!(
                    "`accessors[{index}]` reaches past its buffer view of {} bytes",
                    view.byte_length
                )));
            }
        }
        if let Some(sparse) = &accessor.sparse {
            check_sparse(gltf, index, accessor.count, sparse, element)?;
        }
        sizes.push(accessor.count * components * 4);
    }
    Ok(sizes)
}

/// Whether the sparse elements of the accessor `index`, of `count` elements each of `element` bytes, change 1 to
/// `count` of them, their indices of a type glTF has, and their indices and values inside their buffer views.
fn check_sparse(
    gltf: &Gltf,
    index: usize,
    count: u64,
    sparse: &Sparse,
    element: u64,
) -> Result<(), Failure> {
    if sparse.count == 0 || sparse.count > count {
        return Err(bad(
            format!(
                "the model's `accessors[{index}].sparse` changes {} elements, and a sparse accessor changes 1 to \
                 its accessor's {count}",
                sparse.count
            ),
            "export the model again",
        ));
    }
    let Some(index_bytes) = component_bytes(sparse.indices.component_type)
        .filter(|_| matches!(sparse.indices.component_type, 5121 | 5123 | 5125))
    else {
        return Err(bad(
            format!(
                "the model's `accessors[{index}].sparse.indices` are of component type {}, and glTF's are 5121, \
                 5123 or 5125",
                sparse.indices.component_type
            ),
            "export the model again",
        ));
    };
    for (part, view_index, offset, size) in [
        (
            "indices",
            sparse.indices.buffer_view,
            sparse.indices.byte_offset,
            index_bytes,
        ),
        (
            "values",
            sparse.values.buffer_view,
            sparse.values.byte_offset,
            element,
        ),
    ] {
        let Some(view) = gltf.buffer_views.get(view_index) else {
            return Err(outside(format!(
                "`accessors[{index}].sparse.{part}` names buffer view {view_index}, and the model has {}",
                gltf.buffer_views.len()
            )));
        };
        let end = size
            .checked_mul(sparse.count)
            .and_then(|span| span.checked_add(offset));
        if end.is_none_or(|end| end > view.byte_length) {
            return Err(outside(format!(
                "`accessors[{index}].sparse.{part}` reaches past its buffer view of {} bytes",
                view.byte_length
            )));
        }
    }
    Ok(())
}

/// The failure for a part of a model that reaches past what holds it.
fn outside(what: String) -> Failure {
    bad(
        format!("the model's {what}"),
        "export the model again; this one is cut short or not whole",
    )
}

/// Whether each of `numbers`, which `place` of the model gives, is finite and at most [`MAX_MODEL_NUMBER`] in
/// magnitude.
fn check_model_numbers(place: impl FnOnce() -> String, numbers: &[f64]) -> Result<(), Failure> {
    match numbers
        .iter()
        .find(|number| !number.is_finite() || number.abs() > MAX_MODEL_NUMBER)
    {
        None => Ok(()),
        Some(number) => Err(bad(
            format!(
                "the model's {} holds {}, and a model's numbers are at most 10,000,000 in magnitude",
                place(),
                // A number past what a person reads in digits is written with its exponent, as 1e308.
                if number.abs() < 1e15 {
                    number.to_string()
                } else {
                    format!("{number:e}")
                }
            ),
            "export the model in metres, with its transforms applied",
        )),
    }
}

/// What a mesh of a model holds, as the loader loads every mesh of the file, shown or not: its triangles, its
/// primitives, the bounds of each primitive's positions, the bytes the loader reads for its primitives, and the bytes
/// it holds their morph targets in.
#[derive(Default)]
struct MeshFacts {
    triangles: u64,
    primitives: u64,
    boxes: Vec<Bounds>,
    decoded: u64,
    morph: u64,
}

/// What each mesh of the model holds ([`MeshFacts`]), `sizes` the bytes each accessor takes as the loader reads it:
/// every accessor a primitive names is there, and each primitive with positions gives their `min` and `max`, which
/// glTF requires, three numbers each, within [`MAX_MODEL_NUMBER`]. A mesh's `weights` are at most
/// [`MAX_MORPH_TARGETS`], and a primitive's morph targets as the loader reads them ([`read_targets`]).
fn read_meshes(gltf: &Gltf, sizes: &[u64]) -> Result<Vec<MeshFacts>, Failure> {
    let mut meshes = Vec::with_capacity(gltf.meshes.len());
    for (mesh_index, mesh) in gltf.meshes.iter().enumerate() {
        let mut facts = MeshFacts::default();
        if let Some(ListLength(weights)) = mesh.weights
            && weights > MAX_MORPH_TARGETS
        {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the model's `meshes[{mesh_index}].weights` gives {weights} weights, and a mesh gives at most \
                     {MAX_MORPH_TARGETS}, as the canvas's loader takes no more"
                ),
                MORPH_HINT,
            ));
        }
        for (primitive_index, primitive) in mesh.primitives.iter().enumerate() {
            let place = || format!("`meshes[{mesh_index}].primitives[{primitive_index}]`");
            let uses = primitive
                .attributes
                .values()
                .chain(primitive.indices.iter())
                .chain(primitive.targets.iter().flat_map(BTreeMap::values));
            for &accessor in uses {
                let Some(size) = sizes.get(accessor) else {
                    return Err(outside(format!(
                        "{} names accessor {accessor}, and the model has {}",
                        place(),
                        sizes.len()
                    )));
                };
                facts.decoded = facts.decoded.saturating_add(*size);
            }
            facts.primitives = facts.primitives.saturating_add(1);
            facts.morph = facts.morph.saturating_add(read_targets(
                gltf,
                primitive,
                &format!("meshes[{mesh_index}].primitives[{primitive_index}]"),
            )?);
            let Some(&position) = primitive.attributes.get("POSITION") else {
                continue;
            };
            let positions = &gltf.accessors[position];
            let count = primitive
                .indices
                .map_or(positions.count, |indices| gltf.accessors[indices].count);
            facts.triangles = facts
                .triangles
                .saturating_add(match primitive.mode.unwrap_or(4) {
                    4 => count / 3,
                    5 | 6 => count.saturating_sub(2),
                    _ => 0,
                });
            let (Some(min), Some(max)) = (&positions.min, &positions.max) else {
                return Err(bad(
                    format!(
                        "the model's accessor {position}, a mesh's positions, has no `min` and `max`, which glTF \
                         requires"
                    ),
                    "export the model again",
                ));
            };
            let (Ok(low), Ok(high)) = (
                <[f64; 3]>::try_from(min.as_slice()),
                <[f64; 3]>::try_from(max.as_slice()),
            ) else {
                return Err(bad(
                    format!(
                        "the model's accessor {position}, a mesh's positions, has a `min` or `max` not of three numbers"
                    ),
                    "export the model again",
                ));
            };
            check_model_numbers(
                || format!("accessor {position}, a mesh's positions, in its `min` or `max`,"),
                &[low, high].concat(),
            )?;
            facts.boxes.push([low, high]);
        }
        meshes.push(facts);
    }
    Ok(meshes)
}

/// The hint of a model past a cap of its morph targets.
const MORPH_HINT: &str = "export the model with fewer shape keys, or apply those it does not need, such as with \
                          Blender's Shape Keys panel";

/// The bytes the loader holds the morph targets of `primitive`, at `place`, in, each its vertices' displacements of
/// [`MORPH_BYTES`] each, as many as the longest of its accessors holds, its accessors there already: at most
/// [`MAX_MORPH_TARGETS`] targets, past which the loader fails to load a node that shows it; a primitive with targets
/// has positions, of at most [`MAX_MORPH_VERTICES`], as the renderer places the targets by them; and each target's
/// `POSITION`, `NORMAL` and `TANGENT` are `VEC3` floats, as the loader reads them, stopping at another type as at a
/// fault of the canvas.
fn read_targets(gltf: &Gltf, primitive: &Primitive, place: &str) -> Result<u64, Failure> {
    let targets = u64::try_from(primitive.targets.len()).unwrap_or(u64::MAX);
    if targets == 0 {
        return Ok(0);
    }
    if targets > MAX_MORPH_TARGETS {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's `{place}` has {targets} morph targets, and a primitive has at most {MAX_MORPH_TARGETS}, \
                 as the canvas's loader takes no more"
            ),
            MORPH_HINT,
        ));
    }
    let Some(&position) = primitive.attributes.get("POSITION") else {
        return Err(bad(
            format!(
                "the model's `{place}` has morph targets and no `POSITION`, by which the canvas's renderer places them"
            ),
            "export the model again",
        ));
    };
    let vertices = gltf.accessors[position].count;
    if vertices > MAX_MORPH_VERTICES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's `{place}` has morph targets and {vertices} vertices, and a primitive with morph targets \
                 has at most {MAX_MORPH_VERTICES}, as a GPU without storage buffers holds them"
            ),
            MORPH_HINT,
        ));
    }
    let mut bytes = 0_u64;
    for (index, target) in primitive.targets.iter().enumerate() {
        let mut longest = 0_u64;
        for (name, &accessor) in target {
            if !matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT") {
                continue;
            }
            let held = &gltf.accessors[accessor];
            if held.of != "VEC3" || held.component_type != 5126 {
                return Err(bad(
                    format!(
                        "the model's `{place}.targets[{index}].{name}` is accessor {accessor}, of type `{}` and \
                         component type {}, and the canvas reads a morph target's as `VEC3` floats",
                        held.of, held.component_type
                    ),
                    "export the model again, its shape keys as floats",
                ));
            }
            longest = longest.max(held.count);
        }
        bytes = bytes.saturating_add(longest.saturating_mul(MORPH_BYTES));
    }
    Ok(bytes)
}

/// Whether the nodes of a model file are a forest, as glTF asks and the loader relies on, and the scenes of the file
/// spawn at most [`MAX_MODEL_ENTITIES`] together: every node of the file, in a scene or not, the child of at most one
/// node and never its own ancestor; every tree nested at most [`MAX_MODEL_DEPTH`] deep; and the entities every scene
/// spawns, a node, a mesh's primitive or a light each, summed over all its scenes, as the loader builds a world of
/// each. It gives the bytes of the paths of names the loader holds for animations, each node's path the names of the
/// nodes from its tree's root down to it, each its text and [`NAME_BYTES`], for each tree each scene names: a deep tree
/// of long names would take the square of its size. The
/// trees are walked from a list of the nodes still to visit rather than by recursion, each node once: the loader's own
/// cycle check walks each path from a scene's nodes, which a node of two parents makes as many as 2 to the power of its
/// depth, and recurses as deep as a chain goes.
fn check_forest(gltf: &Gltf) -> Result<u64, Failure> {
    let count = gltf.nodes.len();
    let mut parents: Vec<Option<usize>> = vec![None; count];
    for (index, node) in gltf.nodes.iter().enumerate() {
        for &child in &node.children {
            let Some(parent) = parents.get_mut(child) else {
                return Err(outside(format!(
                    "node {index} names child {child}, and the model has {count} nodes"
                )));
            };
            if let Some(first) = *parent {
                let both = if first == index {
                    format!("node {index} names node {child} twice among its children")
                } else {
                    format!("node {child} is a child of node {first} and of node {index}")
                };
                return Err(bad(
                    format!("the model's {both}, and a glTF node is the child of at most one node"),
                    "export the model again, its shared objects as instances of one mesh",
                ));
            }
            *parent = Some(index);
        }
    }
    // Each node with the entities it spawns, itself, its mesh's primitives and its light, and then those of its tree.
    let mut spawns = Vec::with_capacity(count);
    for (index, node) in gltf.nodes.iter().enumerate() {
        let primitives = match node.mesh {
            None => 0,
            Some(mesh) => match gltf.meshes.get(mesh) {
                Some(mesh) => u64::try_from(mesh.primitives.len()).unwrap_or(u64::MAX),
                None => {
                    return Err(outside(format!(
                        "node {index} names mesh {mesh}, and the model has {}",
                        gltf.meshes.len()
                    )));
                }
            },
        };
        let light = u64::from(node.light().is_some());
        spawns.push(primitives.saturating_add(1).saturating_add(light));
    }
    // The nodes in the order they are reached from the roots, each before its children.
    let mut order = Vec::with_capacity(count);
    for root in (0..count).filter(|&index| parents[index].is_none()) {
        let mut pending = vec![(root, 1_usize)];
        while let Some((index, depth)) = pending.pop() {
            if depth > MAX_MODEL_DEPTH {
                return Err(bad(
                    format!(
                        "the model's node {index} is nested {depth} deep, and a model's nodes nest at most \
                         {MAX_MODEL_DEPTH} deep"
                    ),
                    "export the model with its transforms applied, or join the nested nodes into fewer",
                ));
            }
            order.push(index);
            for &child in gltf.nodes[index].children.iter().rev() {
                pending.push((child, depth + 1));
            }
        }
    }
    if order.len() < count {
        // A node no root reaches lies on a loop of parents, or under one: up from it, the first node met twice is on
        // the loop.
        let mut reached = vec![false; count];
        for &index in &order {
            reached[index] = true;
        }
        let mut node = (0..count).find(|&index| !reached[index]).unwrap_or(0);
        let mut met = vec![false; count];
        while let Some(parent) = parents[node]
            && !met[node]
        {
            met[node] = true;
            node = parent;
        }
        return Err(bad(
            format!("the model's node {node} is its own ancestor, and glTF's nodes are trees"),
            "export the model again",
        ));
    }
    // Each node's path of names from its tree's root, its parent's first, and then those of its tree.
    let mut paths = vec![0_u64; count];
    for &index in &order {
        let name = gltf.nodes[index].name.as_ref().map_or_else(
            || u64::try_from(format!("GltfNode{index}").len()).unwrap_or(u64::MAX),
            |TextLength(length)| *length,
        );
        let above = parents[index].map_or(0, |parent| paths[parent]);
        paths[index] = above.saturating_add(NAME_BYTES).saturating_add(name);
    }
    for &index in order.iter().rev() {
        let (below, named) =
            gltf.nodes[index]
                .children
                .iter()
                .fold((0_u64, 0_u64), |(below, named), &child| {
                    (
                        below.saturating_add(spawns[child]),
                        named.saturating_add(paths[child]),
                    )
                });
        spawns[index] = spawns[index].saturating_add(below);
        paths[index] = paths[index].saturating_add(named);
    }
    let (mut together, mut named) = (0_u64, 0_u64);
    for (scene_index, scene) in gltf.scenes.iter().enumerate() {
        for &root in &scene.nodes {
            let Some(tree) = spawns.get(root) else {
                return Err(outside(format!(
                    "scene {scene_index} names node {root}, and the model has {count}"
                )));
            };
            together = together.saturating_add(*tree);
            named = named.saturating_add(paths[root]);
        }
    }
    if together > MAX_MODEL_ENTITIES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the model's scenes spawn {together} entities together, a node, a mesh's primitive or a light \
                 each, as the canvas's loader builds every scene of the file, and a model's spawn at most \
                 {MAX_MODEL_ENTITIES}"
            ),
            "join the model's objects into fewer, such as with Blender's Join or `gltf-transform flatten` and \
             `gltf-transform join`, and keep the one scene the canvas shows",
        ));
    }
    Ok(named)
}

/// What the nodes of a model's scene draw: their triangles, the entities they spawn, their bounds, and the lights they
/// instance, its suns, its point lights and its spot lights.
#[derive(Default)]
struct Drawn {
    triangles: u64,
    entities: u64,
    bounds: Option<Bounds>,
    lights: [u64; 3],
}

/// What the nodes `roots` of a model's scene and their children draw, `meshes` what each mesh holds and `lights` the
/// type of each of the model's punctual lights, which [`check_lights`] checked its nodes name: each node visited
/// once, as the loader spawns it, from a list of the nodes still to visit rather than by recursion, so that no chain
/// of nodes is too deep for the walk. A node reached twice, which glTF does not allow and which could make the walk
/// endless, is refused; and so is a node nested past [`MAX_MODEL_DEPTH`], a number of its transform past
/// [`MAX_MODEL_NUMBER`] or a place it is put at that no number holds, a corner of a mesh it shows past
/// [`MAX_MODEL_NUMBER`] from the origin, and the scene once it spawns more than [`MAX_MODEL_ENTITIES`] or draws more
/// than [`MAX_MODEL_TRIANGLES`].
fn walk(
    gltf: &Gltf,
    (meshes, lights): (&[MeshFacts], &[PunctualType]),
    roots: &[usize],
) -> Result<Drawn, Failure> {
    let mut drawn = Drawn::default();
    let mut seen = HashSet::new();
    // Each node still to visit, with the transform of the node above it and how deep it is, a root 1 deep.
    let mut pending: Vec<(usize, Matrix, usize)> = roots
        .iter()
        .rev()
        .map(|&root| (root, IDENTITY, 1))
        .collect();
    while let Some((index, parent, depth)) = pending.pop() {
        let Some(node) = gltf.nodes.get(index) else {
            return Err(outside(format!(
                "scene names node {index}, and the model has {}",
                gltf.nodes.len()
            )));
        };
        if !seen.insert(index) {
            return Err(bad(
                format!(
                    "the model's node {index} is reached twice in its scene, which glTF does not allow"
                ),
                "export the model again",
            ));
        }
        if depth > MAX_MODEL_DEPTH {
            return Err(bad(
                format!(
                    "the model's node {index} is nested {depth} deep, and a model's nodes nest at most \
                     {MAX_MODEL_DEPTH} deep"
                ),
                "export the model with its transforms applied, or join the nested nodes into fewer",
            ));
        }
        let own = match node.matrix {
            Some(matrix) => {
                check_model_numbers(|| format!("node {index}, in its `matrix`,"), &matrix)?;
                matrix
            }
            None => {
                let translation = node.translation.unwrap_or([0.0; 3]);
                let rotation = node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
                let scale = node.scale.unwrap_or([1.0; 3]);
                check_model_numbers(
                    || format!("node {index}, in its `translation`, `rotation` or `scale`,"),
                    &[&translation[..], &rotation[..], &scale[..]].concat(),
                )?;
                trs(translation, rotation, scale)
            }
        };
        let matrix = times(&parent, &own);
        if matrix.iter().any(|number| !number.is_finite()) {
            return Err(bad(
                format!(
                    "the model's node {index} is placed, through the nodes above it, where no number reaches"
                ),
                "export the model in metres, with its transforms applied",
            ));
        }
        drawn.entities = drawn.entities.saturating_add(1);
        if let Some(light) = node.light().and_then(|light| lights.get(light)) {
            drawn.entities = drawn.entities.saturating_add(1);
            let kind = match light {
                PunctualType::Directional => 0,
                PunctualType::Point => 1,
                _ => 2,
            };
            drawn.lights[kind] = drawn.lights[kind].saturating_add(1);
        }
        if let Some(mesh_index) = node.mesh {
            let Some(mesh) = meshes.get(mesh_index) else {
                return Err(outside(format!(
                    "node {index} names mesh {mesh_index}, and the model has {}",
                    meshes.len()
                )));
            };
            drawn.entities = drawn.entities.saturating_add(mesh.primitives);
            drawn.triangles = drawn.triangles.saturating_add(mesh.triangles);
            for shown in &mesh.boxes {
                for corner in corners(shown) {
                    let point = transformed(&matrix, corner);
                    check_model_numbers(
                        || format!("node {index} shows its mesh reaching a corner that"),
                        &point,
                    )?;
                    drawn.bounds = Some(grown(drawn.bounds, point));
                }
            }
        }
        if drawn.entities > MAX_MODEL_ENTITIES {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the model's scene spawns more than {MAX_MODEL_ENTITIES} entities, a node, a mesh's \
                     primitive or a light each, and a model's spawns at most {MAX_MODEL_ENTITIES}"
                ),
                "join the model's objects into fewer, such as with Blender's Join or `gltf-transform flatten` \
                 and `gltf-transform join`",
            ));
        }
        if drawn.triangles > MAX_MODEL_TRIANGLES {
            return Err(too_many_triangles(
                "the model's scene draws more than",
                MAX_MODEL_TRIANGLES,
            ));
        }
        for &child in node.children.iter().rev() {
            pending.push((child, matrix, depth + 1));
        }
    }
    Ok(drawn)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// A GLB of `json`, its buffer `bin`, each chunk padded to four bytes as the format asks.
    pub(crate) fn glb(json: &serde_json::Value, bin: &[u8]) -> Vec<u8> {
        let mut text = json.to_string().into_bytes();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut binary = bin.to_vec();
        while !binary.len().is_multiple_of(4) {
            binary.push(0);
        }
        let length = 12
            + 8
            + text.len()
            + if binary.is_empty() {
                0
            } else {
                8 + binary.len()
            };
        let mut file = Vec::new();
        file.extend_from_slice(GLB_MAGIC);
        file.extend_from_slice(&2_u32.to_le_bytes());
        file.extend_from_slice(&u32::try_from(length).unwrap().to_le_bytes());
        file.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
        file.extend_from_slice(&JSON_CHUNK.to_le_bytes());
        file.extend_from_slice(&text);
        if !binary.is_empty() {
            file.extend_from_slice(&u32::try_from(binary.len()).unwrap().to_le_bytes());
            file.extend_from_slice(&BIN_CHUNK.to_le_bytes());
            file.extend_from_slice(&binary);
        }
        file
    }

    /// A unit cube's eight corners and its twelve triangles' indices, as a GLB's buffer: 96 bytes of positions, then
    /// 72 of indices.
    fn cube_buffer() -> Vec<u8> {
        let mut bytes = Vec::new();
        for corner in 0..8_u32 {
            for axis in 0..3 {
                let at: f32 = if corner & (1 << axis) == 0 { -0.5 } else { 0.5 };
                bytes.extend_from_slice(&at.to_le_bytes());
            }
        }
        let faces: [u16; 36] = [
            0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4,
            6, 1, 3, 5, 3, 7, 5,
        ];
        for index in faces {
            bytes.extend_from_slice(&index.to_le_bytes());
        }
        bytes
    }

    /// The JSON of a cube, its node at `translation` and scaled by `scale`, its buffer given by `buffer`.
    fn cube_json(
        buffer: serde_json::Value,
        translation: [f64; 3],
        scale: f64,
    ) -> serde_json::Value {
        json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0, "translation": translation, "scale": [scale, scale, scale]}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 8, "type": "VEC3",
                 "min": [-0.5, -0.5, -0.5], "max": [0.5, 0.5, 0.5]},
                {"bufferView": 1, "componentType": 5123, "count": 36, "type": "SCALAR"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 96},
                {"buffer": 0, "byteOffset": 96, "byteLength": 72}
            ],
            "buffers": [buffer]
        })
    }

    pub(crate) fn cube_glb() -> Vec<u8> {
        glb(
            &cube_json(json!({"byteLength": 168}), [0.0, 1.0, 0.0], 2.0),
            &cube_buffer(),
        )
    }

    fn refused(bytes: &[u8]) -> Failure {
        read_model(bytes, &mut no_files).expect_err("refused")
    }

    #[test]
    fn a_glb_is_read_for_its_triangles_and_its_bounds_through_its_nodes() {
        let file = cube_glb();
        let facts = read_model(&file, &mut no_files).unwrap();
        assert_eq!(
            facts,
            ModelFacts {
                format: ModelFormat::Glb,
                size: file.len() as u64,
                scene: 0,
                triangles: 12,
                entities: 2,
                images: 0,
                pixels: 0,
                // Its accessors' 480 bytes, its binary chunk's 168, which the loader holds beside them (canvas #60),
                // and the path of names to its one node, as the loader builds one for each node: a name of 32 bytes
                // beside its text, `GltfNode0`.
                decoded: 480 + 168 + 41,
                animations: 0,
                animation_names: Vec::new(),
                suns: 0,
                point_lights: 0,
                spot_lights: 0,
                bounds: [[-1.0, 0.0, -1.0], [1.0, 2.0, 1.0]],
            }
        );
    }

    #[test]
    fn a_gltf_with_its_buffer_in_a_data_uri_is_read_and_one_that_names_a_file_is_refused_with_how_to_pack_it()
     {
        let encoded = base64::engine::general_purpose::STANDARD.encode(cube_buffer());
        let inline = cube_json(
            json!({"byteLength": 168, "uri": format!("data:application/octet-stream;base64,{encoded}")}),
            [0.0; 3],
            1.0,
        );
        let facts = read_model(inline.to_string().as_bytes(), &mut no_files).unwrap();
        assert_eq!(facts.format, ModelFormat::Gltf);
        assert_eq!(facts.bounds, [[-0.5; 3], [0.5; 3]]);
        let beside = cube_json(json!({"byteLength": 168, "uri": "cube.bin"}), [0.0; 3], 1.0);
        let failure = refused(beside.to_string().as_bytes());
        assert_eq!(failure.code, Code::BadContent);
        assert_eq!(
            failure.message,
            "the model names a file beside it, `cube.bin`, and the canvas reads a model's files from its store, by \
             their store names alone"
        );
        assert_eq!(failure.hint, ONE_FILE_HINT);
        let mut image = cube_json(json!({"byteLength": 168, "uri": "cube.bin"}), [0.0; 3], 1.0);
        image["buffers"][0]["uri"] =
            json!(format!("data:application/octet-stream;base64,{encoded}"));
        image["images"] = json!([{"uri": "textures/wood.png"}]);
        assert_eq!(
            refused(image.to_string().as_bytes()).message,
            "the model names a file beside it, `textures/wood.png`, and the canvas reads a model's files from its \
             store, by their store names alone"
        );
    }

    #[test]
    fn a_glb_whose_header_or_parts_do_not_hold_together_is_refused() {
        let file = cube_glb();
        // Cut short, its header says more than it holds.
        assert!(
            refused(&file[..file.len() - 4])
                .message
                .contains("header says")
        );
        let mut version = file.clone();
        version[4] = 1;
        assert!(refused(&version).message.contains("version 1"));
        // A buffer view past its buffer, and an accessor past its view.
        let past_view = cube_json(json!({"byteLength": 168}), [0.0; 3], 1.0);
        let mut view = past_view.clone();
        view["bufferViews"][1]["byteLength"] = json!(80);
        assert!(
            refused(&glb(&view, &cube_buffer()))
                .message
                .contains("`bufferViews[1]` reaches past its buffer")
        );
        let mut accessor = past_view;
        accessor["accessors"][0]["count"] = json!(9);
        assert!(
            refused(&glb(&accessor, &cube_buffer()))
                .message
                .contains("`accessors[0]` reaches past its buffer view")
        );
        // A buffer that says more than the binary chunk holds.
        let mut long = cube_json(json!({"byteLength": 400}), [0.0; 3], 1.0);
        long["asset"]["generator"] = json!("test");
        assert!(
            refused(&glb(&long, &cube_buffer()))
                .message
                .contains("says 400 bytes")
        );
        assert_eq!(refused(b"not a model").code, Code::BadContent);
    }

    #[test]
    fn a_model_file_keeps_to_the_parted_cap_its_json_to_the_content_cap_and_a_glbs_chunk_counts_as_read()
     {
        // A model's file may be as large as a content put in parts, and no larger (canvas #60): a file of zeros, which
        // the allocator gives without touching, is refused by its length alone.
        let past = vec![0_u8; usize::try_from(MAX_PARTED_BYTES).unwrap() + 1];
        let failure = refused(&past);
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::TooLarge,
                format!(
                    "the model holds {} bytes, past the cap of {MAX_PARTED_BYTES}",
                    MAX_PARTED_BYTES + 1
                )
            )
        );
        // Its JSON keeps to one content's cap, checked before it is read: a GLB whose header says a JSON chunk past
        // it, which it does not even hold, is refused for that, and a glTF of more JSON than that is too.
        let mut header = b"glTF".to_vec();
        header.extend_from_slice(&2_u32.to_le_bytes());
        header.extend_from_slice(&20_u32.to_le_bytes());
        header.extend_from_slice(&u32::try_from(MAX_CONTENT_BYTES + 1).unwrap().to_le_bytes());
        header.extend_from_slice(b"JSON");
        let failure = refused(&header);
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::TooLarge,
                format!(
                    "the GLB's JSON chunk holds {} bytes of JSON, and a model's JSON holds at most \
                     {MAX_CONTENT_BYTES}",
                    MAX_CONTENT_BYTES + 1
                )
            )
        );
        let mut gltf = cube_json(json!({"byteLength": 168}), [0.0; 3], 1.0)
            .to_string()
            .into_bytes();
        gltf.resize(MAX_CONTENT_BYTES + 1, b' ');
        let failure = refused(&gltf);
        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure
                .message
                .starts_with("the glTF holds 16777217 bytes of JSON"),
            "{failure:?}"
        );
        // Only a GLB of version 2 that starts with its JSON chunk says its JSON's length there: a GLB of glTF 1.0,
        // whose word there is its whole length, and one whose binary chunk comes first, are refused for what they
        // are, not for JSON they do not hold.
        let mut first = b"glTF".to_vec();
        first.extend_from_slice(&1_u32.to_le_bytes());
        first.extend_from_slice(&40_u32.to_le_bytes());
        first.extend_from_slice(&(20_u32 * 1024 * 1024).to_le_bytes());
        first.extend_from_slice(&0_u32.to_le_bytes());
        first.resize(40, b' ');
        let failure = refused(&first);
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::BadContent,
                "the GLB is of version 1, and the canvas reads version 2"
            )
        );
        let mut bin_first = b"glTF".to_vec();
        bin_first.extend_from_slice(&2_u32.to_le_bytes());
        bin_first.extend_from_slice(&28_u32.to_le_bytes());
        bin_first.extend_from_slice(&(20_u32 * 1024 * 1024).to_le_bytes());
        bin_first.extend_from_slice(&BIN_CHUNK.to_le_bytes());
        bin_first.resize(28, 0);
        let failure = refused(&bin_first);
        assert_eq!(failure.code, Code::BadContent, "{failure:?}");
        // Its first chunk, as the header says, runs past the file's end; one that fits is refused as no JSON.
        assert!(failure.message.contains("cut short"), "{failure:?}");
        let mut bin_fits = b"glTF".to_vec();
        bin_fits.extend_from_slice(&2_u32.to_le_bytes());
        bin_fits.extend_from_slice(&24_u32.to_le_bytes());
        bin_fits.extend_from_slice(&4_u32.to_le_bytes());
        bin_fits.extend_from_slice(&BIN_CHUNK.to_le_bytes());
        bin_fits.resize(24, 0);
        assert_eq!(
            refused(&bin_fits).message,
            "the GLB does not start with its JSON chunk"
        );
        // A file past one content's cap that is no GLB is read as a glTF, all JSON, and refused as one.
        let failure = refused(&vec![7_u8; MAX_CONTENT_BYTES + 1]);
        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure
                .message
                .starts_with("the glTF holds 16777217 bytes of JSON"),
            "{failure:?}"
        );
        // A GLB's binary chunk counts in what it takes as read, whole, as the loader holds it: bytes no accessor reads
        // count too.
        let still = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        let mut longer = cube_buffer();
        longer.resize(longer.len() + 4000, 0);
        let padded = glb(
            &cube_json(json!({"byteLength": 168}), [0.0; 3], 1.0),
            &longer,
        );
        let facts = read_model(&padded, &mut no_files).unwrap();
        assert_eq!(facts.decoded, still.decoded + 4000);
    }

    /// A cube's GLB with its JSON changed by `change`.
    fn cube_with(change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut json = cube_json(json!({"byteLength": 168}), [0.0; 3], 1.0);
        change(&mut json);
        glb(&json, &cube_buffer())
    }

    /// Appends `item` to the list `json[list]`.
    fn push(json: &mut serde_json::Value, list: &str, item: serde_json::Value) {
        json[list].as_array_mut().unwrap().push(item);
    }

    #[test]
    fn a_model_whose_numbers_or_bounds_no_number_holds_is_refused_and_a_scene_holds_none_of_them() {
        // The critic's model: positions of 1e308 each way, scaled by 10, read as bounds of infinities and NaNs.
        let failure = refused(&cube_with(|json| {
            json["accessors"][0]["min"] = json!([-1e308, -1e308, -1e308]);
            json["accessors"][0]["max"] = json!([1e308, 1e308, 1e308]);
            json["nodes"][0]["scale"] = json!([10, 10, 10]);
        }));
        assert_eq!(failure.code, Code::BadContent);
        assert_eq!(
            failure.message,
            "the model's accessor 0, a mesh's positions, in its `min` or `max`, holds -1e308, and a model's numbers \
             are at most 10,000,000 in magnitude"
        );
        assert!(
            refused(&cube_with(
                |json| json["nodes"][0]["translation"] = json!([0, 2e7, 0])
            ))
            .message
            .contains("node 0, in its `translation`, `rotation` or `scale`, holds 20000000")
        );
        assert!(
            refused(&cube_with(|json| {
                json["nodes"][0] = json!({"mesh": 0,
                    "matrix": [1e308, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]});
            }))
            .message
            .contains("node 0, in its `matrix`, holds")
        );
        // Each number within the cap, the mesh reaches past it: positions of 10,000 scaled by 10,000.
        assert!(
            refused(&cube_with(|json| {
                json["accessors"][0]["min"] = json!([-1e4, -1e4, -1e4]);
                json["accessors"][0]["max"] = json!([1e4, 1e4, 1e4]);
                json["nodes"][0]["scale"] = json!([1e4, 1e4, 1e4]);
            }))
            .message
            .contains("node 0 shows its mesh reaching a corner that holds")
        );
        // Each scale within the cap, a chain of them puts its mesh where no number reaches.
        let far = refused(&cube_with(|json| {
            let nodes: Vec<_> = (0..50)
                .map(|index| match index {
                    49 => json!({"mesh": 0}),
                    _ => json!({"children": [index + 1], "scale": [1e7, 1e7, 1e7]}),
                })
                .collect();
            json["nodes"] = json!(nodes);
        }));
        assert!(
            far.message
                .ends_with("through the nodes above it, where no number reaches"),
            "{far:?}"
        );

        // A scene whose nodes put a model's bounds where no number reaches, or make them no number, holds none of
        // them: it is refused before it is kept.
        let hash = ContentHash::of(b"model");
        let facts = |bounds: Bounds| ModelFacts {
            bounds,
            ..read_model(&cube_glb(), &mut no_files).unwrap()
        };
        let scene = |scale: f64| -> Scene {
            serde_json::from_value(
                json!({"nodes": [{"model": hash.as_str(), "scale": scale}, {"model": hash.as_str()}]}),
            )
            .unwrap()
        };
        let models = |bounds: Bounds| BTreeMap::from([(hash.to_string(), facts(bounds))]);
        assert_eq!(
            scene(2.0).check_models(&models([[-1.0; 3], [1.0; 3]])),
            Ok(Some([[-2.0; 3], [2.0; 3]]))
        );
        let wide = models([[-f64::MAX; 3], [f64::MAX; 3]]);
        let infinite = scene(10.0).check_models(&wide).unwrap_err();
        assert_eq!(
            (infinite.code, infinite.message.as_str()),
            (
                Code::BadContent,
                "the scene's nodes put what they show where no number reaches"
            )
        );
        // Infinities times a scale of 0 are no number, which a box's `min` and `max` would pass over.
        let none = scene(0.0)
            .check_models(&models([[f64::NEG_INFINITY; 3], [f64::INFINITY; 3]]))
            .unwrap_err();
        assert_eq!(none.code, Code::BadContent, "{none:?}");
    }

    #[test]
    fn a_model_that_claims_more_than_any_model_draws_is_refused_before_it_is_loaded() {
        let sparse = |count: u64, changes: u64, of: &str| {
            json!({"componentType": 5126, "count": count, "type": of, "min": [0, 0, 0], "max": [1, 1, 1],
                   "sparse": {"count": changes, "indices": {"bufferView": 1, "componentType": 5123},
                              "values": {"bufferView": 0}}})
        };
        let unshown = |accessor: serde_json::Value, mode: u32| {
            cube_with(|json| {
                push(json, "accessors", accessor);
                push(
                    json,
                    "meshes",
                    json!({"primitives": [{"attributes": {"POSITION": 2}, "mode": mode}]}),
                );
            })
        };
        // The critic's model: a sparse accessor of a billion elements, its file holding one, in a mesh no node shows.
        let billion = refused(&unshown(sparse(1_000_000_000, 1, "VEC3"), 4));
        assert_eq!(billion.code, Code::TooLarge);
        assert_eq!(
            billion.message,
            "the model's `accessors[2]` says it holds 1000000000 elements, and an accessor holds at most 6000000"
        );
        // Drawn as points, it draws no triangle, and is refused all the same.
        assert_eq!(
            refused(&unshown(sparse(1_000_000_000, 1, "VEC3"), 0)).code,
            Code::TooLarge
        );
        // Each accessor within the cap, together they take more than the loader may read: four accessors of
        // 5,000,000 4x4 matrices, 320,000,000 bytes each, with the cube's accessors, 240 bytes once and 240 again as
        // its primitive reads them, and its binary chunk's 168.
        let matrices = refused(&cube_with(|json| {
            let mut matrices = sparse(5_000_000, 1, "MAT4");
            matrices.as_object_mut().unwrap().remove("min");
            for _ in 0..4 {
                push(json, "accessors", matrices.clone());
            }
        }));
        assert_eq!(matrices.code, Code::TooLarge);
        assert!(
            matrices
                .message
                .starts_with(
                    "the model takes 1280000689 bytes as the canvas reads it, 1280000480 for its accessors, 168 for \
                     its binary chunk, 41 for its nodes' paths of names, and"
                ),
            "{matrices:?}"
        );
        // A mesh no node shows still holds triangles the loader loads: a strip of 2,000,001, with the cube's 12.
        let strip = refused(&unshown(sparse(2_000_003, 1, "VEC3"), 5));
        assert_eq!(
            (strip.code, strip.message.as_str()),
            (
                Code::TooLarge,
                "the model's meshes hold 2000013 triangles, and a model holds at most 2000000"
            )
        );
        // A sparse accessor's own parts are checked as an accessor's are.
        for (changes, indices, values, says) in [
            (0, 1, 0, "`accessors[2].sparse` changes 0 elements"),
            (9, 1, 0, "`accessors[2].sparse` changes 9 elements"),
            (1, 7, 0, "`accessors[2].sparse.indices` names buffer view 7"),
            (
                8,
                1,
                1,
                "`accessors[2].sparse.values` reaches past its buffer view of 72 bytes",
            ),
        ] {
            let mut accessor = sparse(8, changes, "VEC3");
            accessor["sparse"]["indices"]["bufferView"] = json!(indices);
            accessor["sparse"]["values"]["bufferView"] = json!(values);
            let failure = refused(&unshown(accessor, 4));
            assert!(failure.message.contains(says), "{says}: {failure:?}");
        }
        let mut floats = sparse(8, 1, "VEC3");
        floats["sparse"]["indices"]["componentType"] = json!(5126);
        assert!(
            refused(&unshown(floats, 4))
                .message
                .contains("`accessors[2].sparse.indices` are of component type 5126")
        );
        // Every mesh's accessors are there, shown or not.
        let missing = refused(&cube_with(|json| {
            push(
                json,
                "meshes",
                json!({"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 9}}]}),
            );
        }));
        assert_eq!(
            missing.message,
            "the model's `meshes[1].primitives[0]` names accessor 9, and the model has 2"
        );
    }

    #[test]
    fn an_accessor_of_no_element_or_a_stride_gltf_does_not_allow_is_refused() {
        assert!(
            refused(&cube_with(|json| json["accessors"][0]["count"] = json!(0)))
                .message
                .contains("`accessors[0]` holds no element")
        );
        let stride = |stride: u64| {
            read_model(
                &cube_with(|json| {
                    json["bufferViews"][0]["byteStride"] = json!(stride);
                }),
                &mut no_files,
            )
        };
        assert!(stride(12).is_ok());
        assert!(stride(4).unwrap_err().message.contains(
            "takes 12 bytes an element, and the `byteStride` of its buffer view, 4, is less"
        ));
        for wrong in [2, 6, 256] {
            assert!(
                stride(wrong).unwrap_err().message.contains(&format!(
                    "has a `byteStride` of {wrong}, and glTF's is 4 to 252"
                )),
                "{wrong}"
            );
        }
    }

    /// A cube's GLB whose scene is a chain of `depth` nodes, each the child of the one before, the last showing the
    /// cube.
    fn chain(depth: usize) -> Vec<u8> {
        cube_with(|json| {
            let nodes: Vec<_> = (0..depth)
                .map(|index| {
                    if index + 1 == depth {
                        json!({"mesh": 0})
                    } else {
                        json!({"children": [index + 1]})
                    }
                })
                .collect();
            json["nodes"] = json!(nodes);
        })
    }

    #[test]
    fn a_model_of_too_many_entities_or_nodes_nested_too_deep_is_refused_and_so_is_a_scene_of_too_many()
     {
        let deepest = read_model(&chain(MAX_MODEL_DEPTH), &mut no_files).unwrap();
        assert_eq!(deepest.entities, MAX_MODEL_DEPTH as u64 + 1);
        assert_eq!(deepest.bounds, [[-0.5; 3], [0.5; 3]]);
        let deeper = refused(&chain(MAX_MODEL_DEPTH + 1));
        assert_eq!(
            deeper.message,
            "the model's node 64 is nested 65 deep, and a model's nodes nest at most 64 deep"
        );
        // A chain as long as the cap of entities allows is walked without recursion, and refused for its depth.
        let longest = usize::try_from(MAX_MODEL_ENTITIES).unwrap() - 1;
        assert_eq!(
            refused(&chain(longest)).message,
            deeper.message,
            "a chain of {longest}"
        );
        // A node that holds itself would make the walk endless: it is its own ancestor.
        assert!(
            refused(&cube_with(|json| json["nodes"][0]["children"] = json!([0])))
                .message
                .starts_with("the model's node 0 is its own ancestor")
        );
        // A node a scene names twice is reached twice.
        assert!(
            refused(&cube_with(|json| json["scenes"][0]["nodes"] = json!([0, 0])))
                .message
                .contains("node 0 is reached twice")
        );
        // 9,999 nodes of nothing and the cube's node and primitive: one past the cap.
        let many = refused(&cube_with(|json| {
            let roots: Vec<usize> = (0..10_000).collect();
            json["scenes"][0]["nodes"] = json!(roots);
            for _ in 0..9_999 {
                push(json, "nodes", json!({}));
            }
        }));
        assert_eq!(many.code, Code::TooLarge, "{many:?}");
        assert!(
            many.message
                .starts_with("the model's scenes spawn 10001 entities together"),
            "{many:?}"
        );

        // A scene's nodes spawn their model's entities each.
        let hash = ContentHash::of(b"model");
        let models = BTreeMap::from([(
            hash.to_string(),
            ModelFacts {
                entities: MAX_MODEL_ENTITIES,
                ..read_model(&cube_glb(), &mut no_files).unwrap()
            },
        )]);
        let nodes = |count: usize| -> Scene {
            serde_json::from_value(json!({"nodes": vec![json!({"model": hash.as_str()}); count]}))
                .unwrap()
        };
        assert!(nodes(10).check_models(&models).is_ok());
        let crowded = nodes(11).check_models(&models).unwrap_err();
        assert_eq!(
            (crowded.code, crowded.message.as_str()),
            (
                Code::TooLarge,
                "the scene's nodes spawn 110000 entities with their models, and a scene spawns at most 100000"
            )
        );
    }

    #[test]
    fn a_scene_keeps_its_rules_and_each_fault_is_told_at_its_place() {
        let hash = ContentHash::of(b"model");
        let node = |extra: serde_json::Value| {
            let mut node = json!({"model": hash.as_str()});
            node.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            node
        };
        let scene = |nodes: Vec<serde_json::Value>, more: serde_json::Value| {
            let mut scene = json!({"nodes": nodes});
            scene
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            serde_json::from_value::<Scene>(scene).unwrap()
        };
        let good = scene(
            vec![node(
                json!({"id": "a", "move": [1, 2, 3], "turn": 30, "scale": [1, 2, 1]}),
            )],
            json!({"camera": {"yaw": 10, "pitch": -89, "distance": 4, "fov": 120}, "size": [320, 200],
                   "background": "gray"}),
        );
        assert_eq!(good.check(), Ok(()));
        assert_eq!(good.nodes[0].turn_degrees(), [0.0, 30.0, 0.0]);
        assert_eq!(good.nodes[0].scale_factors(), [1.0, 2.0, 1.0]);
        let place = |nodes: Vec<serde_json::Value>, more: serde_json::Value| {
            let failure = scene(nodes, more).check().unwrap_err();
            (failure.code, failure.message)
        };
        assert_eq!(place(vec![], json!({})).0, Code::BadContent);
        assert_eq!(
            place(
                vec![node(json!({"id": "a"})), node(json!({"id": "a"}))],
                json!({})
            )
            .1,
            "`content.nodes[1].id` is `a`, which an earlier node of the scene gives too"
        );
        assert!(
            place(vec![node(json!({"move": [0, 2e6, 0]}))], json!({}))
                .1
                .starts_with("`content.nodes[0].move` holds 2000000")
        );
        assert!(
            place(vec![node(json!({}))], json!({"camera": {"pitch": 90}}))
                .1
                .starts_with("`content.camera.pitch` is 90")
        );
        assert!(
            place(vec![node(json!({}))], json!({"camera": {"distance": 0}}))
                .1
                .starts_with("`content.camera.distance` is 0")
        );
        assert!(
            place(vec![node(json!({}))], json!({"camera": {"fov": 5}}))
                .1
                .starts_with("`content.camera.fov` is 5")
        );
        assert!(
            place(vec![node(json!({}))], json!({"size": [0, 10]}))
                .1
                .starts_with("`content.size` is")
        );
        assert!(
            place(vec![node(json!({}))], json!({"background": "mauve"}))
                .1
                .starts_with("`content.background` is `mauve`")
        );
        assert_eq!(
            place(vec![node(json!({})); MAX_SCENE_NODES + 1], json!({})).0,
            Code::TooLarge
        );
        let many: Vec<_> = (0..=MAX_SCENE_MODELS)
            .map(|index| json!({"model": ContentHash::of(&index.to_le_bytes()).as_str()}))
            .collect();
        assert_eq!(place(many, json!({})).0, Code::TooLarge);
        // A field no node takes, two geometry keys, and a turn of two numbers, do not read.
        for (wire, said) in [
            (node(json!({"colour": "red"})), "unknown field `colour`"),
            (
                node(json!({"box": [1, 1, 1]})),
                "a node gives `box` and `model`",
            ),
            (json!({"color": "red"}), "a node needs one geometry key"),
            (node(json!({"turn": [1, 2]})), "invalid length 2"),
            (json!({"light": "moon"}), "unknown variant `moon`"),
        ] {
            let error = serde_json::from_value::<Scene>(json!({"nodes": [wire]}))
                .unwrap_err()
                .to_string();
            assert!(error.contains(said), "{error}");
        }
    }

    /// The code and the message of the failure a scene of `nodes`, and the fields `more`, is refused with.
    fn refused_scene(nodes: serde_json::Value, more: serde_json::Value) -> (Code, String) {
        let mut scene = json!({"nodes": nodes});
        scene
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let scene: Scene = serde_json::from_value(scene).unwrap();
        let failure = scene.check().expect_err("the scene is refused");
        (failure.code, failure.message)
    }

    #[test]
    fn every_node_reads_back_the_same_from_its_wire_form_and_keeps_its_rules() {
        let nodes = json!([
            {"model": ContentHash::of(b"model").as_str(), "id": "chair", "move": [0.0, 0.0, 0.0], "turn": 30.0},
            {"box": [1.2, 0.1, 1.2], "move": [0.0, -0.05, 0.0], "color": "gray", "roughness": 0.8, "metallic": 0.0},
            {"sphere": 0.5, "color": "#808080", "unlit": true},
            {"cylinder": [0.2, 1.0], "scale": [1.0, 2.0, 1.0]},
            {"cone": [0.3, 0.6], "turn": [90.0, 0.0, 0.0]},
            {"plane": [4.0, 4.0], "scale": 2.0},
            {"light": "sun", "aim": [0.0, 0.0, 0.0], "move": [1.0, 2.0, 3.0], "strength": 0.5, "shadows": false},
            {"light": "point", "move": [0.0, 2.0, 0.0], "range": 5.0, "color": "yellow"},
            {"group": [
                {"light": "spot", "move": [2.0, 3.0, 2.0], "aim": [0.0, 0.5, 0.0], "angle": 20.0, "shadows": true},
                {"group": [{"box": [1.0, 1.0, 1.0], "id": "inner"}], "move": [0.0, 1.0, 0.0]}
            ], "id": "rig", "turn": 45.0}
        ]);
        let wire = json!({"nodes": nodes, "ground": {"color": "#303030", "y": 0.0, "radius": 10.0},
                          "ambient": 0.5, "tonemapping": false});
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(scene.check(), Ok(()));
        assert_eq!(serde_json::to_value(&scene).unwrap(), wire);
        assert_eq!(count_nodes(&scene.nodes), 12);
        assert!(!Scene::neutral_sun(&scene.nodes, &BTreeMap::new()));
        assert!(scene.nodes[6].geometry == NodeGeometry::Light(LightKind::Sun));
        assert!(!scene.nodes[6].casts_shadows() && !scene.nodes[7].casts_shadows());
        assert!(scene.nodes[8].held()[0].casts_shadows());
        // No ground reads as `false`, and writes back so.
        let bare: Scene =
            serde_json::from_value(json!({"nodes": [{"box": [1, 1, 1]}], "ground": false}))
                .unwrap();
        assert_eq!(bare.ground, Some(Ground::None));
        assert_eq!(serde_json::to_value(&bare).unwrap()["ground"], json!(false));
        assert!(Scene::neutral_sun(&bare.nodes, &BTreeMap::new()));
        assert!(
            serde_json::from_value::<Scene>(json!({"nodes": [{"box": [1, 1, 1]}], "ground": true}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<Scene>(
                json!({"nodes": [{"box": [1, 1, 1]}], "ground": {"colour": "red"}})
            )
            .is_err()
        );
    }

    #[test]
    fn a_nodes_fault_is_told_at_its_place_inside_its_groups() {
        for (nodes, more, code, said) in [
            (
                json!([{"box": [1, 1, 1], "range": 2}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].range` is given, and a box takes no `range`",
            ),
            (
                json!([{"group": [{"sphere": 1}, {"light": "sun", "angle": 10}]}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].group[1].angle` is given, and a sun takes no `angle`",
            ),
            (
                json!([{"light": "point", "aim": [0, 0, 0], "move": [0, 1, 0]}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].aim` is given, and a point light takes no `aim`",
            ),
            (
                json!([{"model": ContentHash::of(b"m").as_str(), "color": "red"}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].color` is given, and a model takes no `color`",
            ),
            (
                json!([{"group": [{"box": [1, 1, 1]}], "unlit": true}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].unlit` is given, and a group takes no `unlit`",
            ),
            (
                json!([{"box": [1, 0, 1]}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].box` is [1.0, 0.0, 1.0], and a box's sides are above 0",
            ),
            (
                json!([{"sphere": -1}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].sphere` is [-1.0]",
            ),
            (
                json!([{"cone": [1, 2e6]}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].cone` holds 2000000",
            ),
            (
                json!([{"box": [1, 1, 1], "color": "mauve"}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].color` is `mauve`, which names no colour",
            ),
            (
                json!([{"box": [1, 1, 1], "roughness": 1.5}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].roughness` is 1.5, and a solid's roughness is 0 to 1",
            ),
            (
                json!([{"light": "sun", "strength": -1}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].strength` is -1",
            ),
            (
                json!([{"light": "spot", "range": 0}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].range` is 0",
            ),
            (
                json!([{"light": "spot", "angle": 95}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].angle` is 95, and a spot light's angle is above 0 to 90 degrees",
            ),
            (
                json!([{"light": "spot", "aim": [0, 0, 0], "turn": 10}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0]` gives both `turn` and `aim`",
            ),
            (
                json!([{"light": "sun", "aim": [1, 2, 3], "move": [1, 2, 3]}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[0].aim` is where the light stands",
            ),
            (
                json!([{"box": [1, 1, 1], "id": "a"}, {"group": [{"sphere": 1, "id": "a"}]}]),
                json!({}),
                Code::BadContent,
                "`content.nodes[1].group[0].id` is `a`, which an earlier node of the scene gives too",
            ),
            (
                json!([{"box": [1, 1, 1]}]),
                json!({"ground": {"radius": 0}}),
                Code::BadContent,
                "`content.ground.radius` is 0, and a ground's radius is above 0",
            ),
            (
                json!([{"box": [1, 1, 1]}]),
                json!({"ground": {"color": "mauve"}}),
                Code::BadContent,
                "`content.ground.color` is `mauve`",
            ),
            (
                json!([{"box": [1, 1, 1]}]),
                json!({"ground": {"y": 1e7}}),
                Code::BadContent,
                "`content.ground.y` holds 10000000",
            ),
            (
                json!([{"box": [1, 1, 1]}]),
                json!({"ambient": -0.5}),
                Code::BadContent,
                "`content.ambient` is -0.5, and the ambient light is at least 0",
            ),
        ] {
            let (got_code, message) = refused_scene(nodes.clone(), more);
            assert_eq!(got_code, code, "{nodes}: {message}");
            assert!(message.starts_with(said), "{nodes}: {message}");
        }
    }

    #[test]
    fn a_scene_past_its_nodes_lights_or_groups_caps_is_refused_at_the_node_that_passes_them() {
        // Groups and what they hold count as nodes: 1 group of 999 boxes is 1,000; one more box is past the cap.
        let boxes = |count: usize| vec![json!({"box": [1, 1, 1]}); count];
        let held = |count: usize| json!([{"group": boxes(count)}]);
        assert_eq!(
            serde_json::from_value::<Scene>(json!({"nodes": held(MAX_SCENE_NODES - 1)}))
                .unwrap()
                .check(),
            Ok(())
        );
        let (code, message) = refused_scene(held(MAX_SCENE_NODES), json!({}));
        assert_eq!(code, Code::TooLarge);
        assert!(
            message.starts_with("the scene holds 1001 nodes"),
            "{message}"
        );
        // Suns past 10, and point and spot lights past 64 together, inside groups too.
        let suns: Vec<_> = (0..=MAX_SCENE_SUNS)
            .map(|_| json!({"light": "sun"}))
            .collect();
        let (code, message) = refused_scene(json!([{"group": suns}]), json!({}));
        assert_eq!(
            (code, message.as_str()),
            (
                Code::TooLarge,
                "`content.nodes[0].group[10]` is one of 11 suns in the scene, and a scene holds at most 10"
            )
        );
        let mut lamps: Vec<_> = (0..MAX_SCENE_LAMPS / 2)
            .map(|_| json!({"light": "point"}))
            .collect();
        lamps.extend((0..MAX_SCENE_LAMPS / 2).map(|_| json!({"light": "spot"})));
        let mut scene = lamps.clone();
        scene.push(json!({"light": "sun"}));
        assert_eq!(
            serde_json::from_value::<Scene>(json!({"nodes": scene}))
                .unwrap()
                .check(),
            Ok(())
        );
        lamps.push(json!({"light": "spot"}));
        let (code, message) = refused_scene(json!(lamps), json!({}));
        assert_eq!(code, Code::TooLarge);
        assert!(
            message.starts_with("`content.nodes[64]` is one of 65 point and spot lights"),
            "{message}"
        );
        // Groups go 16 deep: a group inside 16 groups is refused, at its place.
        let nested = |depth: usize| {
            let mut node = json!({"box": [1, 1, 1]});
            for _ in 0..depth {
                node = json!({"group": [node]});
            }
            node
        };
        assert_eq!(
            serde_json::from_value::<Scene>(json!({"nodes": [nested(MAX_GROUP_DEPTH)]}))
                .unwrap()
                .check(),
            Ok(())
        );
        let (code, message) = refused_scene(json!([nested(MAX_GROUP_DEPTH + 1)]), json!({}));
        assert_eq!(code, Code::BadContent);
        assert!(
            message.starts_with(&format!(
                "`content.nodes[0]{}` is a group inside 16 groups",
                ".group[0]".repeat(MAX_GROUP_DEPTH)
            )),
            "{message}"
        );
    }

    #[test]
    fn a_scenes_bounds_take_in_its_solids_and_models_through_their_groups_and_no_light() {
        let hash = ContentHash::of(b"model");
        let models = BTreeMap::from([(
            hash.to_string(),
            read_model(&cube_glb(), &mut no_files).unwrap(),
        )]);
        let scene: Scene = serde_json::from_value(json!({"nodes": [
            {"box": [2, 1, 4], "move": [0, 0.5, 0]},
            {"group": [{"sphere": 0.5, "move": [1, 0, 0]}, {"light": "point", "move": [100, 100, 100]}],
             "move": [10, 0, 0], "scale": 2},
            {"light": "sun", "move": [-50, 0, 0], "aim": [0, 0, 0]},
            {"model": hash.as_str(), "move": [0, 0, -10]}
        ]}))
        .unwrap();
        // The box from -1 to 1, 0 to 1, -2 to 2; the sphere at 12 of radius 1; the cube from -1 to 1, 0 to 2, -11 to
        // -9; the lights nowhere.
        assert_eq!(
            scene.bounds(&models),
            Some([[-1.0, -1.0, -11.0], [13.0, 2.0, 2.0]])
        );
        // A scene of lights alone shows nothing, and is framed as a metre round the origin.
        let lights: Scene =
            serde_json::from_value(json!({"nodes": [{"light": "point", "move": [0, 3, 0]}]}))
                .unwrap();
        assert_eq!(lights.check_models(&BTreeMap::new()), Ok(None));
        assert_eq!(lights.pose(None, 1.0).target, [0.0; 3]);
        // Each solid's own bounds round its origin, a plane flat.
        assert_eq!(
            solid_bounds(&NodeGeometry::Cone([1.0, 2.0])),
            Some([[-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]])
        );
        assert_eq!(
            solid_bounds(&NodeGeometry::Plane([4.0, 2.0])),
            Some([[-2.0, 0.0, -1.0], [2.0, 0.0, 1.0]])
        );
        assert_eq!(solid_bounds(&NodeGeometry::Light(LightKind::Sun)), None);
        // The ground lies at the bounds' lowest y, under their centre, four times their radius; as given; or not.
        let bounds = Some([[-1.0, 2.0, -1.0], [3.0, 4.0, 1.0]]);
        let (centre, radius) = ground_disc(None, bounds).unwrap();
        assert_eq!(centre, [1.0, 2.0, 0.0]);
        assert!(
            (radius - GROUND_REACH * 6_f64.sqrt()).abs() < 1e-9,
            "{radius}"
        );
        let given = Ground::Disc(GroundDisc {
            color: None,
            y: Some(-3.0),
            radius: Some(7.0),
        });
        assert_eq!(
            ground_disc(Some(&given), bounds),
            Some(([1.0, -3.0, 0.0], 7.0))
        );
        assert_eq!(ground_disc(Some(&Ground::None), bounds), None);
    }

    #[test]
    fn a_document_past_a_boards_scenes_is_told_at_the_scene_that_passes_them() {
        let ids: Vec<Id> = (0..40).map(|n| Id::new(format!("i{n}")).unwrap()).collect();
        // Every other item a scene: the 17th scene is the item at 32.
        let items = |count: usize| -> Vec<(usize, &Id, bool)> {
            ids.iter()
                .take(count)
                .enumerate()
                .map(|(index, id)| (index, id, index % 2 == 0))
                .collect()
        };
        assert_eq!(board_scenes_problem(items(32)), None);
        let problem = board_scenes_problem(items(40)).unwrap();
        assert_eq!(
            (problem.at.as_str(), problem.item.as_ref(), problem.code),
            ("items[32]", Some(&ids[32]), Code::TooLarge)
        );
        assert_eq!(problem.message, board_scenes_failure().message);
    }

    #[test]
    fn a_node_moved_turned_scaled_or_aimed_is_the_same_but_placed_and_any_other_change_is_not() {
        let node = |wire: serde_json::Value| -> SceneNode { serde_json::from_value(wire).unwrap() };
        let rig = |at: f64, aim: f64, color: &str| {
            node(
                json!({"group": [{"light": "spot", "move": [at, 3, 0], "aim": [aim, 0, 0], "color": color},
                                  {"box": [1, 1, 1], "scale": at}], "turn": at}),
            )
        };
        assert!(rig(1.0, 0.0, "red").same_but_placed(&rig(2.0, 5.0, "red")));
        assert!(!rig(1.0, 0.0, "red").same_but_placed(&rig(1.0, 0.0, "blue")));
        let more = node(json!({"group": [{"light": "spot"}, {"box": [1, 1, 1]}, {"sphere": 1}]}));
        assert!(!rig(1.0, 0.0, "red").same_but_placed(&more));
        assert!(!node(json!({"box": [1, 1, 1]})).same_but_placed(&node(json!({"box": [1, 1, 2]}))));
    }

    #[test]
    fn a_scene_without_a_camera_frames_its_bounds_and_a_camera_given_keeps_its_own_numbers() {
        let hash = ContentHash::of(b"model");
        let facts = read_model(&cube_glb(), &mut no_files).unwrap();
        let models = BTreeMap::from([(hash.to_string(), facts)]);
        let scene: Scene = serde_json::from_value(json!({
            "nodes": [{"model": hash.as_str(), "move": [10, 0, 0], "turn": 90}]
        }))
        .unwrap();
        let bounds = scene.bounds(&models).unwrap();
        let near = |one: f64, other: f64| (one - other).abs() < 1e-9;
        for (got, want) in bounds
            .as_flattened()
            .iter()
            .zip([9.0, 0.0, -1.0, 11.0, 2.0, 1.0])
        {
            assert!(near(*got, want), "{bounds:?}");
        }
        let pose = scene.pose(Some(bounds), 1.6);
        assert_eq!(
            (pose.yaw, pose.pitch, pose.fov),
            (SCENE_YAW, SCENE_PITCH, SCENE_FOV)
        );
        assert_eq!(pose.target, [10.0, 1.0, 0.0]);
        // The sphere round the box, of radius sqrt(3), fills the vertical field of 45 degrees.
        assert!(near(
            pose.distance,
            3_f64.sqrt() / (22.5_f64).to_radians().sin()
        ));
        // Taller than wide, the narrower horizontal field frames it, from farther.
        assert!(scene.pose(Some(bounds), 0.5).distance > pose.distance);
        let eye = Pose {
            yaw: 90.0,
            pitch: 0.0,
            distance: 2.0,
            target: [0.0; 3],
            fov: 45.0,
        }
        .eye();
        assert!(
            near(eye[0], 2.0) && near(eye[1], 0.0) && near(eye[2], 0.0),
            "{eye:?}"
        );
        let given: Scene = serde_json::from_value(json!({
            "nodes": [{"model": hash.as_str()}],
            "camera": {"yaw": -45, "pitch": 10, "distance": 7, "target": [0, 0.5, 0], "fov": 30}
        }))
        .unwrap();
        assert_eq!(
            given.pose(Some(bounds), 1.0),
            Pose {
                yaw: -45.0,
                pitch: 10.0,
                distance: 7.0,
                target: [0.0, 0.5, 0.0],
                fov: 30.0
            }
        );
    }

    #[test]
    fn a_number_a_nodes_field_reads_from_the_state_is_held_to_what_a_put_lets_the_field_give() {
        let scene: Scene = serde_json::from_value(json!({"nodes": [
            {"box": [1.0, 1.0, 1.0], "move": ["far", "deep", "none"], "turn": ["wild", "none", 0.0],
             "scale": ["flat", "huge", "mirror"]},
            {"light": "point", "strength": "dark"},
            {"light": "point", "strength": "blinding"},
            {"box": [1.0, 1.0, 1.0], "scale": "none"}
        ]}))
        .unwrap();
        assert_eq!(scene.check(), Ok(()));
        let number = |name: &Id| match name.as_str() {
            "far" => Some(1e300),
            "deep" => Some(-1e300),
            "wild" => Some(-2e6),
            "flat" => Some(0.0),
            "huge" => Some(1e9),
            "mirror" => Some(-1e-9),
            "dark" => Some(-2.0),
            "blinding" => Some(1e300),
            "none" => Some(f64::NAN),
            _ => None,
        };
        let [boxed, dark, blinding, plain] = [0, 1, 2, 3].map(|index| &scene.nodes[index]);
        assert_eq!(
            boxed.place_with(&number),
            [MAX_SCENE_NUMBER, -MAX_SCENE_NUMBER, 0.0],
            "a move within the bounds either side, a number that is none as 0"
        );
        assert_eq!(boxed.turn_with(&number), [-MAX_SCENE_NUMBER, 0.0, 0.0]);
        assert_eq!(
            boxed.scale_with(&number),
            [MIN_SCENE_SCALE, MAX_SCENE_SCALE, -MIN_SCENE_SCALE],
            "a scale of 0 at the least, a mirror kept"
        );
        assert_eq!(plain.scale_with(&number), [1.0; 3]);
        assert_eq!(dark.strength_with(&number), 0.0, "a strength at least 0");
        assert_eq!(blinding.strength_with(&number), MAX_SCENE_NUMBER);
        assert_eq!(held_number(5.0, 0.0), 5.0);
        assert_eq!(held_scale(-2.0), -2.0);
        assert_eq!(held_strength(0.5), 0.5);
    }

    #[test]
    fn a_nodes_fields_may_name_values_and_its_do_drag_and_animation_read_back_and_keep_their_rules()
    {
        let id = |name: &str| Id::new(name).unwrap();
        let walker = ContentHash::of(b"walker");
        let wire = json!({"nodes": [
            {"box": [1.0, 1.0, 1.0], "id": "crate", "move": ["x", 0.0, "z"], "turn": "spin", "scale": [1.0, "tall", 1.0],
             "do": [{"send": "crate"}]},
            {"group": [{"light": "point", "strength": "glow"}], "id": "rig", "move": ["rx", "ry", "rz"], "drag": true},
            {"model": walker.as_str(), "id": "walker", "animation": {"name": "Walk", "clock": "song"}, "drag": false}
        ]});
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(scene.check(), Ok(()));
        assert_eq!(serde_json::to_value(&scene).unwrap(), wire);
        let [crate_, rig, model] = [&scene.nodes[0], &scene.nodes[1], &scene.nodes[2]];
        let follows: Vec<(String, &str)> = crate_
            .follows()
            .into_iter()
            .map(|(place, name)| (place, name.as_str()))
            .collect();
        assert_eq!(
            follows,
            [
                ("move[0]".to_owned(), "x"),
                ("move[2]".to_owned(), "z"),
                ("turn".to_owned(), "spin"),
                ("scale[1]".to_owned(), "tall")
            ]
        );
        let places: Vec<String> = nodes_shows(&scene.nodes)
            .into_iter()
            .map(|(place, _)| place)
            .collect();
        assert_eq!(
            places,
            [
                "content.nodes[0].move[0]",
                "content.nodes[0].move[2]",
                "content.nodes[0].turn",
                "content.nodes[0].scale[1]",
                "content.nodes[1].move[0]",
                "content.nodes[1].move[1]",
                "content.nodes[1].move[2]",
                "content.nodes[1].group[0].strength"
            ]
        );
        // A name reads the number the state holds; one that holds none counts as 0, or 1 for a scale or a strength.
        let number = |name: &Id| match name.as_str() {
            "x" => Some(2.0),
            "spin" => Some(90.0),
            _ => None,
        };
        assert_eq!(crate_.place_with(&number), [2.0, 0.0, 0.0]);
        assert_eq!(crate_.turn_with(&number), [0.0, 90.0, 0.0]);
        assert_eq!(crate_.scale_with(&number), [1.0; 3]);
        assert_eq!(rig.held()[0].strength_with(&number), 1.0);
        assert_eq!(crate_.place(), [0.0; 3], "at rest, as put");
        assert!(crate_.names("move") && crate_.names("turn") && !rig.names("turn"));
        assert_eq!(
            rig.dragged_names().map(|names| names.map(Id::as_str)),
            Some(["rx", "ry", "rz"])
        );
        assert_eq!(crate_.dragged_names(), None);
        // A click on what a node holds runs the innermost `do` round it; a drag moves the innermost marked node.
        assert_eq!(
            node_round(&scene.nodes, &id("crate"), |node| !node.actions.is_empty())
                .and_then(|node| node.id.clone()),
            Some(id("crate"))
        );
        assert!(node_round(&scene.nodes, &id("walker"), |node| !node.actions.is_empty()).is_none());
        assert_eq!(
            model
                .animation
                .as_ref()
                .map(|animation| animation.name.as_str()),
            Some("Walk")
        );

        let one = |node: serde_json::Value| refused_scene(json!([node]), json!({}));
        for (node, said) in [
            (
                json!({"box": [1, 1, 1], "do": [{"send": "x"}]}),
                "`content.nodes[0]` gives `do` and no `id`",
            ),
            (
                json!({"box": [1, 1, 1], "drag": true, "move": ["x", "y", "z"]}),
                "`content.nodes[0]` gives `drag` and no `id`",
            ),
            (
                json!({"box": [1, 1, 1], "id": "a", "drag": true, "move": ["x", 0, "z"]}),
                "`content.nodes[0].drag` is true",
            ),
            (
                json!({"box": [1, 1, 1], "id": "a", "drag": true}),
                "`content.nodes[0].drag` is true",
            ),
            (
                json!({"model": walker.as_str(), "animation": {"name": "", "clock": "song"}}),
                "`content.nodes[0].animation.name` holds 0 bytes",
            ),
            (
                json!({"light": "point", "id": "a", "do": [{"send": "x"}]}),
                "`content.nodes[0].do`",
            ),
            (
                json!({"box": [1, 1, 1], "animation": {"name": "Walk", "clock": "song"}}),
                "`content.nodes[0].animation`",
            ),
            (
                json!({"light": "sun", "aim": [0, 1, 1], "move": ["x", 1, 1]}),
                "`content.nodes[0].aim`",
            ),
        ] {
            let (code, message) = one(node.clone());
            assert_eq!(code, Code::BadContent, "{node}");
            assert!(message.starts_with(said), "{node}: {message}");
        }
        // A `do` is checked as an item's is, at its place.
        let many = vec![json!({"send": "x"}); crate::MAX_ACTIONS + 1];
        let (code, message) = one(json!({"box": [1, 1, 1], "id": "a", "do": many}));
        assert_eq!(code, Code::TooLarge);
        assert!(
            message.starts_with("`content.nodes[0].do` holds"),
            "{message}"
        );
        // A name of no id's form, or a value neither a number nor a name, does not read.
        for wrong in [
            json!({"box": [1, 1, 1], "move": ["two words", 0, 0]}),
            json!({"box": [1, 1, 1], "turn": [true, 0, 0]}),
            json!({"light": "point", "strength": [1]}),
            json!({"model": walker.as_str(), "animation": {"name": "Walk"}}),
            json!({"model": walker.as_str(), "animation": {"name": "Walk", "clock": "song", "speed": 2}}),
        ] {
            assert!(
                serde_json::from_value::<Scene>(json!({"nodes": [wrong]})).is_err(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn a_model_nodes_animation_is_one_its_model_names_and_the_facts_name_them_in_the_files_order() {
        let file = animated_cube("translation", [2, 0], |json| {
            json["animations"][0]["name"] = json!("Walk");
            let second = json["animations"][0].clone();
            push(json, "animations", second);
            json["animations"][1]["name"] = serde_json::Value::Null;
        });
        let facts = read_model(&file, &mut no_files).unwrap();
        assert_eq!(facts.animations, 2);
        assert_eq!(facts.animation_names, ["Walk", ""]);
        let hash = ContentHash::of(&file);
        let models = BTreeMap::from([(hash.as_str().to_owned(), facts)]);
        let scene = |name: &str| -> Scene {
            serde_json::from_value(json!({"nodes": [
                {"group": [{"model": hash.as_str(), "animation": {"name": name, "clock": "song"}}]}
            ]}))
            .unwrap()
        };
        assert!(scene("Walk").check_models(&models).is_ok());
        let failure = scene("Run").check_models(&models).unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert_eq!(
            failure.message,
            "`content.nodes[0].group[0].animation.name` is `Run`, and the node's model has no animation of that \
             name: it names Walk"
        );
        // The facts carry the names only when there are some, so that a model put before reads back the same.
        let still = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        let written = serde_json::to_value(&still).unwrap();
        assert!(written.get("animation_names").is_none(), "{written}");
    }

    #[test]
    fn a_cameras_numbers_are_given_or_named_and_a_named_one_reads_the_state_and_writes_back_as_put()
    {
        let wire = json!({"yaw": "yaw", "pitch": 10, "distance": "far", "target": [0, "high", 0.5], "fov": 30.5});
        let camera: SceneCamera = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&camera).unwrap(), wire);
        assert_eq!(
            camera.yaw,
            Some(CameraValue::Named(Id::new("yaw").unwrap()))
        );
        assert_eq!(camera.pitch, Some(CameraValue::Number(10.0)));
        let follows: Vec<(String, &str)> = camera
            .follows()
            .into_iter()
            .map(|(field, name)| (field.place(), name.as_str()))
            .collect();
        assert_eq!(
            follows,
            [
                ("yaw".to_owned(), "yaw"),
                ("distance".to_owned(), "far"),
                ("target[1]".to_owned(), "high")
            ]
        );
        let places: Vec<String> = camera.shows().into_iter().map(|(place, _)| place).collect();
        assert_eq!(
            places,
            [
                "content.camera.yaw",
                "content.camera.distance",
                "content.camera.target[1]"
            ]
        );
        // A name reads the number the state holds; one that holds none leaves its field to the framing.
        let at = camera.at(|name| (name.as_str() == "yaw").then_some(-120.0));
        assert_eq!(
            at,
            CameraAt {
                yaw: Some(-120.0),
                pitch: Some(10.0),
                distance: None,
                target: [Some(0.0), None, Some(0.5)],
                fov: Some(30.5),
            }
        );
        // A name of no id's form, or a value neither a number nor a name, does not read.
        for wrong in [
            json!({"yaw": "two words"}),
            json!({"yaw": true}),
            json!({"target": [0, 1]}),
        ] {
            assert!(
                serde_json::from_value::<SceneCamera>(wrong.clone()).is_err(),
                "{wrong}"
            );
        }
        // Only a number given is checked as the scene is: a name's number is the state's, drawn held within range.
        let scene = |camera: serde_json::Value| {
            serde_json::from_value::<Scene>(
                json!({"nodes": [{"box": [1, 1, 1]}], "camera": camera}),
            )
            .unwrap()
        };
        assert_eq!(
            scene(json!({"pitch": "pitch", "distance": "far"})).check(),
            Ok(())
        );
        assert!(
            scene(json!({"target": [0, 2e6, "z"]}))
                .check()
                .unwrap_err()
                .message
                .starts_with("`content.camera.target[1]` holds 2000000")
        );
    }

    #[test]
    fn a_camera_is_drawn_held_where_a_camera_can_be_and_the_persons_turn_keeps_it_there() {
        let near = |one: f64, other: f64| (one - other).abs() < 1e-9;
        let at = CameraAt {
            yaw: Some(400.0),
            pitch: Some(120.0),
            distance: Some(-3.0),
            target: [Some(f64::NAN), Some(2e7), None],
            fov: Some(500.0),
        };
        let pose = pose(&at, Some([[-1.0; 3], [1.0; 3]]), 1.0);
        assert_eq!(pose.pitch, MAX_PITCH);
        assert_eq!(pose.distance, MIN_DISTANCE);
        assert_eq!(pose.target, [0.0, MAX_SCENE_NUMBER, 0.0]);
        assert_eq!(pose.fov, FOV_RANGE[1]);
        assert_eq!(pose.yaw, 400.0, "a yaw is any number of degrees");

        assert_eq!(wrap_yaw(190.0), -170.0);
        assert_eq!(wrap_yaw(-190.0), 170.0);
        assert_eq!(wrap_yaw(180.0), -180.0);
        assert_eq!(wrap_yaw(45.0), 45.0);
        let start = Pose {
            yaw: 170.0,
            pitch: 80.0,
            distance: 4.0,
            target: [0.0; 3],
            fov: 90.0,
        };
        let orbited = start.orbited(20.0, 30.0);
        assert!(
            near(orbited.yaw, -170.0) && orbited.pitch == MAX_PITCH,
            "{orbited:?}"
        );
        assert_eq!(start.zoomed(2.0).distance, 2.0);
        assert_eq!(start.zoomed(1e9).distance, MIN_DISTANCE);
        assert_eq!(start.zoomed(1e-12).distance, MAX_SCENE_NUMBER);
        // A view 400 points high spans 2 * 4 * tan(45) = 8 m at the target: 0.02 m a point.
        assert!(near(start.metres_per_point(400.0), 0.02));
        // Seen from +z, level, right is +x and up is +y; seen from +x, right is -z.
        let level = Pose {
            yaw: 0.0,
            pitch: 0.0,
            ..start
        };
        let panned = level.panned(1.0, 2.0).target;
        assert!(
            near(panned[0], 1.0) && near(panned[1], 2.0) && near(panned[2], 0.0),
            "{panned:?}"
        );
        let side = Pose { yaw: 90.0, ..level }.panned(1.0, 0.0).target;
        assert!(near(side[0], 0.0) && near(side[2], -1.0), "{side:?}");
        // Looking straight down from above, up the view is away from where the camera stood, -z.
        let down = Pose {
            pitch: 90.0,
            ..level
        }
        .panned(0.0, 1.0)
        .target;
        assert!(near(down[1], 0.0) && near(down[2], -1.0), "{down:?}");
    }

    #[test]
    fn a_turn_about_x_then_y_then_z_is_one_quaternion_of_the_three() {
        let [x, y, z, w] = turn_quaternion([0.0, 90.0, 0.0]);
        let half = std::f64::consts::FRAC_1_SQRT_2;
        assert!(
            (x.abs() + z.abs()) < 1e-12 && (y - half).abs() < 1e-12 && (w - half).abs() < 1e-12
        );
        // About x by 90, then about the parent's y by 90: the point +y goes to +z, then to +x.
        let matrix = trs([0.0; 3], turn_quaternion([90.0, 90.0, 0.0]), [1.0; 3]);
        let moved = transformed(&matrix, [0.0, 1.0, 0.0]);
        assert!(
            (moved[0] - 1.0).abs() < 1e-12 && moved[1].abs() < 1e-12 && moved[2].abs() < 1e-12,
            "{moved:?}"
        );
    }

    /// The CRC of PNG's chunks over `bytes`.
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 0 {
                    crc >> 1
                } else {
                    (crc >> 1) ^ 0xedb8_8320
                };
            }
        }
        !crc
    }

    /// A PNG chunk of `kind` holding `data`, with its length and its CRC.
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(data);
        let crc = crc32(&chunk[4..]);
        chunk.extend_from_slice(&crc.to_be_bytes());
        chunk
    }

    /// The signature and header of a PNG of `width` by `height` pixels, 8-bit RGB: all a model's check reads of one.
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        [&b"\x89PNG\r\n\x1a\n"[..], &chunk(b"IHDR", &header)].concat()
    }

    /// A whole PNG of `width` by `height` grey pixels: its rows, each with its filter byte, in stored deflate blocks
    /// inside zlib, with its Adler-32.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let row = 1 + 3 * usize::try_from(width).unwrap();
        let mut raw = Vec::new();
        for _ in 0..height {
            raw.push(0);
            raw.extend(std::iter::repeat_n(0x80, row - 1));
        }
        let mut zlib = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
        for (index, block) in blocks.iter().enumerate() {
            zlib.push(u8::from(index + 1 == blocks.len()));
            let length = u16::try_from(block.len()).unwrap();
            zlib.extend_from_slice(&length.to_le_bytes());
            zlib.extend_from_slice(&(!length).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        let (mut a, mut b) = (1_u32, 0_u32);
        for byte in &raw {
            a = (a + u32::from(*byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
        [
            png_header(width, height),
            chunk(b"IDAT", &zlib),
            chunk(b"IEND", &[]),
        ]
        .concat()
    }

    /// A whole baseline JPEG of `width` by `height` grey pixels, both multiples of 8: a quantization table of ones,
    /// a frame of one component, a DC and an AC Huffman table of one code each, `0`, and a scan in which each block
    /// is a DC difference of 0 and its end, two bits, padded with ones.
    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut file = vec![0xff, 0xd8];
        file.extend_from_slice(&[0xff, 0xdb, 0x00, 0x43, 0x00]);
        file.extend_from_slice(&[1; 64]);
        file.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 0x08]);
        file.extend_from_slice(&height.to_be_bytes());
        file.extend_from_slice(&width.to_be_bytes());
        file.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        for class in [0x00, 0x10] {
            file.extend_from_slice(&[0xff, 0xc4, 0x00, 0x14, class, 1]);
            file.extend_from_slice(&[0; 15]);
            file.push(0x00);
        }
        file.extend_from_slice(&[0xff, 0xda, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3f, 0x00]);
        let blocks = usize::from(width / 8) * usize::from(height / 8);
        let bits = 2 * blocks;
        let mut data = vec![0_u8; bits.div_ceil(8)];
        if !bits.is_multiple_of(8) {
            let last = data.len() - 1;
            data[last] = 0xff >> (bits % 8);
        }
        file.extend_from_slice(&data);
        file.extend_from_slice(&[0xff, 0xd9]);
        file
    }

    /// A cube's GLB whose buffer holds each of `parts` after the cube's own bytes, each in a buffer view of its own,
    /// `bufferViews[2]` on, with its JSON then changed by `change`.
    fn cube_holding(parts: &[&[u8]], change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut bin = cube_buffer();
        let mut json = cube_json(json!({"byteLength": 0}), [0.0; 3], 1.0);
        for part in parts {
            while !bin.len().is_multiple_of(4) {
                bin.push(0);
            }
            push(
                &mut json,
                "bufferViews",
                json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": part.len()}),
            );
            bin.extend_from_slice(part);
        }
        json["buffers"][0]["byteLength"] = json!(bin.len());
        change(&mut json);
        glb(&json, &bin)
    }

    /// The `data:` URI of `bytes` of the media type `media`.
    fn data(media: &str, bytes: &[u8]) -> String {
        format!(
            "data:{media};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    #[test]
    fn a_model_with_a_png_and_a_jpeg_texture_is_read_with_its_images_count_and_pixels() {
        let (png, jpeg) = (png(4, 2), jpeg(16, 8));
        // The JPEG as the loader decodes it: its header, its tables and its scan in their order.
        assert_eq!(image_size(ImageFormat::Jpeg, &jpeg), Some([16, 8]));
        assert_eq!(image_size(ImageFormat::Png, &png), Some([4, 2]));
        let file = cube_holding(&[&png], |json| {
            json["images"] = json!([
                {"bufferView": 2, "mimeType": "image/png"},
                {"uri": data("image/jpeg", &jpeg)}
            ]);
            json["textures"] = json!([{"source": 0}, {"source": 1}]);
            json["materials"] = json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}},
                "emissiveTexture": {"index": 1}}]);
            json["meshes"][0]["primitives"][0]["material"] = json!(0);
        });
        let facts = read_model(&file, &mut no_files).unwrap();
        assert_eq!((facts.images, facts.pixels), (2, 4 * 2 + 16 * 8));
        assert_eq!(facts.triangles, 12);
        // A `mimeType` that says what the URI's type says, in any case, agrees too; and a model of no image has none.
        let shouting = cube_holding(&[], |json| {
            json["images"] =
                json!([{"uri": data("application/octet-stream", &jpeg), "mimeType": "IMAGE/JPEG"}]);
        });
        assert_eq!(read_model(&shouting, &mut no_files).unwrap().pixels, 128);
        assert_eq!(read_model(&cube_glb(), &mut no_files).unwrap().pixels, 0);
    }

    /// The refusal of a cube that holds `parts` and changes its JSON with `change` ([`cube_holding`]).
    fn refused_holding(parts: &[&[u8]], change: impl FnOnce(&mut serde_json::Value)) -> Failure {
        refused(&cube_holding(parts, change))
    }

    #[test]
    fn an_image_that_is_no_png_or_jpeg_or_not_the_type_it_says_or_says_no_size_is_refused_at_its_place()
     {
        let webp = b"RIFF\x10\0\0\0WEBPVP8 rest".to_vec();
        let in_view = |bytes: &[u8], mime: Option<&str>| {
            let mime = mime.map(str::to_owned);
            refused_holding(&[bytes], move |json| {
                json["images"] = json!([{"bufferView": 2}]);
                if let Some(mime) = mime {
                    json["images"][0]["mimeType"] = json!(mime);
                }
            })
        };
        let webp_said = in_view(&webp, Some("image/webp"));
        assert_eq!(
            (
                webp_said.code,
                webp_said.message.as_str(),
                webp_said.hint.as_str()
            ),
            (
                Code::BadContent,
                "the model's `images[0]` is a WebP, and the canvas shows a model's images in PNG or JPEG",
                IMAGE_HINT
            )
        );
        for (bytes, says) in [
            (&b"\xabKTX 20\xbb\r\n\x1a\nrest"[..], "is a KTX2,"),
            (b"GIF89a, a GIF", "is a GIF,"),
            (b"just some bytes", "is neither a PNG nor a JPEG,"),
        ] {
            let failure = in_view(bytes, Some("image/png"));
            assert!(failure.message.contains(says), "{says}: {failure:?}");
        }
        // The type the loader decodes it as must be its bytes' type.
        let png = png(2, 2);
        let jpeg = jpeg(8, 8);
        assert_eq!(
            in_view(&png, Some("image/jpeg")).message,
            "the model's `images[0]` says it is of the type `image/jpeg`, and its bytes are a PNG's"
        );
        assert_eq!(
            in_view(&jpeg, Some("image/webp")).message,
            "the model's `images[0]` says it is of the type `image/webp`, and its bytes are a JPEG's"
        );
        assert_eq!(
            in_view(&png, None).message,
            "the model's `images[0]` is in a buffer view and gives no `mimeType`, which glTF asks of one"
        );
        // A URI's type stands for a `mimeType` it lacks, and a `mimeType` given stands over the URI's type.
        let uri = |media: &str, mime: Option<&str>| {
            let mut image = json!({"uri": data(media, &png)});
            if let Some(mime) = mime {
                image["mimeType"] = json!(mime);
            }
            read_model(
                &cube_holding(&[], |json| json["images"] = json!([image])),
                &mut no_files,
            )
        };
        assert!(uri("image/png", None).is_ok());
        assert!(uri("application/octet-stream", Some("image/png")).is_ok());
        assert!(
            uri("application/octet-stream", None)
                .unwrap_err()
                .message
                .contains("says it is of the type `application/octet-stream`")
        );
        assert!(uri("image/png", Some("image/jpeg")).is_err());
        // A header that does not say a size: a PNG whose first chunk is not its IHDR, one of no pixel, and a JPEG
        // whose scan comes before any frame header.
        let mut no_ihdr = png.clone();
        no_ihdr[12..16].copy_from_slice(b"IDAT");
        let mut no_frame = jpeg.clone();
        let frame = no_frame
            .windows(2)
            .position(|pair| pair == [0xff, 0xc0])
            .unwrap();
        no_frame.drain(frame..frame + 13);
        for (bytes, mime, says) in [
            (
                no_ihdr,
                "image/png",
                "is a PNG whose header does not say its size",
            ),
            (
                png_header(0, 4),
                "image/png",
                "is a PNG whose header does not say its size",
            ),
            (
                no_frame,
                "image/jpeg",
                "is a JPEG whose header does not say its size",
            ),
            (
                jpeg[..40].to_vec(),
                "image/jpeg",
                "is a JPEG whose header does not say its size",
            ),
        ] {
            let failure = in_view(&bytes, Some(mime));
            assert_eq!(failure.code, Code::BadContent);
            assert!(failure.message.contains(says), "{says}: {failure:?}");
        }
        // An image named by a buffer view the model does not have.
        assert!(
            refused_holding(&[], |json| {
                json["images"] = json!([{"bufferView": 7, "mimeType": "image/png"}]);
            })
            .message
            .contains("`images[0]` names buffer view 7")
        );
    }

    #[test]
    fn images_past_an_images_caps_alone_together_or_as_their_textures_decode_them_are_refused() {
        let side = |width: u32, height: u32| {
            refused_holding(&[&png_header(width, height)], |json| {
                json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
            })
        };
        let wide = side(MAX_IMAGE_SIDE + 1, 1);
        assert_eq!(
            (wide.code, wide.message.as_str(), wide.hint.as_str()),
            (
                Code::TooLarge,
                "the model's `images[0]` is 16385 by 1 pixels, and a model's image is at most 16384 a side",
                IMAGE_SIZE_HINT
            )
        );
        let mut tall = jpeg(8, 8);
        let frame = tall
            .windows(2)
            .position(|pair| pair == [0xff, 0xc0])
            .unwrap();
        tall[frame + 5..frame + 7].copy_from_slice(&20_000_u16.to_be_bytes());
        let tall = refused_holding(&[&tall], |json| {
            json["images"] = json!([{"bufferView": 2, "mimeType": "image/jpeg"}]);
        });
        assert!(tall.message.contains("is 8 by 20000 pixels"), "{tall:?}");
        // Two images of 8,000 by 4,000, 64,000,000 pixels together.
        let header = png_header(8_000, 4_000);
        let together = refused_holding(&[&header, &header], |json| {
            json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"},
                                    {"bufferView": 3, "mimeType": "image/png"}]);
        });
        assert_eq!(
            (together.code, together.message.as_str()),
            (
                Code::TooLarge,
                "the model's images hold 64000000 pixels together, and a model's hold at most 50000000"
            )
        );
        // One image of 30,000,000 pixels is within the caps, and decoded for each of two textures, past them.
        let large = png_header(6_000, 5_000);
        let textures = |count: usize| {
            read_model(
                &cube_holding(&[&large], |json| {
                    json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
                    json["textures"] = json!(vec![json!({"source": 0}); count]);
                }),
                &mut no_files,
            )
        };
        assert_eq!(textures(1).unwrap().pixels, 30_000_000);
        let twice = textures(2).unwrap_err();
        assert_eq!(twice.code, Code::TooLarge);
        assert!(
            twice
                .message
                .starts_with("the model's textures make the canvas decode 60000000 pixels"),
            "{twice:?}"
        );
        // A texture reads an image of the model, which it names.
        let png = png(2, 2);
        for (texture, says) in [
            (json!({}), "`textures[0]` gives no `source`"),
            (
                json!({"source": 1}),
                "`textures[0].source` names image 1, and the model has 1",
            ),
        ] {
            let failure = refused_holding(&[&png], |json| {
                json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
                json["textures"] = json!([texture]);
            });
            assert_eq!(failure.code, Code::BadContent);
            assert!(failure.message.contains(says), "{says}: {failure:?}");
        }
    }

    #[test]
    fn a_model_requires_only_the_extensions_the_loader_reads_and_one_it_does_not_is_refused_by_its_name()
     {
        let requiring = |names: &[&str]| {
            let names = names.to_vec();
            read_model(
                &cube_with(move |json| {
                    json["extensionsUsed"] = json!(names);
                    json["extensionsRequired"] = json!(names);
                }),
                &mut no_files,
            )
        };
        assert!(requiring(&MODEL_EXTENSIONS).is_ok());
        let draco = requiring(&["KHR_materials_unlit", "KHR_draco_mesh_compression"]).unwrap_err();
        assert_eq!(draco.code, Code::BadContent);
        assert_eq!(
            draco.message,
            "the model requires `KHR_draco_mesh_compression`, Draco mesh compression, at `extensionsRequired[1]`, \
             and the canvas does not read it"
        );
        assert!(
            draco.hint.starts_with("export the model without it")
                && draco.hint.ends_with(&MODEL_EXTENSIONS.join(", ")),
            "{draco:?}"
        );
        for (name, what) in [
            ("EXT_meshopt_compression", "meshopt compression"),
            ("KHR_texture_basisu", "textures in KTX2"),
            ("EXT_texture_webp", "textures in WebP"),
            ("KHR_mesh_quantization", "quantized vertex data"),
        ] {
            let failure = requiring(&[name]).unwrap_err();
            assert!(
                failure.message.starts_with(&format!(
                    "the model requires `{name}`, {what}, at `extensionsRequired[0]`"
                )),
                "{failure:?}"
            );
        }
        // The loader reads a material's volume where a file uses it, and gltf refuses a file that requires it.
        assert_eq!(
            requiring(&["KHR_materials_volume"]).unwrap_err().message,
            "the model requires `KHR_materials_volume` at `extensionsRequired[0]`, and the canvas does not read it"
        );
        // An extension used and not required is the loader's to pass over.
        assert!(
            read_model(
                &cube_with(|json| json["extensionsUsed"] = json!(["KHR_draco_mesh_compression"])),
                &mut no_files
            )
            .is_ok()
        );
        // A buffer's `data:` URI is of a type the loader reads a buffer as.
        let encoded = data("image/png", &cube_buffer());
        let failure = refused(
            cube_json(json!({"byteLength": 168, "uri": encoded}), [0.0; 3], 1.0)
                .to_string()
                .as_bytes(),
        );
        assert_eq!(
            failure.message,
            "the model's `buffers[0]` is a `data:` URI of the type `image/png`, and a buffer's is \
             `application/octet-stream` or `application/gltf-buffer`"
        );
    }

    /// The cube's file with `nodes` and `scenes` in place of its own, its node 0 the cube's.
    fn cube_nodes(nodes: Vec<serde_json::Value>, scenes: serde_json::Value) -> Vec<u8> {
        cube_with(|json| {
            let mut all = vec![json["nodes"][0].clone()];
            all.extend(nodes);
            json["nodes"] = json!(all);
            json["scenes"] = scenes;
        })
    }

    #[test]
    fn a_model_whose_nodes_are_no_forest_in_any_scene_or_none_is_refused_before_the_loader_walks_them()
     {
        // Scene 1, which the canvas does not show: 40 levels of two nodes, each holding both nodes of the next, 2^40
        // paths for the loader's cycle check. Refused at once, at the first node of two parents.
        let levels = 40;
        let mut dag = Vec::new();
        for level in 0..levels {
            for _ in 0..2 {
                let children: Vec<usize> = if level + 1 < levels {
                    vec![1 + 2 * (level + 1), 2 + 2 * (level + 1)]
                } else {
                    Vec::new()
                };
                dag.push(json!({"children": children}));
            }
        }
        let failure = refused(&cube_nodes(dag, json!([{"nodes": [0]}, {"nodes": [1, 2]}])));
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::BadContent,
                "the model's node 3 is a child of node 1 and of node 2, and a glTF node is the child of at most one \
                 node"
            )
        );
        // The same of a node in no scene, and of a node named twice by one node.
        let shared = vec![
            json!({"children": [3]}),
            json!({"children": [3]}),
            json!({}),
        ];
        assert!(
            refused(&cube_nodes(shared, json!([{"nodes": [0]}])))
                .message
                .starts_with("the model's node 3 is a child of node 1 and of node 2")
        );
        let twice = vec![json!({"children": [2, 2]}), json!({})];
        assert!(
            refused(&cube_nodes(twice, json!([{"nodes": [0]}])))
                .message
                .starts_with("the model's node 1 names node 2 twice among its children")
        );
        // A loop of nodes no root reaches, and a child past the nodes.
        let looped = vec![json!({"children": [2]}), json!({"children": [1]})];
        assert_eq!(
            refused(&cube_nodes(looped, json!([{"nodes": [0]}]))).message,
            "the model's node 1 is its own ancestor, and glTF's nodes are trees"
        );
        let past = vec![json!({"children": [9]})];
        assert_eq!(
            refused(&cube_nodes(past, json!([{"nodes": [0]}]))).message,
            "the model's node 1 names child 9, and the model has 2 nodes"
        );
        // A chain in scene 1 deeper than the cap, and one in no scene: refused for its depth.
        let chain = |length: usize| -> Vec<serde_json::Value> {
            (1..=length)
                .map(|index| {
                    if index < length {
                        json!({"children": [index + 1]})
                    } else {
                        json!({"mesh": 0})
                    }
                })
                .collect()
        };
        let deep =
            "the model's node 65 is nested 65 deep, and a model's nodes nest at most 64 deep";
        assert_eq!(
            refused(&cube_nodes(
                chain(9_000),
                json!([{"nodes": [0]}, {"nodes": [1]}])
            ))
            .message,
            deep
        );
        assert_eq!(
            refused(&cube_nodes(chain(65), json!([{"nodes": [0]}]))).message,
            deep
        );
        assert!(
            read_model(
                &cube_nodes(chain(64), json!([{"nodes": [0]}, {"nodes": [1]}])),
                &mut no_files
            )
            .is_ok()
        );
        // The critic's chain of 200,000 nodes in scene 1: refused for its nodes, before they are read.
        let failure = refused(&cube_nodes(
            chain(200_000),
            json!([{"nodes": [0]}, {"nodes": [1]}]),
        ));
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::TooLarge,
                "the model's `nodes` holds 200001 elements, and a model's holds at most 10000"
            )
        );
    }

    #[test]
    fn a_models_scenes_spawn_their_entities_together_and_each_list_of_the_file_is_counted_before_it_is_read()
     {
        // A mesh of 1,000 primitives, shown by node 1 in scenes the canvas does not show: ten of them spawn 10,010
        // entities, with the cube's two in scene 0, past the cap; nine do not.
        let scenes = |count: usize| {
            let mut scenes = vec![json!({"nodes": [0]})];
            scenes.extend((0..count).map(|_| json!({"nodes": [1]})));
            cube_with(|json| {
                let primitive = json["meshes"][0]["primitives"][0].clone();
                push(json, "meshes", json!({"primitives": vec![primitive; 1000]}));
                push(json, "nodes", json!({"mesh": 1}));
                json["scenes"] = json!(scenes);
            })
        };
        let nine = read_model(&scenes(9), &mut no_files).unwrap();
        assert_eq!(
            nine.entities, 2,
            "the facts are those of the scene the canvas shows"
        );
        let failure = refused(&scenes(10));
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::TooLarge,
                "the model's scenes spawn 10012 entities together, a node, a mesh's primitive or a light each, as \
                 the canvas's loader builds every scene of the file, and a model's spawn at most 10000"
            )
        );
        // Each list past its cap, and the primitives of all meshes together.
        let past = |change: &dyn Fn(&mut serde_json::Value)| refused(&cube_with(change));
        for (list, most) in [
            ("scenes", MAX_MODEL_SCENES),
            ("materials", MAX_MODEL_MATERIALS),
            ("accessors", MAX_MODEL_ACCESSORS),
            ("bufferViews", MAX_MODEL_ACCESSORS),
            ("samplers", MAX_MODEL_LIST),
            ("animations", MAX_MODEL_LIST),
        ] {
            let count = usize::try_from(most).unwrap() + 1;
            let failure = past(&|json| json[list] = json!(vec![json!({}); count]));
            assert_eq!(
                (failure.code, failure.message),
                (
                    Code::TooLarge,
                    format!(
                        "the model's `{list}` holds {count} elements, and a model's holds at most {most}"
                    )
                ),
            );
        }
        let failure = past(&|json| {
            let primitive = json["meshes"][0]["primitives"][0].clone();
            json["meshes"] = json!(vec![json!({"primitives": vec![primitive; 2000]}); 5]);
            push(json, "meshes", json!({"primitives": [{"attributes": {}}]}));
        });
        assert_eq!(
            failure.message,
            "the model's meshes hold 10001 primitives together, and a model's hold at most 10000"
        );
        let failure = past(&|json| json["scenes"][0]["nodes"] = json!(vec![0; 10_001]));
        assert!(
            failure
                .message
                .starts_with("the model's scenes name 10001 nodes together"),
            "{failure:?}"
        );
        // The critic's 2,000 scenes and 200,000 materials: refused for the scenes, the first list past its cap.
        let failure = past(&|json| {
            json["scenes"] = json!(vec![json!({"nodes": [0]}); 2_000]);
            json["materials"] = json!(vec![json!({}); 200_000]);
        });
        assert!(
            failure
                .message
                .starts_with("the model's `scenes` holds 2000 elements")
        );
        // A million empty nodes, 3 MB: refused for their count, before a node is read. A JSON that is no object, or
        // whose list is not a list, does not read.
        let mut empty = String::from(r#"{"asset":{"version":"2.0"},"nodes":["#);
        empty.push_str(&vec!["{}"; 1_000_000].join(","));
        empty.push_str("]}");
        assert_eq!(
            refused(empty.as_bytes()).message,
            "the model's `nodes` holds 1000000 elements, and a model's holds at most 10000"
        );
        for (json, says) in [
            (
                "[1, 2]",
                "the file does not read as glTF 2.0: invalid type: sequence",
            ),
            (
                r#"{"asset": {"version": "2.0"}, "nodes": 5}"#,
                "the file does not read as glTF 2.0: invalid type",
            ),
            (
                r#"{"asset": {"version": "2.0"}, "meshes": [7]}"#,
                "the file does not read as glTF 2.0: invalid type",
            ),
        ] {
            let failure = refused(json.as_bytes());
            assert!(failure.message.starts_with(says), "{json}: {failure:?}");
        }
    }

    #[test]
    fn a_nodes_scale_with_its_groups_comes_to_a_millionth_to_a_million_each_way_and_a_mirror_stays()
    {
        let check = |nodes: serde_json::Value| {
            serde_json::from_value::<Scene>(json!({"nodes": nodes}))
                .unwrap()
                .check()
        };
        assert_eq!(
            check(json!([{"box": [1, 1, 1], "scale": [-1, 1e-6, 1e6]},
                         {"group": [{"light": "spot", "scale": 1e-3}], "scale": 1e-3}])),
            Ok(())
        );
        // The critic's zero scales: a sun's own, and a group's along y, refused at the group.
        for (nodes, said) in [
            (
                json!([{"light": "sun", "scale": 0}]),
                "`content.nodes[0]` ends up scaled by 0 along x, its own scale times its groups', and a node's \
                 scale comes to 1e-6 to 1e6 in magnitude along each axis",
            ),
            (
                json!([{"box": [1, 1, 1]}, {"group": [{"light": "spot"}], "scale": [1, 0, 1]}]),
                "`content.nodes[1]` ends up scaled by 0 along y",
            ),
            (
                json!([{"group": [{"group": [{"light": "point", "scale": [1, 1, 1e-3]}], "scale": 1e-3}],
                         "scale": 1e-3}]),
                "`content.nodes[0].group[0].group[0]` ends up scaled by 0.000000001 along z",
            ),
            (
                json!([{"box": [1, 1, 1], "scale": [1, -1e-7, 1]}]),
                "`content.nodes[0]` ends up scaled by -0.0000001 along y",
            ),
        ] {
            let failure = check(nodes.clone()).unwrap_err();
            assert_eq!(failure.code, Code::BadContent);
            assert!(failure.message.starts_with(said), "{nodes}: {failure:?}");
        }
        // The critic's seven groups of a million each round a box of a million: bounds of 5e47, past f32's range.
        // Refused at the second group, a million times a million.
        let mut node = json!({"box": [1e6, 1e6, 1e6]});
        for _ in 0..7 {
            node = json!({"group": [node], "scale": 1e6});
        }
        let failure = check(json!([node])).unwrap_err();
        assert!(
            failure
                .message
                .starts_with("`content.nodes[0].group[0]` ends up scaled by 1000000000000 along x"),
            "{failure:?}"
        );
    }

    #[test]
    fn a_scene_casts_shadows_of_four_lamps_at_most_and_draws_ten_million_triangles_at_most() {
        let lamps = |count: usize| {
            let mut nodes = vec![json!({"light": "sun"}), json!({"light": "spot"})];
            nodes.extend((0..count).map(|index| {
                json!({"light": if index % 2 == 0 { "point" } else { "spot" }, "shadows": true})
            }));
            serde_json::from_value::<Scene>(json!({"nodes": [{"group": nodes}]}))
                .unwrap()
                .check()
        };
        assert_eq!(lamps(MAX_SCENE_SHADOWED_LAMPS), Ok(()));
        let failure = lamps(MAX_SCENE_SHADOWED_LAMPS + 1).unwrap_err();
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::TooLarge,
                "`content.nodes[0].group[6]` is one of 5 point and spot lights that cast shadows in the scene, and \
                 a scene holds at most 4"
            )
        );
        // Five nodes of a model of two million triangles draw ten million; six draw past them.
        let hash = ContentHash::of(b"model");
        let models = BTreeMap::from([(
            hash.to_string(),
            ModelFacts {
                triangles: MAX_MODEL_TRIANGLES,
                ..read_model(&cube_glb(), &mut no_files).unwrap()
            },
        )]);
        let nodes = |count: usize| -> Scene {
            serde_json::from_value(
                json!({"nodes": [{"group": vec![json!({"model": hash.as_str()}); count]}]}),
            )
            .unwrap()
        };
        assert!(nodes(5).check_models(&models).is_ok());
        let failure = nodes(6).check_models(&models).unwrap_err();
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (
                Code::TooLarge,
                "the scene's nodes draw 12000000 triangles with their models, each model's for each node that shows \
                 it, and a scene draws at most 10000000"
            )
        );
    }

    #[test]
    fn a_boards_scenes_together_keep_their_models_bytes_pixels_triangles_and_shadowed_lamps_within_their_caps()
     {
        let hash = |name: &str| ContentHash::of(name.as_bytes()).to_string();
        let model = |name: &str, decoded: u64, pixels: u64, triangles: u64| {
            let facts = ModelFacts {
                decoded,
                pixels,
                triangles,
                ..read_model(&cube_glb(), &mut no_files).unwrap()
            };
            (hash(name), facts)
        };
        let models = BTreeMap::from([
            model("a", MAX_MODEL_DECODED, 1, 1_000_000),
            model("b", MAX_MODEL_DECODED, 1, 1),
            model("x", 1, 1, 1),
            model("p", 1, 40_000_000, 1),
            model("q", 1, 40_000_000, 1),
            model("r", 1, 40_000_000, 1),
        ]);
        let scene = |nodes: serde_json::Value| -> Scene {
            serde_json::from_value(json!({"nodes": nodes})).unwrap()
        };
        let of = |names: &[&str]| {
            scene(json!(
                names
                    .iter()
                    .map(|name| json!({"model": hash(name)}))
                    .collect::<Vec<_>>()
            ))
        };
        let past = |scenes: &[Scene]| {
            board_costs_past(
                scenes
                    .iter()
                    .enumerate()
                    .map(|(index, scene)| (index, scene.nodes.as_slice(), &models)),
            )
            .map(|(index, failure)| (index, failure.code, failure.message))
        };
        // A model shown by every scene counts its bytes and pixels once, and its triangles for each node.
        assert_eq!(past(&[of(&["a"]), of(&["a", "a"]), of(&["a", "b"])]), None);
        assert_eq!(
            past(&[of(&["a"; 10]), of(&["a"; 10]), of(&["a"])]),
            Some((
                2,
                Code::TooLarge,
                "the board's scenes draw 21000000 triangles with their models, each model's for each node that \
                 shows it, and a board's draw at most 20000000"
                    .to_owned()
            ))
        );
        assert_eq!(
            past(&[of(&["a"]), of(&["b"]), of(&["x"])]),
            Some((
                2,
                Code::TooLarge,
                format!(
                    "the board's scenes show models that take {} bytes as the canvas reads them, each model once, \
                     and a board's take at most {MAX_BOARD_DECODED}",
                    2 * MAX_MODEL_DECODED + 1
                )
            ))
        );
        assert_eq!(
            past(&[of(&["p"]), of(&["q"]), of(&["p"]), of(&["r"])]),
            Some((
                3,
                Code::TooLarge,
                "the board's scenes show models whose images hold 120000000 pixels, each model once, and a board's \
                 hold at most 100000000"
                    .to_owned()
            ))
        );
        // Point and spot lights that cast shadows: four in each of two scenes; a ninth in a third is past them.
        let lit = |count: usize| {
            scene(json!(vec![
                json!({"light": "spot", "shadows": true});
                count
            ]))
        };
        let models = BTreeMap::new();
        let lamps = |scenes: &[Scene]| {
            board_costs_past(
                scenes
                    .iter()
                    .map(|scene| ((), scene.nodes.as_slice(), &models)),
            )
            .map(|(_, failure)| failure.message)
        };
        assert_eq!(
            lamps(&[lit(4), lit(4), scene(json!([{"light": "sun"}]))]),
            None
        );
        assert_eq!(
            lamps(&[lit(4), lit(4), lit(1)]),
            Some(
                "the board's scenes hold 9 point and spot lights that cast shadows, their models' among them, and a \
                 board's hold at most 8"
                    .to_owned()
            )
        );
    }

    /// A lookup of the files of `held`, each content by its hash, as a caller's store gives them, which counts in
    /// `asked` each time a file is asked for.
    fn lookup<'a>(
        held: &'a [&'a [u8]],
        asked: &'a mut Vec<ContentHash>,
    ) -> impl FnMut(&ContentHash) -> Result<Option<Vec<u8>>, Failure> + 'a {
        move |hash: &ContentHash| {
            asked.push(hash.clone());
            Ok(held
                .iter()
                .find(|bytes| ContentHash::of(bytes) == *hash)
                .map(|bytes| bytes.to_vec()))
        }
    }

    /// The JSON of a cube whose buffer is the file `bin` of the store, by its store name, its length `bin`'s, with its
    /// JSON then changed by `change`, as a glTF file's bytes.
    fn cube_beside(bin: &[u8], change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let name = ModelFile::Buffer.name(&ContentHash::of(bin));
        let mut json = cube_json(json!({"byteLength": bin.len(), "uri": name}), [0.0; 3], 1.0);
        change(&mut json);
        json.to_string().into_bytes()
    }

    #[test]
    fn a_store_name_is_a_hash_and_the_extension_of_its_use_and_nothing_else_reads_as_one() {
        let hash = ContentHash::of(b"a file");
        for used in [
            ModelFile::Buffer,
            ModelFile::Image(ImageFormat::Png),
            ModelFile::Image(ImageFormat::Jpeg),
        ] {
            let name = used.name(&hash);
            assert_eq!(ModelFile::read(&name), Some((hash.clone(), used)), "{name}");
        }
        assert_eq!(
            ModelFile::Image(ImageFormat::Jpeg).name(&hash),
            format!("{hash}.jpg")
        );
        for name in [
            format!("{hash}.jpeg"),
            format!("{hash}.BIN"),
            format!("{hash}.webp"),
            format!("{hash}.bin.png"),
            format!("{}.bin", hash.as_str().to_uppercase()),
            format!("{}.bin", &hash.as_str()[1..]),
            format!("./{hash}.bin"),
            format!("textures/{hash}.png"),
            format!("data:{hash}.bin"),
            hash.to_string(),
            ".bin".to_owned(),
        ] {
            assert_eq!(ModelFile::read(&name), None, "{name}");
        }
    }

    #[test]
    fn a_gltf_whose_buffer_and_images_are_files_of_the_store_is_read_through_its_lookup_and_counts_their_bytes()
     {
        let (bin, png, jpeg) = (cube_buffer(), png(4, 2), jpeg(16, 8));
        let file = cube_beside(&bin, |json| {
            json["images"] = json!([
                {"uri": ModelFile::Image(ImageFormat::Png).name(&ContentHash::of(&png))},
                {"uri": ModelFile::Image(ImageFormat::Jpeg).name(&ContentHash::of(&jpeg)),
                 "mimeType": "image/jpeg"}
            ]);
            json["textures"] = json!([{"source": 0}, {"source": 1}]);
        });
        let mut asked = Vec::new();
        let facts = read_model(&file, &mut lookup(&[&bin, &png, &jpeg], &mut asked)).unwrap();
        assert_eq!(facts.format, ModelFormat::Gltf);
        assert_eq!((facts.images, facts.pixels), (2, 4 * 2 + 16 * 8));
        assert_eq!(facts.triangles, 12);
        // The accessors take 96 bytes of positions and 72 of indices, each component counted as four bytes: 240, as
        // a model of the cube inside it, without the GLB's binary chunk, which holds the same bytes as the file; and the
        // three files' bytes with them.
        let inside = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        let inside = inside.decoded - cube_buffer().len() as u64;
        assert_eq!(
            facts.decoded,
            inside + (bin.len() + png.len() + jpeg.len()) as u64
        );
        // Each file is asked for once, in the order the model names them.
        assert_eq!(
            asked,
            [&bin, &png, &jpeg].map(|bytes| ContentHash::of(bytes))
        );

        // An image in a buffer view of a buffer in a file: the file read once for the buffer and its images, and
        // counted once, as the loader reads the image from the buffer it holds.
        let mut both = bin.clone();
        let at = both.len();
        both.extend_from_slice(&png);
        let file = cube_beside(&both, |json| {
            push(
                json,
                "bufferViews",
                json!({"buffer": 0, "byteOffset": at, "byteLength": png.len()}),
            );
            json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"},
                                    {"bufferView": 2, "mimeType": "image/png"}]);
        });
        let mut asked = Vec::new();
        let facts = read_model(&file, &mut lookup(&[&both], &mut asked)).unwrap();
        assert_eq!((facts.images, facts.pixels), (2, 2 * 4 * 2));
        assert_eq!(facts.decoded, inside + both.len() as u64);
        assert_eq!(asked.len(), 1, "once for the buffer and both images");
        // Images in two buffers' files, in turn, and one inside the model between them: each file is read once, for
        // its buffer and all its images, one file after the other, however the images take turns.
        let other = [vec![0_u8; 4], png.clone()].concat();
        let file = cube_beside(&both, |json| {
            push(
                json,
                "buffers",
                json!({"byteLength": other.len(), "uri": ModelFile::Buffer.name(&ContentHash::of(&other))}),
            );
            push(
                json,
                "bufferViews",
                json!({"buffer": 0, "byteOffset": at, "byteLength": png.len()}),
            );
            push(
                json,
                "bufferViews",
                json!({"buffer": 1, "byteOffset": 4, "byteLength": png.len()}),
            );
            let inside = format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png)
            );
            json["images"] = json!([
                {"bufferView": 2, "mimeType": "image/png"},
                {"bufferView": 3, "mimeType": "image/png"},
                {"uri": inside},
                {"bufferView": 2, "mimeType": "image/png"},
                {"bufferView": 3, "mimeType": "image/png"}
            ]);
        });
        let mut asked = Vec::new();
        let facts = read_model(&file, &mut lookup(&[&both, &other], &mut asked)).unwrap();
        assert_eq!((facts.images, facts.pixels), (5, 5 * 4 * 2));
        let (both, other) = (ContentHash::of(&both), ContentHash::of(&other));
        assert_eq!(asked, [both, other]);
        // A fault of an image in a file is told at its place.
        let file = cube_beside(&bin, |json| {
            push(
                json,
                "bufferViews",
                json!({"buffer": 0, "byteOffset": 0, "byteLength": 96}),
            );
            json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
        });
        let failure = read_model(&file, &mut lookup(&[&bin], &mut Vec::new())).unwrap_err();
        assert!(
            failure.message.starts_with("the model's `images[0]` is "),
            "{failure:?}"
        );
    }

    #[test]
    fn a_file_the_lookup_lacks_or_that_does_not_hold_what_the_model_says_is_refused_at_its_place() {
        let (bin, png, jpeg) = (cube_buffer(), png(4, 2), jpeg(16, 8));
        let refused_with = |held: &[&[u8]], file: &[u8]| {
            read_model(file, &mut lookup(held, &mut Vec::new())).expect_err("refused")
        };
        // The buffer's file is not in the store.
        let lacking = refused_with(&[], &cube_beside(&bin, |_| {}));
        let name = ModelFile::Buffer.name(&ContentHash::of(&bin));
        assert_eq!(
            (lacking.code, lacking.message.as_str(), lacking.hint.as_str()),
            (
                Code::BadContent,
                format!("the model's `buffers[0]` names `{name}`, a file the canvas's store does not hold")
                    .as_str(),
                PUT_FILE_HINT
            )
        );
        // Nor is the image's, and a caller with no files lacks every one.
        let png_name = ModelFile::Image(ImageFormat::Png).name(&ContentHash::of(&png));
        let with_image = cube_beside(&bin, |json| {
            json["images"] = json!([{"uri": png_name.clone()}])
        });
        assert_eq!(
            refused_with(&[&bin], &with_image).message,
            format!(
                "the model's `images[0]` names `{png_name}`, a file the canvas's store does not hold"
            )
        );
        assert!(
            read_model(&with_image, &mut no_files)
                .unwrap_err()
                .message
                .contains("`buffers[0]` names")
        );
        // A buffer's file shorter than its `byteLength`.
        let short = cube_beside(&bin, |json| json["buffers"][0]["byteLength"] = json!(200));
        assert_eq!(
            refused_with(&[&bin], &short).message,
            "the model's `buffers[0]` says 200 bytes, and its file holds 168"
        );
        // An image's file of another format than its name says, or than its `mimeType` says.
        let jpeg_as_png = format!("{}.png", ContentHash::of(&jpeg));
        let misnamed = refused_with(
            &[&bin, &jpeg],
            &cube_beside(&bin, |json| {
                json["images"] = json!([{"uri": jpeg_as_png.clone()}])
            }),
        );
        assert_eq!(
            (misnamed.code, misnamed.message),
            (
                Code::BadContent,
                format!(
                    "the model's `images[0]` names `{jpeg_as_png}`, a PNG's name, and the file's bytes are a JPEG's"
                )
            )
        );
        let says_png = refused_with(
            &[&bin, &jpeg],
            &cube_beside(&bin, |json| {
                json["images"] = json!([{"uri": ModelFile::Image(ImageFormat::Jpeg).name(&ContentHash::of(&jpeg)),
                                         "mimeType": "image/png"}]);
            }),
        );
        assert!(
            says_png
                .message
                .contains("says it is of the type `image/png`, and its bytes are a JPEG's"),
            "{says_png:?}"
        );
        // An image's file that is no PNG or JPEG, or of a side past the cap, as an image inside the model is.
        let webp = b"RIFF\0\0\0\0WEBPVP8 ".to_vec();
        let webp_name = format!("{}.png", ContentHash::of(&webp));
        assert_eq!(
            refused_with(
                &[&bin, &webp],
                &cube_beside(&bin, |json| json["images"] = json!([{"uri": webp_name}])),
            )
            .message,
            "the model's `images[0]` is a WebP, and the canvas shows a model's images in PNG or JPEG"
        );
        let wide = png_header(MAX_IMAGE_SIDE + 1, 1);
        let wide_name = format!("{}.png", ContentHash::of(&wide));
        assert_eq!(
            refused_with(
                &[&bin, &wide],
                &cube_beside(&bin, |json| json["images"] = json!([{"uri": wide_name}])),
            )
            .code,
            Code::TooLarge
        );
        // A store name of another use: a buffer named as an image, an image named as a buffer.
        let png_named = format!("{}.png", ContentHash::of(&bin));
        assert_eq!(
            refused_with(
                &[&bin],
                &cube_beside(&bin, |json| json["buffers"][0]["uri"] = json!(png_named))
            )
            .message,
            format!(
                "the model's `buffers[0]` names `{png_named}`, and a buffer's file is named `<hash>.bin`"
            )
        );
        let bin_named = format!("{}.bin", ContentHash::of(&png));
        assert_eq!(
            refused_with(
                &[&bin, &png],
                &cube_beside(&bin, |json| json["images"] = json!([{"uri": bin_named}]))
            )
            .message,
            format!(
                "the model's `images[0]` names `{bin_named}`, and an image's file is named `<hash>.png` or \
                 `<hash>.jpg`"
            )
        );
        // A path, a URL or a name in capitals is a file beside the model, not one of the store.
        for uri in [
            "cube.bin".to_owned(),
            format!("./{}", ModelFile::Buffer.name(&ContentHash::of(&bin))),
            format!("{}.bin", ContentHash::of(&bin).as_str().to_uppercase()),
            "https://example.com/cube.bin".to_owned(),
        ] {
            let failure = refused_with(
                &[&bin],
                &cube_beside(&bin, |json| json["buffers"][0]["uri"] = json!(uri)),
            );
            assert_eq!(
                (failure.code, failure.message, failure.hint.as_str()),
                (
                    Code::BadContent,
                    format!(
                        "the model names a file beside it, `{uri}`, and the canvas reads a model's files from its \
                         store, by their store names alone"
                    ),
                    ONE_FILE_HINT
                )
            );
        }
        // What the lookup fails with is passed on.
        let failure = read_model(&cube_beside(&bin, |_| {}), &mut |_: &ContentHash| {
            Err(Failure::new(Code::Io, "the disk is gone", "look at it"))
        })
        .unwrap_err();
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (Code::Io, "the disk is gone")
        );
    }

    #[test]
    fn a_file_a_model_names_many_times_is_read_once_and_counted_for_each_naming() {
        let (bin, png) = (cube_buffer(), png(4, 2));
        let png_name = ModelFile::Image(ImageFormat::Png).name(&ContentHash::of(&png));
        // Sixteen buffers of one file, the images in a view of the last of them and in a file of their own named
        // twice: the two files are asked for once each, the buffer's at its first naming and the image's at its first.
        let mut both = bin.clone();
        let at = both.len();
        both.extend_from_slice(&png);
        let file = cube_beside(&both, |json| {
            let buffer = json["buffers"][0].clone();
            json["buffers"] = json!(vec![buffer; 16]);
            push(
                json,
                "bufferViews",
                json!({"buffer": 15, "byteOffset": at, "byteLength": png.len()}),
            );
            json["images"] = json!([{"uri": png_name}, {"bufferView": 2, "mimeType": "image/png"},
                                    {"uri": png_name}]);
            json["textures"] = json!([{"source": 0}, {"source": 1}, {"source": 2}]);
        });
        let mut asked = Vec::new();
        let facts = read_model(&file, &mut lookup(&[&both, &png], &mut asked)).unwrap();
        assert_eq!(asked, [ContentHash::of(&both), ContentHash::of(&png)]);
        assert_eq!((facts.images, facts.pixels), (3, 3 * 4 * 2));
        // Each naming is counted, as the loader reads a buffer's file for each buffer that names it.
        let inside = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        assert_eq!(
            facts.decoded,
            inside.decoded - cube_buffer().len() as u64
                + 16 * both.len() as u64
                + 2 * png.len() as u64
        );
        // A fault of a use after the first is told at its place, from the one reading: a buffer that says more than
        // the file holds, an image in a view of a later buffer that is no image.
        let longer = cube_beside(&bin, |json| {
            let buffer = json["buffers"][0].clone();
            json["buffers"] = json!([buffer.clone(), buffer.clone(), buffer]);
            json["buffers"][2]["byteLength"] = json!(bin.len() + 1);
        });
        let mut asked = Vec::new();
        let failure = read_model(&longer, &mut lookup(&[&bin], &mut asked)).unwrap_err();
        assert_eq!(
            failure.message,
            format!(
                "the model's `buffers[2]` says {} bytes, and its file holds {}",
                bin.len() + 1,
                bin.len()
            )
        );
        assert_eq!(asked.len(), 1);
        let not_an_image = cube_beside(&bin, |json| {
            let buffer = json["buffers"][0].clone();
            json["buffers"] = json!([buffer.clone(), buffer]);
            push(
                json,
                "bufferViews",
                json!({"buffer": 1, "byteOffset": 0, "byteLength": 96}),
            );
            json["images"] = json!([{"bufferView": 2, "mimeType": "image/png"}]);
        });
        let failure = read_model(&not_an_image, &mut lookup(&[&bin], &mut Vec::new())).unwrap_err();
        assert!(
            failure.message.starts_with("the model's `images[0]` is "),
            "{failure:?}"
        );
    }

    #[test]
    fn a_models_files_past_what_a_model_takes_are_refused_holding_one_file_at_a_time() {
        // A lookup of files of zeros of the sizes `sizes` gives, each by a hash of its own, which counts in `asked`
        // each time a file is asked for: the check does not hash what a lookup gives, as the canvas's store has.
        let name = |of: &str| ModelFile::Buffer.name(&ContentHash::of(of.as_bytes()));
        let sized = |sizes: &[(&str, usize)], asked: &mut usize, file: &[u8]| {
            let sizes: Vec<(ContentHash, usize)> = sizes
                .iter()
                .map(|(of, size)| (ContentHash::of(of.as_bytes()), *size))
                .collect();
            read_model(file, &mut |hash: &ContentHash| {
                *asked += 1;
                Ok(sizes
                    .iter()
                    .find(|(named, _)| named == hash)
                    .map(|(_, size)| vec![0_u8; *size]))
            })
        };
        // Four buffers, the cube's and three files of a little more than half of what a model's files and accessors
        // take together: the third buffer takes them past it, and is refused before the fourth file is asked for.
        let half = usize::try_from(MAX_MODEL_DECODED / 2).unwrap() + 1;
        let file = cube_beside(&cube_buffer(), |json| {
            json["buffers"] = json!([
                {"byteLength": 168, "uri": name("cube")},
                {"byteLength": 1, "uri": name("one")},
                {"byteLength": 1, "uri": name("other")},
                {"byteLength": 1, "uri": name("one")}
            ]);
        });
        let mut asked = 0;
        let sizes = [("cube", 168), ("one", half), ("other", half)];
        let failure = sized(&sizes, &mut asked, &file).unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert_eq!(
            failure.message,
            format!(
                "the files the model names hold {} bytes by its `buffers[2]`, and a model's files and accessors \
                 take at most {MAX_MODEL_DECODED} as the canvas reads them",
                168 + 2 * half
            )
        );
        assert_eq!(asked, 3);
        // Files within it, which the cube's accessors take past it with them: told with both.
        let most = usize::try_from(MAX_MODEL_DECODED).unwrap();
        let file = cube_beside(&cube_buffer(), |json| {
            json["buffers"] = json!([
                {"byteLength": 168, "uri": name("cube")},
                {"byteLength": 1, "uri": name("rest")}
            ]);
        });
        let failure = sized(&[("cube", 168), ("rest", most - 168)], &mut 0, &file).unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure
                .message
                .contains(&format!("480 for its accessors, {most} for its files, ")),
            "{failure:?}"
        );
        assert!(sized(&[("cube", 168), ("rest", most - 1000)], &mut 0, &file).is_ok());
    }

    #[test]
    fn a_model_nodes_lights_load_as_it_says_and_no_other_node_takes_them() {
        let hash = ContentHash::of(b"model");
        let node = |lights: serde_json::Value| -> SceneNode {
            serde_json::from_value(json!({"model": hash.as_str(), "lights": lights})).unwrap()
        };
        // `true` loads them casting no shadows, `{"shadows": true}` casting shadows, `{}` as `true`; `false` and no
        // field load none. Each writes back as it was given.
        for (lights, loads) in [
            (json!(true), Some(false)),
            (json!({"shadows": true}), Some(true)),
            (json!({"shadows": false}), Some(false)),
            (json!({}), Some(false)),
            (json!(false), None),
        ] {
            let read = node(lights.clone());
            assert_eq!(read.model_lights(), loads, "{lights}");
            assert_eq!(serde_json::to_value(&read).unwrap()["lights"], lights);
            let scene: Scene = serde_json::from_value(json!({"nodes": [read]})).unwrap();
            assert_eq!(scene.check(), Ok(()));
        }
        let bare: SceneNode = serde_json::from_value(json!({"model": hash.as_str()})).unwrap();
        assert_eq!((bare.lights.clone(), bare.model_lights()), (None, None));
        assert!(serde_json::to_value(&bare).unwrap().get("lights").is_none());
        for wrong in [json!({"shadow": true}), json!("yes"), json!({"shadows": 1})] {
            assert!(
                serde_json::from_value::<SceneNode>(
                    json!({"model": hash.as_str(), "lights": wrong})
                )
                .is_err(),
                "{wrong}"
            );
        }
        // On a solid, a light or a group it is told at its place, with what it is for.
        for (nodes, said) in [
            (
                json!([{"box": [1, 1, 1], "lights": true}]),
                "`content.nodes[0].lights` is given, and a box takes no `lights`",
            ),
            (
                json!([{"group": [{"light": "sun", "lights": false}]}]),
                "`content.nodes[0].group[0].lights` is given, and a sun takes no `lights`",
            ),
            (
                json!([{"group": [{"box": [1, 1, 1]}], "lights": {"shadows": true}}]),
                "`content.nodes[0].lights` is given, and a group takes no `lights`",
            ),
        ] {
            let scene: Scene = serde_json::from_value(json!({"nodes": nodes})).unwrap();
            let failure = scene.check().unwrap_err();
            assert_eq!(
                (
                    failure.code,
                    failure.message.as_str(),
                    failure.hint.as_str()
                ),
                (
                    Code::BadContent,
                    said,
                    "`lights` loads a model's own lights: leave it out of other nodes"
                )
            );
        }
    }

    /// A cube with a light of each type `lights` names, and a node for each after the cube's, which shows it, in the
    /// shown scene with the cube's; its JSON then changed by `change`.
    fn lit_cube(lights: &[&str], change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        cube_with(|json| {
            let held: Vec<serde_json::Value> = lights
                .iter()
                .map(|kind| match *kind {
                    "spot" => json!({"type": "spot", "spot": {}}),
                    kind => json!({"type": kind}),
                })
                .collect();
            json["extensions"] = json!({"KHR_lights_punctual": {"lights": held}});
            for index in 0..lights.len() {
                push(
                    json,
                    "nodes",
                    json!({"extensions": {"KHR_lights_punctual": {"light": index}}}),
                );
                json["scenes"][0]["nodes"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!(index + 1));
            }
            change(json);
        })
    }

    #[test]
    fn a_models_lights_are_counted_as_its_shown_scene_instances_them_and_spawn_an_entity_each() {
        let facts = read_model(
            &lit_cube(&["directional", "point", "spot"], |_| {}),
            &mut no_files,
        )
        .unwrap();
        assert_eq!(
            (
                facts.suns,
                facts.point_lights,
                facts.spot_lights,
                facts.lights(),
                facts.entities
            ),
            (1, 1, 1, 3, 8),
            "the cube's node and primitive, and three nodes and the light each shows"
        );
        // Two nodes that show one light instance it twice; a light no node of the shown scene shows is not counted,
        // and a light of another scene of the file is not either, though its node spawns as the loader builds it.
        let facts = read_model(
            &lit_cube(&["point", "spot"], |json| {
                push(
                    json,
                    "nodes",
                    json!({"extensions": {"KHR_lights_punctual": {"light": 0}}}),
                );
                push(
                    json,
                    "nodes",
                    json!({"extensions": {"KHR_lights_punctual": {"light": 1}}}),
                );
                json["nodes"][1]["children"] = json!([3]);
                json["scenes"][0]["nodes"] = json!([0, 1]);
                push(json, "scenes", json!({"nodes": [4]}));
            }),
            &mut no_files,
        )
        .unwrap();
        assert_eq!(
            (facts.suns, facts.point_lights, facts.spot_lights),
            (0, 2, 0)
        );
        // A model's lights are kept from facts read before the canvas counted them as none.
        let old: ModelFacts = serde_json::from_value(json!({"format": "glb", "size": 1, "scene": 0,
            "triangles": 12, "entities": 2, "images": 0, "animations": 0, "bounds": [[0, 0, 0], [1, 1, 1]]}))
        .unwrap();
        assert_eq!(old.lights(), 0);
    }

    #[test]
    fn a_models_lights_are_read_as_the_loader_reads_them_whether_a_node_shows_them_or_not() {
        let refused_light = |light: serde_json::Value| {
            refused(&cube_with(|json| {
                json["extensions"] = json!({"KHR_lights_punctual": {"lights": [light]}});
            }))
        };
        let place = "`extensions.KHR_lights_punctual.lights[0]`";
        for (light, said) in [
            (json!({"type": "area"}), "is of a type glTF does not have"),
            (
                json!({"type": "point", "intensity": -1}),
                "has an intensity of -1",
            ),
            (json!({"type": "point", "range": 0}), "has a range of 0"),
            (
                json!({"type": "spot"}),
                "is a spot light without its `spot`",
            ),
            (
                json!({"type": "spot", "spot": {"innerConeAngle": 0.5, "outerConeAngle": 0.5}}),
                "has a cone of 0.5 to 0.5 radians",
            ),
            (
                json!({"type": "spot", "spot": {"outerConeAngle": 2}}),
                "has a cone of 0 to 2 radians",
            ),
        ] {
            let failure = refused_light(light.clone());
            assert_eq!(failure.code, Code::BadContent, "{light}: {failure:?}");
            assert!(
                failure.message.contains(&format!("{place} {said}")),
                "{light}: {failure:?}"
            );
        }
        // A node names a light the model does not hold.
        let failure = refused(&lit_cube(&["point"], |json| {
            json["nodes"][1]["extensions"]["KHR_lights_punctual"]["light"] = json!(1);
        }));
        assert_eq!(
            failure.message,
            "the model's node 1 names light 1, and the model has 1"
        );
        // A light of each type, each field as glTF bounds it, reads.
        assert!(
            read_model(
                &cube_with(|json| {
                    json["extensions"] = json!({"KHR_lights_punctual": {"lights": [
                        {"type": "directional", "color": [1, 0.5, 0], "intensity": 3},
                        {"type": "point", "intensity": 0, "range": 0.1},
                        {"type": "spot", "spot": {"innerConeAngle": 0, "outerConeAngle": std::f64::consts::FRAC_PI_2}}
                    ]}});
                }),
                &mut no_files
            )
            .is_ok()
        );
    }

    #[test]
    fn a_scenes_lights_count_its_models_whose_lights_load_each_for_each_node_and_take_the_neutral_suns_place()
     {
        let hash = ContentHash::of(b"model");
        let lit = ModelFacts {
            suns: 1,
            point_lights: 2,
            spot_lights: 1,
            ..read_model(&cube_glb(), &mut no_files).unwrap()
        };
        let models = BTreeMap::from([(hash.to_string(), lit.clone())]);
        let scene = |nodes: serde_json::Value| -> Scene {
            serde_json::from_value(json!({"nodes": nodes})).unwrap()
        };
        let model = |lights: serde_json::Value| json!({"model": hash.as_str(), "lights": lights});
        let shown = scene(json!([
            model(json!(true)),
            {"group": [model(json!({"shadows": true}))]},
            {"model": hash.as_str()},
            model(json!(false)),
            {"light": "sun"},
            {"light": "spot", "shadows": true}
        ]));
        assert_eq!(
            scene_lights(&shown.nodes, &models),
            SceneLights {
                suns: 3,
                lamps: 7,
                shadowed: 4
            }
        );
        assert!(shown.check_models(&models).is_ok());
        // The neutral sun: a scene of no light node lights itself with it unless a model whose lights load holds one.
        assert!(Scene::neutral_sun(
            &scene(json!([{"model": hash.as_str()}])).nodes,
            &models
        ));
        assert!(Scene::neutral_sun(
            &scene(json!([model(json!(false))])).nodes,
            &models
        ));
        assert!(!Scene::neutral_sun(
            &scene(json!([model(json!(true))])).nodes,
            &models
        ));
        assert!(!Scene::neutral_sun(
            &scene(json!([{"group": [model(json!({}))]}])).nodes,
            &models
        ));
        let dark = BTreeMap::from([(
            hash.to_string(),
            read_model(&cube_glb(), &mut no_files).unwrap(),
        )]);
        assert!(Scene::neutral_sun(
            &scene(json!([model(json!(true))])).nodes,
            &dark
        ));
        // Each cap, with the scene's own lights: 11 suns; 65 point and spot lights, of models of lamps alone; and 5
        // that cast shadows.
        let hint = "load the lights of fewer models, leave their shadows off, or give the scene fewer lights of \
                    its own";
        let lamps = BTreeMap::from([(
            hash.to_string(),
            ModelFacts {
                suns: 0,
                ..lit.clone()
            },
        )]);
        let past = |what: &str, most: usize| {
            format!(
                "the scene holds {what}, its own and those of the models whose lights load, each model's for each \
                 node that shows it, and a scene holds at most {most}"
            )
        };
        for (nodes, models, said) in [
            (
                [vec![model(json!(true)); 10], vec![json!({"light": "sun"})]].concat(),
                &models,
                past("11 suns", MAX_SCENE_SUNS),
            ),
            (
                [
                    vec![model(json!(true)); 21],
                    vec![json!({"light": "point"}); 2],
                ]
                .concat(),
                &lamps,
                past("65 point and spot lights", MAX_SCENE_LAMPS),
            ),
            (
                vec![
                    model(json!({"shadows": true})),
                    json!({"light": "spot", "shadows": true}),
                    json!({"light": "point", "shadows": true}),
                ],
                &models,
                past(
                    "5 point and spot lights that cast shadows",
                    MAX_SCENE_SHADOWED_LAMPS,
                ),
            ),
        ] {
            let held = scene(json!(nodes));
            assert!(held.check().is_ok(), "within the scene's own caps");
            let failure = held.check_models(models).unwrap_err();
            assert_eq!(
                (
                    failure.code,
                    failure.message.as_str(),
                    failure.hint.as_str()
                ),
                (Code::TooLarge, said.as_str(), hint)
            );
        }
        // One node fewer of each is within them.
        assert!(
            scene(json!(vec![model(json!(true)); 10]))
                .check_models(&models)
                .is_ok()
        );
        assert!(
            scene(json!(
                [
                    vec![model(json!(true)); 21],
                    vec![json!({"light": "point"})]
                ]
                .concat()
            ))
            .check_models(&lamps)
            .is_ok()
        );
        // A board's: two scenes of a model whose three lamps cast shadows, and one of three of its own: 9.
        let shadowed = scene(json!([model(json!({"shadows": true}))]));
        let own = scene(json!([
            {"light": "point", "shadows": true},
            {"light": "spot", "shadows": true},
            {"light": "point", "shadows": true, "move": [1, 0, 0]}
        ]));
        let past = board_costs_past([
            (0, shadowed.nodes.as_slice(), &models),
            (1, shadowed.nodes.as_slice(), &models),
            (2, own.nodes.as_slice(), &models),
        ])
        .expect("past the board's cap");
        assert_eq!(
            (past.0, past.1.message.as_str()),
            (
                2,
                "the board's scenes hold 9 point and spot lights that cast shadows, their models' among them, and a \
                 board's hold at most 8"
            )
        );
    }

    /// A cube with an animation of one channel, which moves the cube's node by `path` from the sampler's `input` and
    /// `output` accessors; its accessors 2, times, and 3, rotations, after the cube's, both of 8 elements in the
    /// cube's positions; its JSON then changed by `change`.
    fn animated_cube(
        path: &str,
        [input, output]: [usize; 2],
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Vec<u8> {
        cube_with(|json| {
            push(
                json,
                "accessors",
                json!({"bufferView": 0, "componentType": 5126, "count": 8, "type": "SCALAR"}),
            );
            push(
                json,
                "accessors",
                json!({"bufferView": 0, "componentType": 5122, "count": 8, "type": "VEC4"}),
            );
            json["animations"] = json!([{
                "channels": [{"sampler": 0, "target": {"node": 0, "path": path}}],
                "samplers": [{"input": input, "output": output}]
            }]);
            change(json);
        })
    }

    #[test]
    fn a_models_animations_are_read_as_the_loader_reads_them_their_keyframes_counted_and_their_channels_capped()
     {
        let still = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        // Times of 8 floats and translations of 8: the accessors of the times, 32 bytes, and of the rotations, 128,
        // as the canvas counts every component as four bytes, and the times and the translations again for the
        // channel, 32 and 96; or the times and the rotations, 32 and 128.
        let moved =
            read_model(&animated_cube("translation", [2, 0], |_| {}), &mut no_files).unwrap();
        assert_eq!(moved.animations, 1);
        assert_eq!(moved.decoded, still.decoded + 32 + 128 + 32 + 96);
        let turned = read_model(&animated_cube("rotation", [2, 3], |_| {}), &mut no_files).unwrap();
        assert_eq!(turned.decoded, still.decoded + 32 + 128 + 32 + 128);
        for interpolation in ["LINEAR", "STEP", "CUBICSPLINE"] {
            let file = animated_cube("scale", [2, 0], |json| {
                json["animations"][0]["samplers"][0]["interpolation"] = json!(interpolation);
            });
            assert!(read_model(&file, &mut no_files).is_ok(), "{interpolation}");
        }
        let channel = "the model's `animations[0].channels[0]`";
        for (file, said) in [
            (
                animated_cube("translation", [2, 0], |json| {
                    json["animations"][0]["channels"][0]["target"]["node"] = json!(1);
                }),
                format!("{channel} moves node 1, and the model has 1"),
            ),
            (
                animated_cube("translation", [2, 0], |json| {
                    json["animations"][0]["channels"][0]["sampler"] = json!(1);
                }),
                format!("{channel} names sampler 1, and its animation has 1"),
            ),
            (
                animated_cube("pointer", [2, 0], |_| {}),
                format!(
                    "{channel} moves a property the canvas's loader does not read, and a channel moves a node's \
                     `translation`, `rotation`, `scale` or `weights`"
                ),
            ),
            (
                animated_cube("translation", [2, 3], |_| {}),
                format!(
                    "{channel} reads its values from accessor 3, of type `VEC4` and component type 5122, and the \
                     canvas reads them as `VEC3` floats"
                ),
            ),
            (
                animated_cube("rotation", [2, 0], |_| {}),
                format!(
                    "{channel} reads its values from accessor 0, of type `VEC3` and component type 5126, and the \
                     canvas reads them as `VEC4` floats or integers of 8 or 16 bits"
                ),
            ),
            (
                animated_cube("rotation", [2, 3], |json| {
                    // Six of them fill the view of 96 bytes.
                    json["accessors"][3]["componentType"] = json!(5125);
                    json["accessors"][3]["count"] = json!(6);
                }),
                format!(
                    "{channel} reads its values from accessor 3, of type `VEC4` and component type 5125, and the \
                     canvas reads them as `VEC4` floats or integers of 8 or 16 bits"
                ),
            ),
            (
                animated_cube("weights", [2, 2], |json| {
                    json["accessors"][2]["componentType"] = json!(5125);
                }),
                format!(
                    "{channel} reads its times from accessor 2, of type `SCALAR` and component type 5125, and the \
                     canvas reads them as `SCALAR` floats"
                ),
            ),
            (
                animated_cube("translation", [0, 0], |_| {}),
                format!(
                    "{channel} reads its times from accessor 0, of type `VEC3` and component type 5126, and the \
                     canvas reads them as `SCALAR` floats"
                ),
            ),
            (
                animated_cube("translation", [2, 0], |json| {
                    json["accessors"][2].as_object_mut().unwrap().remove("bufferView");
                }),
                format!(
                    "{channel} reads its times from accessor 2, which has neither a buffer view nor sparse elements, \
                     and the canvas reads a channel's keyframes from them"
                ),
            ),
            (
                animated_cube("translation", [2, 4], |_| {}),
                "the model's `animations[0].samplers[0]` names accessor 4, and the model has 4".to_owned(),
            ),
            (
                animated_cube("translation", [2, 0], |json| {
                    json["animations"][0]["samplers"][0]["interpolation"] = json!("SMOOTH");
                }),
                "the model's `animations[0].samplers[0]` gives an `interpolation` glTF does not have, and a \
                 sampler's is `LINEAR`, `STEP` or `CUBICSPLINE`"
                    .to_owned(),
            ),
        ] {
            let failure = refused(&file);
            assert_eq!(
                (failure.code, failure.message.as_str()),
                (Code::BadContent, said.as_str())
            );
        }
        // Channels and samplers are counted before the model is read, all its animations together.
        let many = |channels: usize, samplers: usize| {
            animated_cube("translation", [2, 0], |json| {
                let animation = json!({
                    "channels": vec![json!({"sampler": 0, "target": {"node": 0, "path": "translation"}}); channels],
                    "samplers": vec![json!({"input": 2, "output": 0}); samplers]
                });
                json["animations"] = json!([animation, animation]);
            })
        };
        let most = usize::try_from(MAX_MODEL_CHANNELS).unwrap() / 2;
        assert!(read_model(&many(most, 1), &mut no_files).is_ok());
        for (file, what) in [
            (many(most + 1, 1), "channels"),
            (many(1, most + 1), "samplers"),
        ] {
            let failure = refused(&file);
            assert_eq!(
                (failure.code, failure.message),
                (
                    Code::TooLarge,
                    format!(
                        "the model's animations hold {} {what} together, and a model's hold at most \
                         {MAX_MODEL_CHANNELS}",
                        2 * most + 2
                    )
                )
            );
        }
    }

    #[test]
    fn a_primitives_morph_targets_are_read_as_the_loader_reads_them_and_their_bytes_counted_and_capped()
     {
        let morphed = |targets: serde_json::Value, change: &dyn Fn(&mut serde_json::Value)| {
            cube_with(|json| {
                json["meshes"][0]["primitives"][0]["targets"] = targets;
                change(json);
            })
        };
        let still = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        // Two targets of the cube's 8 vertices: 48 bytes a vertex a target, and their accessors read again for the
        // primitive.
        let facts = read_model(
            &morphed(
                json!([{"POSITION": 0}, {"POSITION": 0, "NORMAL": 0}]),
                &|_| {},
            ),
            &mut no_files,
        )
        .unwrap();
        assert_eq!(facts.decoded, still.decoded + 2 * 8 * 48 + 3 * 96);
        let place = "the model's `meshes[0].primitives[0]";
        let failure = refused(&morphed(json!(vec![json!({"POSITION": 0}); 257]), &|_| {}));
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::TooLarge,
                format!(
                    "{place}` has 257 morph targets, and a primitive has at most 256, as the canvas's loader takes no \
                     more"
                )
            )
        );
        assert!(
            read_model(
                &morphed(json!(vec![json!({"POSITION": 0}); 256]), &|_| {}),
                &mut no_files
            )
            .is_ok()
        );
        let failure = refused(&morphed(json!([{"POSITION": 1}]), &|_| {}));
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::BadContent,
                format!(
                    "{place}.targets[0].POSITION` is accessor 1, of type `SCALAR` and component type 5123, and the \
                     canvas reads a morph target's as `VEC3` floats"
                )
            )
        );
        let failure = refused(&morphed(json!([{"POSITION": 0}]), &|json| {
            json["meshes"][0]["primitives"][0]["attributes"] = json!({"NORMAL": 0});
        }));
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::BadContent,
                format!(
                    "{place}` has morph targets and no `POSITION`, by which the canvas's renderer places them"
                )
            )
        );
        let failure = refused(&cube_with(|json| {
            json["meshes"][0]["weights"] = json!(vec![0; 257]);
        }));
        assert_eq!(failure.code, Code::TooLarge, "{failure:?}");
        assert!(
            failure
                .message
                .starts_with("the model's `meshes[0].weights` gives 257 weights")
        );
        // A primitive of more vertices than a GPU without storage buffers holds targets for, and targets of more
        // bytes together than a GPU binds at once: sparse positions, whose file holds one element.
        let sparse = |count: u64| {
            json!({"componentType": 5126, "count": count, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 1],
                   "sparse": {"count": 1, "indices": {"bufferView": 1, "componentType": 5123},
                              "values": {"bufferView": 0}}})
        };
        let vertices = MAX_MORPH_VERTICES + 1;
        let failure = refused(&morphed(json!([{"POSITION": 2}]), &|json| {
            push(json, "accessors", sparse(vertices));
            json["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(2);
            json["meshes"][0]["primitives"][0]
                .as_object_mut()
                .unwrap()
                .remove("indices");
        }));
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::TooLarge,
                format!(
                    "{place}` has morph targets and {vertices} vertices, and a primitive with morph targets has at \
                     most {MAX_MORPH_VERTICES}, as a GPU without storage buffers holds them"
                )
            )
        );
        let failure = refused(&morphed(
            json!(vec![json!({"POSITION": 2}); 256]),
            &|json| {
                push(json, "accessors", sparse(11_000));
                json["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(2);
                json["meshes"][0]["primitives"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("indices");
            },
        ));
        assert_eq!(
            (failure.code, failure.message),
            (
                Code::TooLarge,
                format!(
                    "the model's morph targets take {} bytes as the canvas reads them, 48 a vertex a target, and a \
                     model's take at most {MAX_MODEL_MORPH}",
                    256 * 11_000 * 48
                )
            )
        );
    }

    #[test]
    fn the_paths_of_names_the_loader_builds_to_a_models_nodes_count_into_what_it_takes() {
        // The cube's node, and under it a chain of `count` nodes, each named by `name` bytes.
        let chained = |count: usize, name: usize| {
            cube_with(|json| {
                for index in 1..=count {
                    push(json, "nodes", json!({"name": "n".repeat(name)}));
                    json["nodes"][index - 1]["children"] = json!([index]);
                }
            })
        };
        let still = read_model(&cube_with(|_| {}), &mut no_files).unwrap();
        // Each node's path holds the names from its tree's root down to it, each its text and 32 bytes: the cube's
        // node is `GltfNode0`, 41 bytes, and the chain's nodes add 132 each to each path under them.
        let paths =
            |count: u64, name: u64| 41 * (count + 1) + (32 + name) * count * (count + 1) / 2;
        let facts = read_model(&chained(3, 100), &mut no_files).unwrap();
        assert_eq!(facts.decoded, still.decoded - 41 + paths(3, 100));
        // 60 nodes deep of names of 150,000 bytes, a file of 9 MB, would make the loader hold 275 MB of names; and with
        // 100 nodes named `x` under the deepest, each holding the whole chain's names again, 1.2 GB.
        let leaves = 100;
        let bushy = cube_with(|json| {
            for index in 1..=60 {
                push(json, "nodes", json!({"name": "n".repeat(150_000)}));
                json["nodes"][index - 1]["children"] = json!([index]);
            }
            json["nodes"][60]["children"] = json!((61..61 + leaves).collect::<Vec<u64>>());
            for _ in 0..leaves {
                push(json, "nodes", json!({"name": "x"}));
            }
        });
        let failure = refused(&bushy);
        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure.message.ends_with(&format!(
                ", {} for its nodes' paths of names, and a model takes at most {MAX_MODEL_DECODED}",
                paths(60, 150_000) + leaves * (41 + 60 * (32 + 150_000) + 32 + 1)
            )),
            "{}",
            &failure.message[..200.min(failure.message.len())]
        );
    }
}
