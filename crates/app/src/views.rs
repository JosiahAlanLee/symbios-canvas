//! 3D views (canvas #22): each `scene` item a pass draws gets a stage of its own, rendered off screen into an image
//! that the pass paints at the item's place.
//!
//! - A stage is a root entity on a render layer of its own, which it hands down to all it holds as they spawn
//!   (`Propagate<RenderLayers>`): an entity for each node, under its group's, a group's holding its nodes; a glTF
//!   instance of each model, whose file is loaded whole from the canvas's store through the asset source `store`
//!   ([`register_source`]), once, its scene and its animations' clips held as its parts ([`Model`]); each solid of a
//!   mesh and a material that every stage shares, one for each shape and size and one for each colour and surface; the
//!   scene's lights, or the neutral sun when it has none; and the ground, which receives shadows and casts none, drawn
//!   a hair under its height, so that what lies there shows over it ([`GROUND_SINK`]). Beside it, a 3D camera on the
//!   same layer renders into an image of the item's size in pixels, before the egui cameras that paint it (order -1),
//!   with 4x MSAA, the scene's ambient light and its tonemapping. Lights filter by layer, so stages never light each
//!   other: point and spot lights as the CPU clusters them, which [`cluster_by_layer`] asks for, as Bevy 0.20's GPU
//!   clustering hands every camera every one.
//! - The neutral light, which a light's `strength` and the scene's `ambient` are factors of, is [`NEUTRAL_SUN_LUX`],
//!   [`NEUTRAL_LAMP_LUMENS`] and [`NEUTRAL_AMBIENT`]. A sun's shadows fit the scene: one cascade over the sphere round
//!   twice what it shows, seen from the camera ([`fit_shadows`]).
//! - Layers come from a pool, from 1 up, as 0 is the window's; the lowest free first, back to the pool as a stage goes.
//!   A stage's layer may be past 63, the most `RenderLayers::layer` holds, so a stage's layers are built to grow.
//! - Each egui context that draws boards, the window's and each picture's, has a [`Link`]: its pass notes there each
//!   scene it draws, with its place in pixels and its theme, and reads there what the stage has ready, the image's
//!   texture or "loading". A context without a link, the stand-in's and every one of a canvas without a renderer,
//!   draws a plain panel in its place.
//! - [`sync`] runs in `PostUpdate` after egui's passes and before the transforms propagate and the cameras update: it
//!   spawns, sizes, rebuilds and poses each stage the passes drew, so that the frame that moved a camera renders it.
//! - A pass gives each scene's camera as its numbers stand in the pass: the values of the board's state it names, and
//!   the person's turn of the rest ([`crate::controls::Controls::scene`]). After the window's pass, [`follow`] gives a
//!   view drawn before another view's turn of the values both name those values, so that the two turn together in the
//!   frame, and their nodes that name them move together. A snapshot poses its own stages from its page's values, or
//!   each moment's, and the window's stay as they are.
//! - A change of a node's `move`, `turn` or `scale`, or of a light's `aim`, any node's inside its groups, moves its
//!   entity in place, and the ground with what the scene shows, and nothing loads again: the picking is found again
//!   from every entity, the ground's included, on the copies of the meshes it has. A change of the ambient light,
//!   the tonemapping, the background or the camera changes the camera alone. Any other change, and a change of theme,
//!   which shades the colours a scene names, builds the stage anew: its camera stays idle while the new models load,
//!   and the pass draws the last picture meanwhile, unless the image was made anew at another size, which leaves it
//!   blank, "loading".
//! - A new size, as the window or the layout changes, makes the image anew at it. A stage whose picture was whole and
//!   whose models are there renders it in the same frame, before egui paints it, and the pass draws it meanwhile, as
//!   the window shows no "loading" while it is resized; a stage whose models load is blank at its new size, "loading".
//! - A camera renders only once its models are there, in frames in which its stage changed and [`SETTLE_FRAMES`]
//!   after; otherwise its image keeps its last picture and nothing renders. A stage shows its picture once the render
//!   world says that it rendered a frame at or after the stage's last, with no pipeline still waiting to compile
//!   ([`Note`]); a stage whose last render had pipelines waiting renders again. While a stage loads, settles or waits
//!   for that word, the views are busy ([`Views::busy`]): the window then draws a frame every 16 ms, as nothing else
//!   wakes it when a model loads or a pipeline compiles in the background. Pipelines another stage waits for leave a
//!   stage at rest at rest.
//! - A pass draws a view only where a point of its place is in sight, so one on another page, scrolled out of its
//!   region or slid out of its pages node is not drawn. A stage of the window that its pass did not draw in a frame is
//!   out of sight: its camera renders nothing, its settling and its models' loading wait until the window draws it
//!   again, and it keeps the views busy only once it is drawn. A picture's stages go on every frame, and each keeps
//!   the views busy while the picture lasts.
//! - Each node entity carries the node's id when it has one ([`NodeId`]), and each stage keeps what a click on its view
//!   can hit ([`Picking`]), built from its entities once its models are there, and again as its nodes move: each mesh
//!   entity's surface in the scene's space, with the innermost node with an id round it, the ground's without one. A
//!   model's meshes live in the render world alone, so each mesh the render world would take whole is copied first,
//!   its positions and indices, in the frame it comes ([`copy_meshes`]); the canvas's own solids keep theirs in the
//!   main world, and are copied as a stage first picks them. A large copy builds its hierarchy on another thread
//!   ([`PickMesh::shared`]); while one of a stage's is still to come, the stage keeps the views busy, and a picture
//!   waits for it, so that the pins of its notes are placed. The pass that draws a view gets the picking with the
//!   stage's picture, while it is that of the scene the pass draws ([`want`]).
//! - What the board moves of a scene (canvas #56), the values of the board's state its nodes' fields name, the tracks
//!   on its nodes and the time of its models' animations, comes with each pass as [`Moves`], worked out by the pass
//!   ([`crate::controls::Controls::scene`]). A stage applies them only where they changed since the last: the
//!   transforms of the nodes' entities, a light's strength and colour, and each animation's player, seeked to the
//!   clock's position and paused, so that a snapshot of a moment poses it exactly. Nothing loads, no mesh is copied
//!   and no hierarchy is built again: the picking is placed anew from where each surface stands under its node
//!   ([`Anchor`]), its model's parts at rest, so a click picks an animated model's rest pose. The ground and the
//!   framing stay as the scene was put. A view renders while what moves it changes, and rests otherwise. A pass gets
//!   the picking as the last sync left it, so while nodes move, a click and a pin take them where they stood a frame
//!   before; a snapshot settles first. An animation's clip comes with its model's one load, and the stage is ready
//!   only once it is there; one whose clip's length is not known yet is not sought, and is sought again in each frame,
//!   its stage busy meanwhile ([`seek`]).
//! - The scenes the passes of a frame drew are staged first, then the stages of the window whose item, board or
//!   session went, or that it has not drawn for [`KEPT_FOR`], go; then, while the window keeps more than
//!   [`KEPT_STAGES`] stages or more than [`KEPT_PIXELS`] pixels in their images, the one it drew longest ago goes. A
//!   stage drawn in a frame never goes in it, even past a cap. A picture's stages count for neither cap: they go with
//!   the picture, whose link goes with its loader.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use bevy::app::{AnimationSystems, HierarchyPropagatePlugin, Propagate, PropagateSet};
use bevy::asset::io::{
    AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, Reader, VecReader,
};
use bevy::asset::{
    AssetEventSystems, AssetLoadError, LoadState, RecursiveDependencyLoadState, RenderAssetUsages,
};
use bevy::camera::visibility::{RenderLayers, VisibilitySystems};
use bevy::camera::{CameraUpdateSystems, ClearColorConfig, ImageRenderTarget, RenderTarget};
use bevy::diagnostic::FrameCount;
use bevy::ecs::schedule::{IntoScheduleConfigs, ScheduleConfigs};
use bevy::ecs::system::ScheduleSystem;
use bevy::gltf::{Gltf, GltfLoaderSettings, GltfMeshName};
use bevy::light::cluster::GlobalClusterSettings;
use bevy::light::{
    AmbientLight, CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLight,
    NotShadowCaster, PointLight, SpotLight,
};
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, PipelineCache, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::view::{DebandDither, Msaa, Tonemapping};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::transform::TransformSystems;
use bevy::world_serialization::{WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner};
use bevy_egui::{EguiPostUpdateSet, EguiTextureHandle, EguiUserTextures, egui};
use symbios_canvas_protocol::grown::MAX_NODE_NAMES;
use symbios_canvas_protocol::scene::{self, Pose, Triple};
use symbios_canvas_protocol::{
    CameraAt, CameraField, CameraValue, Ground, HeldContent, Id, ImageFormat, LightKind,
    ModelFacts, ModelFile, NodeGeometry, Scene, SceneNode, State, StateValue,
};

use crate::boards::Boards;
use crate::grown::{self, GrownNode};
use crate::picks::{self, PickMesh, Picking, Sides, Surface};
use crate::store::Store;

/// The name of the asset source that serves the canvas's store: `store://<hash>.glb`, and the files a glTF names by
/// their store names, such as `store://<hash>.bin`.
pub const STORE_SOURCE: &str = "store";

/// How many frames a camera renders after the last change of its stage: what MSAA and the shadows need to settle,
/// with one to spare.
pub const SETTLE_FRAMES: u32 = 3;

/// How long a stage of the window stays once the window stops drawing its item, as on another page or another tab.
pub const KEPT_FOR: Duration = Duration::from_secs(30);

/// How many stages the window keeps at most, those it drew last: each holds a camera, a render layer and the
/// entities of its scene, a glTF model's included, which the window's world carries while they wait. More views than
/// a board shows at once, so that turning pages back and forth builds nothing anew.
pub const KEPT_STAGES: usize = 32;

/// How many pixels the images of the window's stages hold at most, four images of [`MAX_SIDE`] a side: at 4 bytes a
/// pixel, 256 MiB of video memory, which a view out of sight holds for nothing but a quicker return.
pub const KEPT_PIXELS: u64 = 64 << 20;

/// The largest side of a stage's image, in pixels.
pub const MAX_SIDE: u32 = 4096;

/// How long a frame lasts while the views are busy, a model loading or a pipeline compiling.
pub const BUSY_FRAME: Duration = Duration::from_millis(16);

/// The neutral sun's illuminance, in lux: what a sun of `strength` 1 gives. The camera's default exposure, Blender's,
/// draws a surface the sun faces as the colour it gives, white as white, at about 3,100 lux; this is four fifths of it,
/// so that the ambient light adds the rest and only a shine goes past white.
pub const NEUTRAL_SUN_LUX: f32 = 2_500.0;

/// The neutral point or spot light, in lumens: what one of `strength` 1 gives. It lights a surface 2 m away, facing
/// it, as the neutral sun does, and fades with the square of the distance.
pub const NEUTRAL_LAMP_LUMENS: f32 = NEUTRAL_SUN_LUX * 4.0 * std::f32::consts::PI * 2.0 * 2.0;

/// The neutral ambient light, in candela a square metre: what an `ambient` of 1 gives, a quarter of what the neutral
/// sun gives a surface it faces, so that the side away from the sun reads as the colour in shade, not black.
pub const NEUTRAL_AMBIENT: f32 = 250.0;

/// A solid's colour when it gives none, in sRGB: a light grey.
pub(crate) const SOLID_COLOR: [u8; 3] = [200, 200, 200];

/// A solid's roughness when it gives none.
pub(crate) const SOLID_ROUGHNESS: f64 = 0.5;

/// The ground's colour when it gives none, in sRGB: a quiet grey, lit by the scene's lights.
const QUIET_GROUND: [u8; 3] = [140, 140, 140];

/// How far under its height the ground is drawn, as a share of the radius of the sphere round what the scene shows
/// (canvas #66): what lies at its height, such as a plane at the scene's lowest point, is drawn over it, at every
/// slant, not through it in stripes that shift as the view turns. A depth bias, as a material gives one, did not hold:
/// what tells two surfaces at one depth apart grows with the slant they are seen at, and a bias that held at every
/// slant would show what reaches under the ground through it. A click hits the ground where it is drawn, as every
/// other surface, and gives the point at its height ([`Picking::ground`]).
const GROUND_SINK: f64 = 1e-3;

/// On a stage's ground: how far under its height it is drawn, in metres ([`ground_sink`]), which a hit on it takes
/// back ([`picking_of`]).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct Sunk(f32);

/// How far under its height `y` the ground of a scene whose bounds are `bounds` is drawn, in metres: [`GROUND_SINK`]
/// of the radius round the bounds, and at least four steps of a 32-bit float at `y`, which the GPU holds it at, so
/// that it is drawn under its height even far from the origin.
fn ground_sink(bounds: Option<scene::Bounds>, y: f64) -> f32 {
    let share = GROUND_SINK * scene::sphere_of(bounds).1.max(1e-3);
    share.max(4.0 * f64::from(f32::EPSILON) * y.abs()) as f32
}

/// How many segments a round solid's mesh has round its axis: smooth at the largest view.
const ROUND_SEGMENTS: u32 = 64;

/// The share of a spot light's angle within which it shines whole, fading to its edge past it.
const SPOT_SOFT: f32 = 0.8;

/// How far round what a scene shows its suns' shadows reach, in radii of the sphere round it: as far as a shadow cast
/// on the ground under it reaches.
const SHADOW_REACH: f64 = 2.0;

/// A sun's shadow depth bias as a share of how far its one cascade reaches from the camera: Bevy's default bias, 0.02,
/// for a scene of a metre or so, framed from about 4 m.
const SHADOW_BIAS: f32 = 0.005;

/// Registers the asset source `store`, which serves the models of `store` by their hashes. It must come before
/// Bevy's asset plugin, as part of `DefaultPlugins`.
pub fn register_source(app: &mut App, store: &Store) {
    let store = store.clone();
    app.register_asset_source(
        STORE_SOURCE,
        AssetSourceBuilder::new(move || Box::new(StoreReader(store.clone()))),
    );
}

/// Reads models from the canvas's store: `<hash>.glb` and `<hash>.gltf` are the content under the hash, which
/// [`Store::get`] checks against it, and so are the files a glTF names by their store names, `<hash>.bin`,
/// `<hash>.png` and `<hash>.jpg` ([`symbios_canvas_protocol::ModelFile`]). Bevy's glTF loader resolves a file's name
/// against the model's own path, `<hash>.gltf` at the source's root, and loads an image by its extension. Nothing
/// else is there.
struct StoreReader(Store);

/// The hash a path of the source `store` names: `<hash>.glb` or `<hash>.gltf`, a model, or `<hash>.bin`, `<hash>.png`
/// or `<hash>.jpg`, a file a glTF names; each at the source's root.
fn model_hash(path: &Path) -> Option<&str> {
    let extension = path.extension()?.to_str()?;
    if !matches!(extension, "glb" | "gltf" | "bin" | "png" | "jpg")
        || path.parent() != Some(Path::new(""))
    {
        return None;
    }
    path.file_stem()?.to_str()
}

impl AssetReader for StoreReader {
    /// The file `path` names, read whole from the store; each read is said in the log, so that a load that reads a
    /// model's file again shows (canvas #56).
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let hash = model_hash(path).ok_or_else(|| AssetReaderError::NotFound(path.to_owned()))?;
        info!("the store serves {} to a load", path.display());
        match self.0.get(hash) {
            Ok(bytes) => Ok(VecReader::new(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(AssetReaderError::NotFound(path.to_owned()))
            }
            Err(error) => Err(AssetReaderError::Io(Arc::new(error))),
        }
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        // A model has no meta file: the canvas loads each with its own settings ([`load_model`]).
        Err::<VecReader, _>(AssetReaderError::NotFound(path.to_owned()))
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        Err(AssetReaderError::NotFound(path.to_owned()))
    }

    async fn is_directory<'a>(&'a self, _path: &'a Path) -> Result<bool, AssetReaderError> {
        Ok(false)
    }
}

/// Adds the views to a canvas that renders: the propagation of render layers into a stage as it spawns, [`sync`], and
/// in the render world the note of the frames rendered and of those after which pipelines still waited to compile.
pub fn plugin(app: &mut App) {
    let note = Arc::new(Mutex::new(Note::default()));
    app.add_plugins(HierarchyPropagatePlugin::<RenderLayers>::new(PostUpdate))
        .configure_sets(
            PostUpdate,
            PropagateSet::<RenderLayers>::default().before(VisibilitySystems::CheckVisibility),
        )
        .insert_resource(Views {
            note: Arc::clone(&note),
            ..Views::default()
        })
        .add_systems(Startup, cluster_by_layer)
        .add_systems(PostUpdate, in_order(sync))
        .add_systems(PostUpdate, copy_meshes.after(AssetEventSystems));
    // An avatar's pose written onto its joints as it changes (canvas #27).
    #[cfg(feature = "avatar")]
    grown::avatar_plugin(app);
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render
            .insert_resource(RenderedNote(note))
            .add_systems(Render, note_rendered.in_set(RenderSystems::Cleanup));
    }
}

/// Clusters the point and spot lights on the CPU, which keeps each to the cameras of its layers. Bevy 0.20's GPU
/// clustering, its default where compute shaders are, hands every camera every one, so that the lamps of one stage
/// lit the scenes of all the others (measured 2026-12-13, canvas #22).
fn cluster_by_layer(settings: Option<ResMut<GlobalClusterSettings>>) {
    if let Some(mut settings) = settings {
        settings.gpu_clustering = None;
    }
}

/// Where [`sync`] runs in `PostUpdate`: after egui's passes, which note the scenes they drew, and before the
/// animations pose their targets, the transforms propagate, the cameras update and the stages' layers are handed down,
/// so that the frame that moved a camera or seeked an animation renders it, from where it was moved to.
fn in_order<M>(
    system: impl IntoScheduleConfigs<ScheduleSystem, M>,
) -> ScheduleConfigs<ScheduleSystem> {
    system
        .after(EguiPostUpdateSet::EndPass)
        .before(TransformSystems::Propagate)
        .before(AnimationSystems)
        .before(CameraUpdateSystems)
        .before(PropagateSet::<RenderLayers>::default())
}

/// What the render world says of the frames it rendered, each by the [`FrameCount`] it extracted for it: the last it
/// rendered, and the last after which pipelines still waited to compile, which that frame drew without. Each word
/// carries its frame, so that it is read rightly however the render world runs: after each frame of the main world,
/// as the canvas has it (canvas #99), or a frame behind it, as with Bevy's pipelined rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Note {
    rendered: Option<u32>,
    waited: Option<u32>,
}

/// The render world's [`Note`], shared with the main world's [`Views`].
#[derive(Resource)]
struct RenderedNote(Arc<Mutex<Note>>);

/// Notes, once a frame has rendered, that it did, and whether the pipeline cache has pipelines still waiting to
/// compile. The cache updates what waits only as it takes up its queue before it renders, so what waits now waited as
/// the frame was drawn.
fn note_rendered(
    cache: Res<PipelineCache>,
    frame: Option<Res<FrameCount>>,
    note: Res<RenderedNote>,
) {
    let Some(frame) = frame else {
        return;
    };
    let mut note = note.0.lock().unwrap_or_else(PoisonError::into_inner);
    note.rendered = Some(frame.0);
    if cache.waiting_pipelines().next().is_some() {
        note.waited = Some(frame.0);
    }
}

/// Whether the frame `frame` is `since` or later, as frame counts wrap past `u32::MAX`.
fn not_before(frame: u32, since: u32) -> bool {
    frame.wrapping_sub(since) < u32::MAX / 2
}

/// The scene of a board's item, as a pass draws it: the stage's key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ViewKey {
    /// The session the board belongs to.
    pub session: Id,
    /// The board.
    pub board: Id,
    /// The scene's item.
    pub item: Id,
}

/// What a stage has ready for the pass that draws its scene.
#[derive(Debug, Clone, PartialEq)]
pub enum Showing {
    /// Not yet: its models load, or the render world has not said yet that it rendered them whole.
    Loading,
    /// Its image, rendered, as a texture of egui's.
    Ready(egui::TextureId),
    /// Its image as it was before its scene changed its models, kept while the new ones load, or made anew at a new
    /// size and rendered in the frame that made it: drawn, but not yet the scene as it is, rendered whole, so a picture
    /// waits on.
    Kept(egui::TextureId),
    /// A model that could not be loaded, and why.
    Failed(String),
}

/// A scene a pass drew: the stage's key, its content, its camera's numbers as the pass has them, what the board moves
/// of its nodes (canvas #56), the values of the board's state its camera's fields and its nodes' fields name, its size
/// in pixels, the colour behind it when it gives none and whether the pass draws in the dark theme, which shades a
/// background named by its colour.
struct Wanted {
    key: ViewKey,
    content: Option<Arc<HeldContent>>,
    camera: CameraAt,
    moves: Option<Arc<Moves>>,
    follows: Vec<(CameraField, Id)>,
    node_follows: Vec<(usize, NodeField, Id)>,
    pixels: [u32; 2],
    behind: [u8; 3],
    dark: bool,
}

/// A number of a node's fields that names a value of the board's state (canvas #56): a component of its `move` or its
/// `turn`, its `scale` along an axis, or a light's `strength`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeField {
    /// Its `move` along x, y or z.
    At(usize),
    /// Its `turn` about x, y or z.
    Turn(usize),
    /// Its `scale` along x, y or z.
    Scale(usize),
    /// A light's `strength`.
    Strength,
    /// A number of a grown node's or a texture's fields (M6), by the place of its name among the node's
    /// ([`SceneNode::grown_names`]).
    Value(usize),
}

impl NodeField {
    /// Sets the field of `moved` to `number`, held to what a put lets it give, as a node's field reads the state
    /// ([`SceneNode::place_with`] and the others).
    fn set(self, moved: &mut NodeMove, number: f64) {
        match self {
            Self::At(axis) => moved.at[axis] = scene::held_number(number, 0.0),
            Self::Turn(axis) => moved.turn[axis] = scene::held_number(number, 0.0),
            Self::Scale(axis) => moved.scale[axis] = scene::held_scale(number),
            Self::Strength => moved.strength = scene::held_strength(number),
            Self::Value(index) => {
                if let Some(value) = moved.values.get_mut(index) {
                    *value = Some(number);
                }
            }
        }
    }
}

/// The values of the board's state the fields of `nodes` name, each with its node's place in [`Moves`], in the order
/// [`scene::walk_nodes`] visits them, and the field it moves: a name a `turn` gives as one number turns about y, and
/// one a `scale` gives as one number scales along each axis.
fn node_follows(nodes: &[SceneNode]) -> Vec<(usize, NodeField, Id)> {
    let mut found = Vec::new();
    let mut place = 0;
    scene::walk_nodes(nodes, &mut |node| {
        let mut name = |field: NodeField, value: &CameraValue| {
            if let Some(name) = value.name() {
                found.push((place, field, name.clone()));
            }
        };
        for (axis, value) in node.at.iter().flatten().enumerate() {
            name(NodeField::At(axis), value);
        }
        match &node.turn {
            Some(Triple::One(about_y)) => name(NodeField::Turn(1), about_y),
            Some(Triple::Three(turns)) => {
                for (axis, value) in turns.iter().enumerate() {
                    name(NodeField::Turn(axis), value);
                }
            }
            None => {}
        }
        match &node.scale {
            Some(Triple::One(all)) => {
                for axis in 0..3 {
                    name(NodeField::Scale(axis), all);
                }
            }
            Some(Triple::Three(each)) => {
                for (axis, value) in each.iter().enumerate() {
                    name(NodeField::Scale(axis), value);
                }
            }
            None => {}
        }
        if let Some(strength) = &node.strength {
            name(NodeField::Strength, strength);
        }
        for (index, grown) in node.grown_names().into_iter().enumerate() {
            found.push((place, NodeField::Value(index), grown.clone()));
        }
        place += 1;
    });
    found
}

/// What one egui context's passes and the stages share: the scenes the last pass drew, and what each stage has ready.
#[derive(Default)]
pub struct Seen {
    wanted: Vec<Wanted>,
    shows: HashMap<ViewKey, Shows>,
}

/// What a stage has ready for its context's next pass: what it shows, the content it shows it for, and what a click
/// on it hits, once its scene is built (canvas #23).
type Shows = (Showing, Arc<HeldContent>, Option<Arc<Picking>>);

/// The link of one egui context to its stages ([`Views::link`]).
pub type Link = Arc<Mutex<Seen>>;

/// What the scene `content` of `key` shows, seen through its camera's numbers `camera` as the pass has them, its nodes
/// moved as `moves` says, none for a scene that stands as it was put (canvas #56), drawn
/// `pixels` in size with `behind` behind it when it gives no background, in the dark theme when `dark`: noted for
/// [`sync`], with the content when the stage has another or none; and what its stage has ready now, from the frame
/// before, its last picture while it is rebuilt, with what a click on it can hit, while the stage's nodes and ground
/// stand as `content` has them ([`Build::Same`]).
pub fn want(
    link: &Link,
    key: ViewKey,
    (content, camera, moves): (&HeldContent, CameraAt, Option<Moves>),
    pixels: [u32; 2],
    behind: [u8; 3],
    dark: bool,
) -> (Showing, Option<Arc<Picking>>) {
    let mut seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    let (showing, same, picking) = match seen.shows.get(&key) {
        Some((showing, held, picking)) => {
            let same = **held == *content;
            let picking = picking
                .as_ref()
                .filter(|_| same || build_change(held, content) == Build::Same)
                .map(Arc::clone);
            (showing.clone(), same, picking)
        }
        None => (Showing::Loading, false, None),
    };
    let follows = match content {
        HeldContent::Scene {
            camera: Some(given),
            ..
        } => given
            .follows()
            .into_iter()
            .map(|(field, name)| (field, name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let node_follows = match content {
        HeldContent::Scene { nodes, .. } => node_follows(nodes),
        _ => Vec::new(),
    };
    seen.wanted.push(Wanted {
        key,
        content: (!same).then(|| Arc::new(content.clone())),
        camera,
        moves: moves.map(Arc::new),
        follows,
        node_follows,
        pixels,
        behind,
        dark,
    });
    (showing, picking)
}

/// Takes the values of the board's state the pass changed, `changed`, into the cameras and the nodes of the scenes it
/// drew that name them: a view drawn before another view's turn or drag in the pass, or another control's change,
/// turns and moves with it in the same frame, as two views that name the same values turn together, and their nodes
/// move together (canvas #56).
pub fn follow(link: &Link, changed: &State) {
    if changed.is_empty() {
        return;
    }
    let mut seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    for wanted in &mut seen.wanted {
        for (field, name) in &wanted.follows {
            if let Some(StateValue::Number(number)) = changed.get(name) {
                wanted.camera.set(*field, Some(*number));
            }
        }
        for (place, field, name) in &wanted.node_follows {
            if let Some(StateValue::Number(number)) = changed.get(name)
                && let Some(moves) = &mut wanted.moves
                && let Some(moved) = Arc::make_mut(moves).0.get_mut(*place)
            {
                field.set(moved, *number);
            }
        }
    }
}

/// Whether every scene the context's pass drew so far is ready, rendered or failed, from a stage of its content at
/// its size, with its picking ready to place pins ([`Picking::ready`]): what a picture waits for before it counts its
/// settled frames, so that it shows the pins of a large model's notes.
pub fn all_ready(link: &Link) -> bool {
    let seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    seen.wanted.iter().all(|wanted| {
        wanted.content.is_none()
            && seen
                .shows
                .get(&wanted.key)
                .is_some_and(|(showing, _, picking)| {
                    matches!(showing, Showing::Ready(_) | Showing::Failed(_))
                        && picking.as_ref().is_none_or(|picking| picking.ready())
                })
    })
}

/// The items of the scenes the context's pass drew so far: for tests of what a pass asks of its stages.
#[cfg(test)]
pub fn wanted_items(link: &Link) -> Vec<Id> {
    let seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    seen.wanted
        .iter()
        .map(|wanted| wanted.key.item.clone())
        .collect()
}

/// Shows the scene of `key` to the context of `link` as ready, with `content` and what a click on it can hit,
/// `picking`, as a stage would after a frame: for tests of a pass that picks on a view without a renderer.
#[cfg(test)]
pub fn show_ready(link: &Link, key: ViewKey, content: &HeldContent, picking: Picking) {
    let mut seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    seen.shows.insert(
        key,
        (
            Showing::Ready(egui::TextureId::User(0)),
            Arc::new(content.clone()),
            Some(Arc::new(picking)),
        ),
    );
}

/// The pixels of a place of `points` at `pixels_per_point`: each side at least 1 and at most [`MAX_SIDE`].
pub fn pixels_of(points: egui::Vec2, pixels_per_point: f32) -> [u32; 2] {
    let side = |points: f32| {
        let pixels = (points * pixels_per_point).round();
        // INTENTIONAL: held within 1 to MAX_SIDE first, so the cast loses nothing.
        pixels.clamp(1.0, MAX_SIDE as f32) as u32
    };
    [side(points.x), side(points.y)]
}

/// The stages, by the link of the context that draws them, and the layers they hold.
#[derive(Resource, Default)]
pub struct Views {
    links: Vec<Owner>,
    stages: Vec<Stage>,
    layers: BTreeSet<usize>,
    solids: Solids,
    note: Arc<Mutex<Note>>,
    busy: bool,
    /// The copies of the meshes a stage may pick on, by their assets ([`PickMesh`]).
    copies: HashMap<AssetId<Mesh>, Arc<PickMesh>>,
}

/// A context that draws scenes: its link, held weakly so that its stages go with it, and whether its stages go when
/// their items leave the live boards, as the window's do; a picture's draw its page as it was asked for.
struct Owner {
    link: Weak<Mutex<Seen>>,
    follows_boards: bool,
}

impl Views {
    /// A new link, for an egui context that draws boards: the window's, whose stages follow the live boards, or a
    /// picture's.
    pub fn link(&mut self, follows_boards: bool) -> Link {
        let link = Link::default();
        self.links.push(Owner {
            link: Arc::downgrade(&link),
            follows_boards,
        });
        link
    }

    /// Whether a stage loads, settles, waits for the render world to say that it rendered whole, or waits for the
    /// hierarchy of a large model's copy, which its pins wait for ([`Picking::ready`]): the window then draws a frame
    /// every [`BUSY_FRAME`].
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Views that are busy as `busy` says, with no stage: for tests of what the window does while they are.
    #[cfg(test)]
    pub fn busy_as(busy: bool) -> Self {
        Self {
            busy,
            ..Self::default()
        }
    }

    /// The lowest layer no stage holds, from 1 up.
    fn take_layer(&mut self) -> usize {
        let layer = (1..)
            .find(|layer| !self.layers.contains(layer))
            .unwrap_or(usize::MAX);
        self.layers.insert(layer);
        layer
    }
}

/// How far a stage's models have come.
#[derive(Debug, Clone, PartialEq)]
enum Loading {
    /// Loading: its models, or their instances, are not there yet.
    Models,
    /// There, rendered this many frames since.
    Rendered(u32),
    /// A model failed to load, and why.
    Failed(String),
}

/// What a stage's image holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picture {
    /// Nothing to show yet: the stage is new, or its image was made anew at another size.
    Blank,
    /// The picture of the models it showed before it was built anew, kept while the new ones load and render; or its
    /// picture at a new size, which its camera renders in the frame its image was made anew, not yet said whole.
    Kept,
    /// Its scene, rendered with no pipeline waiting.
    Whole,
}

/// How far a stage has come: its models' loading, the frames its camera still renders, the frame it last rendered in,
/// by the count the render world extracts for it, and what its image holds.
#[derive(Debug, Clone, PartialEq)]
struct Progress {
    loading: Loading,
    settle: u32,
    rendered: Option<u32>,
    picture: Picture,
    /// Whether a grown node of the stage grows (M6): what it shows is not the scene as it is yet.
    growing: bool,
    /// Why a grown node's last growth failed, which the stage shows as a model's failure.
    grown_failed: Option<String>,
}

impl Progress {
    /// A new stage's: its models loading, its image blank.
    fn new() -> Self {
        Self {
            loading: Loading::Models,
            settle: SETTLE_FRAMES,
            rendered: None,
            picture: Picture::Blank,
            growing: false,
            grown_failed: None,
        }
    }

    /// Its stage changed: its camera renders again, and settles.
    fn changed(&mut self) {
        self.settle = SETTLE_FRAMES;
    }

    /// Its stage was built anew: its models load again, and a whole picture it had is kept meanwhile.
    fn rebuilt(&mut self) {
        self.loading = Loading::Models;
        self.rendered = None;
        if self.picture == Picture::Whole {
            self.picture = Picture::Kept;
        }
        self.settle = SETTLE_FRAMES;
    }

    /// Its image was made anew at another size. With its models there and its picture whole, its camera renders it
    /// at the new size in this frame ([`Progress::step`]), before egui paints the image, so the picture is kept, to be
    /// said whole once the render world has rendered it; otherwise the image holds nothing now.
    fn resized(&mut self) {
        self.picture =
            if self.picture == Picture::Whole && matches!(self.loading, Loading::Rendered(_)) {
                Picture::Kept
            } else {
                Picture::Blank
            };
        self.settle = SETTLE_FRAMES;
    }

    /// One frame, the `frame`th by the count the render world extracts for it, the stage's models now as far as
    /// `loaded`, `note` what the render world said last: whether its camera renders in it. Models that came, or
    /// failed, start it settling. Once it has settled, the render world's word on a frame at or after its last render
    /// makes its picture whole, or, when pipelines waited after that frame, has it render again. Its camera renders
    /// only once its models are there, and only while it settles.
    fn step(&mut self, loaded: Option<Loading>, frame: u32, note: Note) -> bool {
        if let Some(loaded) = loaded
            && loaded != Loading::Models
        {
            self.loading = loaded;
            self.settle = SETTLE_FRAMES;
            self.rendered = None;
        }
        if matches!(self.loading, Loading::Rendered(_))
            && self.picture != Picture::Whole
            && let Some(rendered) = self.rendered
            && note.rendered.is_some_and(|last| not_before(last, rendered))
        {
            if note
                .waited
                .is_some_and(|waited| not_before(waited, rendered))
            {
                // Pipelines waited after its last render, which may lack what they draw: it renders again.
                self.settle = SETTLE_FRAMES;
            } else if self.settle == 0 {
                self.picture = Picture::Whole;
            }
        }
        let renders = self.settle > 0 && matches!(self.loading, Loading::Rendered(_));
        if renders {
            self.settle -= 1;
            self.rendered = Some(frame);
            if let Loading::Rendered(frames) = &mut self.loading {
                *frames = frames.saturating_add(1);
            }
        }
        renders
    }

    /// What the stage has ready for a pass, its image `texture`: its picture once it is whole, the one it kept while it
    /// is rebuilt or while a grown node grows, or why a model or a growth failed.
    fn showing(&self, texture: egui::TextureId) -> Showing {
        if let Some(why) = &self.grown_failed {
            return Showing::Failed(why.clone());
        }
        match (&self.loading, self.picture) {
            (Loading::Failed(why), _) => Showing::Failed(why.clone()),
            (_, Picture::Whole) if self.growing => Showing::Kept(texture),
            (_, Picture::Whole) => Showing::Ready(texture),
            (_, Picture::Kept) => Showing::Kept(texture),
            (_, Picture::Blank) => Showing::Loading,
        }
    }

    /// Whether the stage keeps the views busy: its models load, a grown node grows, or they are there and it settles
    /// or waits for the render world to say it rendered them whole. Pipelines that wait for another stage leave one at
    /// rest at rest.
    fn busy(&self) -> bool {
        if self.growing {
            return true;
        }
        match self.loading {
            Loading::Models => true,
            Loading::Rendered(_) => self.settle > 0 || self.picture != Picture::Whole,
            Loading::Failed(_) => false,
        }
    }
}

/// A scene's stage: its root and what it holds, its camera and the image it renders into.
struct Stage {
    owner: Weak<Mutex<Seen>>,
    key: ViewKey,
    layer: usize,
    root: Entity,
    camera: Entity,
    image: Handle<Image>,
    texture: egui::TextureId,
    content: Arc<HeldContent>,
    /// The entity of each node, in the order [`scene::walk_nodes`] visits them, groups before what they hold.
    nodes: Vec<Entity>,
    /// Each model it shows, one for each node whose model has facts, its file held whole ([`Model`]).
    models: Vec<Model>,
    /// The suns that cast shadows, the neutral one among them, whose cascades fit the scene and its camera.
    suns: Vec<Entity>,
    /// The ground, when the scene has one.
    ground: Option<Entity>,
    /// The meshes and the materials its solids and its ground share with other stages.
    solids: Used,
    /// Whether it was built for the dark theme, which shades the colours its scene names.
    dark: bool,
    pixels: [u32; 2],
    pose: Option<Pose>,
    clear: Color,
    progress: Progress,
    /// What a click on its view can hit, once its models are there; none while they load, or failed.
    picking: Option<Arc<Picking>>,
    /// Where each of the picking's surfaces stands under its node, in the picking's order, and the node of each of
    /// its nodes, so that the picking is placed anew as the nodes move (canvas #56).
    anchors: (Vec<Anchor>, Vec<usize>),
    /// The parent of each node, by its place in `nodes`; none for one under the root.
    parents: Vec<Option<usize>>,
    /// What the board moves of its nodes as they stand now; none while they stand as the content puts them.
    moves: Option<Arc<Moves>>,
    /// The animations its models' instances play (canvas #56).
    playing: Vec<Playing>,
    /// Its grown nodes and its textured solids (M6), each with its entity, in the stage's order.
    grown: Vec<GrownNode>,
    /// When its context's pass drew it last.
    drawn: Instant,
    /// Whether its context's pass drew it in this frame: a stage of the window that it did not draw is out of sight,
    /// and neither renders nor moves on.
    in_sight: bool,
}

/// A model a stage shows, for a node whose model has facts: the model's file, loaded whole ([`load_model`]), which
/// holds its scenes and the clips of its animations as its parts, so that they stay while the stage holds it and the
/// file is read once, whatever the stage takes from it (canvas #56); which of its scenes the node shows, and that
/// scene's handle once the file is there; the instance of the scene, an entity of its own until then; the node's place
/// in the stage's order; whether the model's own lights load and cast shadows, as its node says
/// ([`SceneNode::model_lights`]), none when they do not load; and the place among the file's animations of the one the
/// node plays, if any.
struct Model {
    file: Handle<Gltf>,
    scene: usize,
    shown: Option<Handle<WorldAsset>>,
    instance: Entity,
    node: usize,
    lights: Option<bool>,
    clip: Option<usize>,
}

impl Model {
    /// The clip of the animation its node plays, from its file as `world` holds it: none for a node that plays none,
    /// or while the file is not there.
    fn clip(&self, world: &World) -> Option<Handle<AnimationClip>> {
        let gltf = world.get_resource::<Assets<Gltf>>()?.get(&self.file)?;
        gltf.animations.get(self.clip?).cloned()
    }
}

/// Every frame, after egui's passes: each scene a pass drew gets its stage, spawned, sized, rebuilt and posed as the
/// pass drew it, and what each stage has ready goes back to its context. Stages of a context that went go, and so do
/// those of the window whose item, board or session went or which it has not drawn for [`KEPT_FOR`], and those it
/// drew longest ago past its caps, [`KEPT_STAGES`] and [`KEPT_PIXELS`]. A stage of the window it did not draw in the
/// frame renders nothing and waits.
pub fn sync(world: &mut World) {
    sync_at(world, Instant::now());
}

/// [`sync`] at the time `now`.
fn sync_at(world: &mut World, now: Instant) {
    let mut views = world.remove_resource::<Views>().unwrap_or_default();
    views.links.retain(|owner| owner.link.strong_count() > 0);
    // A context that went takes its stages with it: a picture's go with its loader.
    let (stages, gone): (Vec<Stage>, Vec<Stage>) = std::mem::take(&mut views.stages)
        .into_iter()
        .partition(|stage| owner_of(&views, stage).is_some());
    views.stages = stages;
    for stage in gone {
        drop_stage(world, &mut views, stage);
    }
    // The frame count the render world extracts for this frame: `FrameCount` goes up in `Last`, after this.
    let frame = world
        .get_resource::<FrameCount>()
        .map_or(0, |count| count.0.wrapping_add(1));
    let owners: Vec<Link> = views
        .links
        .iter()
        .filter_map(|owner| owner.link.upgrade())
        .collect();
    // What the passes of this frame drew first, so that a stage drawn in it is drawn as of now ...
    for stage in &mut views.stages {
        stage.in_sight = false;
    }
    for link in &owners {
        let wanted =
            std::mem::take(&mut link.lock().unwrap_or_else(PoisonError::into_inner).wanted);
        for wanted in wanted {
            stage_wanted(world, &mut views, link, wanted, now);
        }
    }
    // ... and only then the window's stages that are not drawn any more go.
    let (stages, gone): (Vec<Stage>, Vec<Stage>) = std::mem::take(&mut views.stages)
        .into_iter()
        .partition(|stage| {
            let follows = owner_of(&views, stage).is_some_and(|owner| owner.follows_boards);
            stays(
                follows,
                is_scene(world.resource::<Boards>(), &stage.key),
                now.saturating_duration_since(stage.drawn),
            )
        });
    views.stages = stages;
    for stage in gone {
        drop_stage(world, &mut views, stage);
    }
    // ... and past the caps on what the window keeps, those it drew longest ago, never one drawn in this frame.
    let mut past = past_caps(&views);
    // The last place first, so that each removal leaves the places still to come where they were.
    past.sort_unstable_by(|one, other| other.cmp(one));
    for index in past {
        let stage = views.stages.remove(index);
        drop_stage(world, &mut views, stage);
    }
    views.prune_solids();
    let note = *views.note.lock().unwrap_or_else(PoisonError::into_inner);
    let windows: Vec<bool> = views
        .stages
        .iter()
        .map(|stage| owner_of(&views, stage).is_some_and(|owner| owner.follows_boards))
        .collect();
    let Views { stages, copies, .. } = &mut views;
    for (stage, window) in stages.iter_mut().zip(&windows) {
        if *window && !stage.in_sight {
            rest(world, stage);
        } else {
            advance(world, stage, (frame, note), copies);
        }
    }
    // Only what is in sight keeps the views busy: the stages the window drew in this frame, and every picture's. A
    // stage whose picking waits for a hierarchy keeps them busy too, as nothing else wakes the window to place its
    // pins once the hierarchy is there.
    views.busy = views.stages.iter().zip(&windows).any(|(stage, window)| {
        (stage.in_sight || !*window)
            && (stage.progress.busy()
                || stage
                    .picking
                    .as_ref()
                    .is_some_and(|picking| !picking.ready()))
    });
    for link in &owners {
        let mut seen = link.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = Arc::downgrade(link);
        seen.shows = views
            .stages
            .iter()
            .filter(|stage| Weak::ptr_eq(&stage.owner, &ours))
            .map(|stage| {
                let showing = stage.progress.showing(stage.texture);
                (
                    stage.key.clone(),
                    (showing, Arc::clone(&stage.content), stage.picking.clone()),
                )
            })
            .collect();
    }
    world.insert_resource(views);
}

/// The places in `views.stages` of the window's stages that go past its caps, [`KEPT_STAGES`] and [`KEPT_PIXELS`]:
/// while either is passed, the one it drew longest ago of those it did not draw in this frame. A stage drawn in the
/// frame never goes, even past a cap, and a picture's stages neither count nor go.
fn past_caps(views: &Views) -> Vec<usize> {
    let window: Vec<usize> = views
        .stages
        .iter()
        .enumerate()
        .filter(|(_, stage)| owner_of(views, stage).is_some_and(|owner| owner.follows_boards))
        .map(|(index, _)| index)
        .collect();
    let pixels_of = |index: usize| {
        let [width, height] = views.stages[index].pixels;
        u64::from(width) * u64::from(height)
    };
    let mut count = window.len();
    let mut pixels: u64 = window.iter().map(|&index| pixels_of(index)).sum();
    let mut unseen: Vec<usize> = window
        .into_iter()
        .filter(|&index| !views.stages[index].in_sight)
        .collect();
    unseen.sort_by_key(|&index| views.stages[index].drawn);
    let mut past = Vec::new();
    for index in unseen {
        if count <= KEPT_STAGES && pixels <= KEPT_PIXELS {
            break;
        }
        count -= 1;
        pixels -= pixels_of(index);
        past.push(index);
    }
    past
}

/// The context that draws `stage`, while it lasts.
fn owner_of<'a>(views: &'a Views, stage: &Stage) -> Option<&'a Owner> {
    views
        .links
        .iter()
        .find(|owner| Weak::ptr_eq(&owner.link, &stage.owner))
}

/// Whether a stage stays, once the passes of the frame drew what they drew: a picture's always, while the picture
/// lasts; the window's while its item is a scene on the live boards, `on_boards`, and the window drew it less than
/// [`KEPT_FOR`] ago, `unseen`.
fn stays(follows_boards: bool, on_boards: bool, unseen: Duration) -> bool {
    !follows_boards || (on_boards && unseen < KEPT_FOR)
}

/// Whether the live boards still have the scene of `key`.
fn is_scene(boards: &Boards, key: &ViewKey) -> bool {
    boards.find(&key.session, &key.board).is_some_and(|board| {
        board
            .items
            .iter()
            .any(|item| item.id == key.item && matches!(item.content, HeldContent::Scene { .. }))
    })
}

/// The stage of a scene a pass drew: made when there is none, its nodes moved or the stage built anew when the
/// scene changed ([`build_change`]) or the theme did, sized, cleared, lit and posed as the pass drew it, with its suns'
/// shadows fitted to what it shows and where its camera is.
fn stage_wanted(world: &mut World, views: &mut Views, link: &Link, wanted: Wanted, now: Instant) {
    let ours = Arc::downgrade(link);
    let index = match views
        .stages
        .iter()
        .position(|stage| Weak::ptr_eq(&stage.owner, &ours) && stage.key == wanted.key)
    {
        Some(index) => index,
        None => {
            let Some(content) = wanted.content.clone() else {
                // The pass took a stage for there that has gone since: it asks again with its content next pass.
                return;
            };
            let stage = new_stage(
                world,
                views,
                ours,
                wanted.key.clone(),
                content,
                (wanted.pixels, wanted.dark),
            );
            views.stages.push(stage);
            views.stages.len() - 1
        }
    };
    let Views {
        stages,
        solids,
        copies,
        ..
    } = views;
    let stage = &mut stages[index];
    stage.drawn = now;
    stage.in_sight = true;
    let (mut placed, mut moved) = (false, false);
    if let Some(content) = wanted.content
        && *content != *stage.content
    {
        match build_change(&stage.content, &content) {
            Build::Same => {}
            Build::Moved => {
                place_nodes(world, stage, &content);
                // The entities stand as the content puts them: what the board moves is applied to them anew.
                stage.moves = None;
                placed = true;
            }
            Build::New => rebuild(world, solids, stage, &content),
        }
        look(world, stage.camera, &content);
        stage.content = content;
        stage.progress.changed();
    }
    if wanted.dark != stage.dark {
        // The colours the scene names are shaded for the theme it is drawn in.
        stage.dark = wanted.dark;
        let content = Arc::clone(&stage.content);
        rebuild(world, solids, stage, &content);
        stage.progress.changed();
    }
    // What the board moves, applied where it changed, and the picking placed anew with it (canvas #56).
    if wanted.moves != stage.moves {
        let content = Arc::clone(&stage.content);
        apply_moves(
            world,
            stage,
            &content,
            (stage.moves.as_deref(), wanted.moves.as_deref()),
        );
        stage.moves = wanted.moves;
        moved = true;
        seek(world, stage);
        stage.progress.changed();
    }
    if matches!(stage.progress.loading, Loading::Rendered(_)) {
        if placed {
            // The put moved the ground too, which hangs under the root: the picking is found again from every
            // entity's transform, its meshes the copies it has.
            let (picking, anchors) = picking_of(world, stage, copies);
            stage.picking = Some(Arc::new(picking));
            stage.anchors = anchors;
        } else if moved {
            stage.picking = repick(world, stage);
        }
    }
    if wanted.pixels != stage.pixels {
        world
            .resource_mut::<Assets<Image>>()
            .insert(&stage.image, target_image(wanted.pixels))
            .ok();
        stage.pixels = wanted.pixels;
        stage.progress.resized();
    }
    let clear = background(&stage.content, wanted.behind, wanted.dark);
    if clear != stage.clear {
        if let Some(mut camera) = world.get_mut::<Camera>(stage.camera) {
            camera.clear_color = ClearColorConfig::Custom(clear);
        }
        stage.clear = clear;
        stage.progress.changed();
    }
    let pose = pose_of(&stage.content, &wanted.camera, stage.pixels);
    if pose != stage.pose || placed {
        if let Some(pose) = pose {
            place_camera(world, stage.camera, &pose);
            fit_shadows(world, stage, &pose);
        }
        stage.pose = pose;
        stage.progress.changed();
    }
}

/// What a change of a stage's scene does to what the stage holds.
#[derive(Debug, PartialEq, Eq)]
enum Build {
    /// Nothing: the same nodes and ground; the camera, the size, the background, the ambient light or the tonemapping
    /// changed, which only move, size, clear or light it.
    Same,
    /// Each node's entity moves where the node now puts it, and the ground with what the scene shows: the same
    /// nodes, but for where they stand, how they are turned and scaled and where the lights aim.
    Moved,
    /// The stage is built anew: anything else of its nodes, its models or its ground changed.
    New,
}

/// What changing a stage's scene from `one` to `other` does to it.
fn build_change(one: &HeldContent, other: &HeldContent) -> Build {
    match (one, other) {
        (
            HeldContent::Scene {
                nodes: one_nodes,
                models: one_models,
                ground: one_ground,
                ..
            },
            HeldContent::Scene {
                nodes: other_nodes,
                models: other_models,
                ground: other_ground,
                ..
            },
        ) if one_models == other_models
            && one_ground == other_ground
            && one_nodes.len() == other_nodes.len()
            && one_nodes
                .iter()
                .zip(other_nodes)
                .all(|(one, other)| one.same_but_placed(other)) =>
        {
            if one_nodes == other_nodes {
                Build::Same
            } else {
                Build::Moved
            }
        }
        _ => Build::New,
    }
}

/// The colour a scene's camera clears to: its background, a name shaded for the theme, dark when `dark`, or
/// `behind`, the theme's faint background.
fn background(content: &HeldContent, behind: [u8; 3], dark: bool) -> Color {
    let given = match content {
        HeldContent::Scene {
            background: Some(background),
            ..
        } => symbios_canvas_protocol::Color::parse(background),
        _ => None,
    };
    let [red, green, blue] = given.map_or(behind, |color| shaded(color, dark));
    Color::srgb_u8(red, green, blue)
}

/// The red, green and blue of `color` for the theme, dark when `dark`: a name's shade, or `#rrggbb` as given.
pub(crate) fn shaded(color: symbios_canvas_protocol::Color, dark: bool) -> [u8; 3] {
    let [red, green, blue, _] = crate::styled::shade(color, dark).to_array();
    [red, green, blue]
}

/// The colour a scene names for a solid or its ground, shaded for the theme, or `otherwise`.
fn named_or(color: Option<&str>, dark: bool, otherwise: [u8; 3]) -> [u8; 3] {
    color
        .and_then(symbios_canvas_protocol::Color::parse)
        .map_or(otherwise, |color| shaded(color, dark))
}

/// Where a scene's camera is in an image of `pixels`, its numbers `camera` as the pass had them; none for a content
/// that is no scene.
pub fn pose_of(content: &HeldContent, camera: &CameraAt, pixels: [u32; 2]) -> Option<Pose> {
    let HeldContent::Scene { bounds, .. } = content else {
        return None;
    };
    let aspect = f64::from(pixels[0]) / f64::from(pixels[1].max(1));
    Some(scene::pose(camera, *bounds, aspect))
}

/// Places the camera `camera` where `pose` says, looking at its target, with its field of view and the planes it draws
/// within ([`picks::near_plane`], [`picks::far_plane`]).
fn place_camera(world: &mut World, camera: Entity, pose: &Pose) {
    if let Some(mut transform) = world.get_mut::<Transform>(camera) {
        *transform = picks::camera_transform(pose);
    }
    if let Some(mut projection) = world.get_mut::<Projection>(camera) {
        *projection = Projection::Perspective(PerspectiveProjection {
            fov: (pose.fov as f32).to_radians(),
            near: picks::near_plane(pose),
            far: picks::far_plane(pose),
            ..default()
        });
    }
}

/// A point of a scene, in the GPU's numbers.
fn point(at: [f64; 3]) -> Vec3 {
    picks::scene_point(at)
}

/// Lights the camera `camera` as `content` says: its ambient light, a factor of [`NEUTRAL_AMBIENT`], and its
/// tonemapping, Bevy's default with its dithering, or none and no dithering.
fn look(world: &mut World, camera: Entity, content: &HeldContent) {
    let HeldContent::Scene {
        ambient,
        tonemapping,
        ..
    } = content
    else {
        return;
    };
    let brightness = NEUTRAL_AMBIENT * ambient.unwrap_or(1.0) as f32;
    if let Some(mut light) = world.get_mut::<AmbientLight>(camera) {
        light.brightness = brightness;
    }
    // The flat look draws its colours exactly: no tone curve, and no dithering, which needs the tone pass Bevy skips
    // without one and warns of.
    let (mapping, dither) = if tonemapping.unwrap_or(true) {
        (Tonemapping::default(), DebandDither::Enabled)
    } else {
        (Tonemapping::None, DebandDither::Disabled)
    };
    if let Some(mut tonemapped) = world.get_mut::<Tonemapping>(camera) {
        *tonemapped = mapping;
    }
    // Inserted, not set: the window's camera has it from the core pipeline's plugin, a camera without it gets it.
    if let Ok(mut entity) = world.get_entity_mut(camera) {
        entity.insert(dither);
    }
}

/// The shadows of a stage's suns fitted to what its scene shows, seen from `pose`: one cascade, from where the
/// sphere round twice what it shows starts to where it ends, seen from the camera, so that a model of 10 cm and a
/// scene of 100 m both cast shadows of the same sharpness in their picture; and a depth bias of the same share of it,
/// as Bevy's default bias is for a scene of a few metres. Where no cascade fits ([`cascades`]), its suns cast no
/// shadow in this frame, and take them up again in the first frame one fits.
fn fit_shadows(world: &mut World, stage: &Stage, pose: &Pose) {
    let HeldContent::Scene { bounds, .. } = &*stage.content else {
        return;
    };
    let fitted = cascades(*bounds, pose);
    for sun in &stage.suns {
        if let Some((config, _)) = &fitted
            && let Some(mut held) = world.get_mut::<CascadeShadowConfig>(*sun)
        {
            *held = config.clone();
        }
        if let Some(mut light) = world.get_mut::<DirectionalLight>(*sun) {
            light.shadow_maps_enabled = fitted.is_some();
            if let Some((_, bias)) = &fitted {
                light.shadow_depth_bias = *bias;
            }
        }
    }
}

/// The cascade of a sun's shadows over what `bounds` hold, seen from `pose`, and its depth bias ([`fit_shadows`]),
/// reckoned in f64; none where its far end is no finite 32-bit float, or its near end, held to it, is not below it as
/// one: Bevy's builder asserts that the near end is below the far end, and a scene's bounds may pass f32's range.
fn cascades(bounds: Option<scene::Bounds>, pose: &Pose) -> Option<(CascadeShadowConfig, f32)> {
    let (centre, radius) = scene::sphere_of(bounds);
    let eye = pose.eye();
    let away = ((eye[0] - centre[0]).powi(2)
        + (eye[1] - centre[1]).powi(2)
        + (eye[2] - centre[2]).powi(2))
    .sqrt();
    let reach = SHADOW_REACH * radius.max(1e-3);
    let far_wide = away + reach;
    // Held below the far end, as a near end a number as far off as the far end would be the same number.
    let near_wide = (away - reach).max(far_wide * 1e-3).min(far_wide * 0.999);
    let (far, near) = (far_wide as f32, near_wide as f32);
    if !(far.is_finite() && near.is_finite() && near >= 0.0 && near < far) {
        return None;
    }
    let config = CascadeShadowConfigBuilder {
        num_cascades: 1,
        minimum_distance: near,
        maximum_distance: far,
        first_cascade_far_bound: far,
        overlap_proportion: 0.2,
    }
    .build();
    Some((config, far * SHADOW_BIAS))
}

/// The image a stage's camera renders into, of `pixels`, which egui samples and the GPU can copy out: the colours as
/// the window's are, in sRGB.
fn target_image([width, height]: [u32; 2]) -> Image {
    let mut image = Image::new_uninit(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage =
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::TEXTURE_BINDING;
    image
}

/// A new stage for the scene `content` of `key`, drawn by the context of `owner` at `pixels`, in the dark theme when
/// `dark`: its layer, its image registered with egui, its camera, idle until its models are there, lit and tonemapped
/// as the scene says, and its root with the scene's nodes, its lights or the neutral sun, and its ground.
fn new_stage(
    world: &mut World,
    views: &mut Views,
    owner: Weak<Mutex<Seen>>,
    key: ViewKey,
    content: Arc<HeldContent>,
    (pixels, dark): ([u32; 2], bool),
) -> Stage {
    let layer = views.take_layer();
    let image = world
        .resource_mut::<Assets<Image>>()
        .add(target_image(pixels));
    let texture = world
        .resource_mut::<EguiUserTextures>()
        .add_image(EguiTextureHandle::Weak(image.id()));
    let clear = Color::BLACK;
    // Not `RenderLayers::layer`, which holds layers below 64 only and panics past them: the window keeps up to
    // `KEPT_STAGES` stages, and each picture stages its own copies besides.
    let layers = RenderLayers::none().with(layer);
    let camera = world
        .spawn((
            Camera3d::default(),
            Camera {
                order: -1,
                clear_color: ClearColorConfig::Custom(clear),
                is_active: false,
                ..default()
            },
            RenderTarget::Image(ImageRenderTarget {
                handle: image.clone(),
                scale_factor: 1.0,
            }),
            layers.clone(),
            Msaa::Sample4,
            Projection::Perspective(PerspectiveProjection::default()),
            AmbientLight {
                brightness: NEUTRAL_AMBIENT,
                ..default()
            },
            Tonemapping::default(),
        ))
        .id();
    look(world, camera, &content);
    let root = world
        .spawn((
            Transform::default(),
            Visibility::default(),
            Propagate(layers),
        ))
        .id();
    let mut stage = Stage {
        owner,
        key,
        layer,
        root,
        camera,
        image,
        texture,
        content: Arc::clone(&content),
        nodes: Vec::new(),
        models: Vec::new(),
        suns: Vec::new(),
        ground: None,
        solids: Used::default(),
        dark,
        pixels,
        pose: None,
        clear,
        progress: Progress::new(),
        picking: None,
        anchors: (Vec::new(), Vec::new()),
        parents: Vec::new(),
        moves: None,
        playing: Vec::new(),
        grown: Vec::new(),
        drawn: Instant::now(),
        in_sight: true,
    };
    rebuild(world, &mut views.solids, &mut stage, &content);
    stage
}

/// The meshes and the materials of solids and grounds, each made once and shared by every stage that shows it: one
/// mesh for each shape and size, one material for each colour and surface. A stage keeps the handles of those it
/// spawned, and [`Views::prune_solids`] lets go of those no stage holds.
#[derive(Default)]
struct Solids {
    meshes: HashMap<MeshKey, Handle<Mesh>>,
    materials: HashMap<MaterialKey, Handle<StandardMaterial>>,
}

/// The meshes and materials of [`Solids`] one stage holds.
#[derive(Default)]
struct Used {
    meshes: HashSet<MeshKey>,
    materials: HashSet<MaterialKey>,
}

/// A solid's mesh, by its shape and its size in the GPU's numbers, their bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum MeshKey {
    /// A box of its sides.
    Box([u32; 3]),
    /// A sphere of its radius.
    Sphere(u32),
    /// A cylinder of its radius and height.
    Cylinder([u32; 2]),
    /// A cone of its radius and height.
    Cone([u32; 2]),
    /// A plane of its width and depth.
    Plane([u32; 2]),
    /// A disc of radius 1 facing up: the ground's, scaled to its radius.
    Disc,
}

/// The bits of `numbers`, as the GPU holds them.
fn bits<const N: usize>(numbers: [f64; N]) -> [u32; N] {
    numbers.map(|number| (number as f32).to_bits())
}

impl MeshKey {
    /// The mesh it names, made anew.
    fn mesh(self) -> Mesh {
        let at = f32::from_bits;
        match self {
            Self::Box([w, h, d]) => Cuboid::new(at(w), at(h), at(d)).into(),
            Self::Sphere(radius) => Sphere::new(at(radius))
                .mesh()
                .uv(ROUND_SEGMENTS, ROUND_SEGMENTS / 2),
            Self::Cylinder([radius, height]) => Cylinder::new(at(radius), at(height))
                .mesh()
                .resolution(ROUND_SEGMENTS)
                .build(),
            Self::Cone([radius, height]) => Cone {
                radius: at(radius),
                height: at(height),
            }
            .mesh()
            .resolution(ROUND_SEGMENTS)
            .build(),
            Self::Plane([width, depth]) => {
                Plane3d::default().mesh().size(at(width), at(depth)).build()
            }
            Self::Disc => Circle::new(1.0)
                .mesh()
                .resolution(4 * ROUND_SEGMENTS)
                .build()
                .rotated_by(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)),
        }
    }
}

/// A material, by its colour in sRGB, its roughness and metalness in the GPU's numbers, their bits, and whether it is
/// unlit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialKey {
    color: [u8; 3],
    roughness: u32,
    metallic: u32,
    unlit: bool,
}

impl MaterialKey {
    /// The material it names, made anew.
    fn material(self) -> StandardMaterial {
        let [red, green, blue] = self.color;
        StandardMaterial {
            base_color: Color::srgb_u8(red, green, blue),
            perceptual_roughness: f32::from_bits(self.roughness),
            metallic: f32::from_bits(self.metallic),
            unlit: self.unlit,
            ..default()
        }
    }
}

impl Solids {
    /// The mesh of `key`, made when no stage holds it, noted as one `used` holds.
    fn mesh(&mut self, world: &mut World, key: MeshKey, used: &mut Used) -> Handle<Mesh> {
        used.meshes.insert(key);
        self.meshes
            .entry(key)
            .or_insert_with(|| world.resource_mut::<Assets<Mesh>>().add(key.mesh()))
            .clone()
    }

    /// The material of `key`, made when no stage holds it, noted as one `used` holds.
    fn material(
        &mut self,
        world: &mut World,
        key: MaterialKey,
        used: &mut Used,
    ) -> Handle<StandardMaterial> {
        used.materials.insert(key);
        self.materials
            .entry(key)
            .or_insert_with(|| {
                world
                    .resource_mut::<Assets<StandardMaterial>>()
                    .add(key.material())
            })
            .clone()
    }
}

impl Views {
    /// Lets go of the meshes and materials no stage holds, which then go with the last of their entities.
    fn prune_solids(&mut self) {
        let Self { stages, solids, .. } = self;
        solids
            .meshes
            .retain(|key, _| stages.iter().any(|stage| stage.solids.meshes.contains(key)));
        solids.materials.retain(|key, _| {
            stages
                .iter()
                .any(|stage| stage.solids.materials.contains(key))
        });
    }
}

/// What the board moves of a scene's nodes in a pass (canvas #56): each node as it stands, in the order
/// [`scene::walk_nodes`] visits them, groups before what they hold.
#[derive(Debug, Clone, PartialEq)]
pub struct Moves(pub Vec<NodeMove>);

/// One node of a scene as the board moves it in a pass ([`Moves`]): its fields' numbers, each name of the board's
/// state read, and each property a track moves as the track gives it at its clock's position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeMove {
    /// Where it stands in its parent.
    pub at: [f64; 3],
    /// Its turn, as degrees about x, y and z.
    pub turn: [f64; 3],
    /// Its scale along x, y and z.
    pub scale: [f64; 3],
    /// A light's strength, a factor of the neutral light of its kind; 1 for any other node.
    pub strength: f64,
    /// A light's colour in sRGB, as a track gives it; none for the node's own.
    pub color: Option<[u8; 3]>,
    /// The time of a model's animation, in seconds: its clock's position in beats; none for a node that plays none.
    pub seconds: Option<f64>,
    /// The numbers the names of a grown node's or a texture's fields hold (M6), in the order of
    /// [`SceneNode::grown_names`], none for a name that holds none, which reads as the field's default.
    pub values: [Option<f64>; MAX_NODE_NAMES],
}

impl NodeMove {
    /// The node as the scene puts it: each name of the board's state counted as 0, or 1 for a scale or a strength.
    pub fn rest(node: &SceneNode) -> Self {
        Self {
            at: node.place(),
            turn: node.turn_degrees(),
            scale: node.scale_factors(),
            strength: node.strength_with(&|_| None),
            color: None,
            seconds: None,
            values: [None; MAX_NODE_NAMES],
        }
    }
}

/// Where the space of the parent of `node`, one of `nodes`, stands in the scene, the nodes standing as `moves` says,
/// or as the scene puts them where it gives none (canvas #56): what a drag of the node carries its moves into. None
/// for a node not among them.
pub fn parent_frame(
    nodes: &[SceneNode],
    moves: Option<&Moves>,
    node: &SceneNode,
) -> Option<Affine3A> {
    fn walk(
        nodes: &[SceneNode],
        moves: Option<&Moves>,
        sought: &SceneNode,
        (parent, index): (Affine3A, &mut usize),
    ) -> Option<Affine3A> {
        for node in nodes {
            let place = *index;
            *index += 1;
            if std::ptr::eq(node, sought) {
                return Some(parent);
            }
            let moved = moves
                .and_then(|moves| moves.0.get(place).copied())
                .unwrap_or_else(|| NodeMove::rest(node));
            let frame = parent * node_transform_at(node, &moved).compute_affine();
            if let Some(found) = walk(node.held(), moves, sought, (frame, index)) {
                return Some(found);
            }
        }
        None
    }
    walk(nodes, moves, node, (Affine3A::IDENTITY, &mut 0))
}

/// Where a node puts what it shows, inside its parent, as the scene was put ([`node_transform_at`]).
fn node_transform(node: &SceneNode) -> Transform {
    node_transform_at(node, &NodeMove::rest(node))
}

/// Where a node puts what it shows, inside its parent, standing as `moved` says (canvas #56): its `move`, `turn` and
/// `scale`; a light that aims turned to shine from where it stands toward its `aim`, a sun that does not toward where
/// the neutral sun shines from, and a spot light that does not straight down, each turned by its `turn`, as a light
/// shines along its own -z.
fn node_transform_at(node: &SceneNode, moved: &NodeMove) -> Transform {
    let at = moved.at;
    let [x, y, z, w] = scene::turn_quaternion(moved.turn);
    let [sx, sy, sz] = moved.scale;
    let turn = Quat::from_xyzw(x as f32, y as f32, z as f32, w as f32);
    let shines = match (&node.geometry, &node.aim) {
        (NodeGeometry::Light(_), Some(aim)) => Some((point(*aim) - point(at), Quat::IDENTITY)),
        (NodeGeometry::Light(LightKind::Sun), None) => Some((
            -point(scene::from_angles(scene::SUN_YAW, scene::SUN_ELEVATION)),
            turn,
        )),
        (NodeGeometry::Light(LightKind::Spot), None) => Some((Vec3::NEG_Y, turn)),
        _ => None,
    };
    let rotation = match shines {
        Some((toward, turn)) => turn * Transform::IDENTITY.looking_to(toward, Vec3::Y).rotation,
        None => turn,
    };
    Transform {
        translation: point(at),
        rotation,
        scale: Vec3::new(sx as f32, sy as f32, sz as f32),
    }
}

/// Builds the stage's root anew for `content`: what it held goes, and each node is spawned under its group or the
/// root, models as instances of their scenes, solids of the meshes and materials `solids` shares, lights as the
/// scene says or the neutral sun when it holds none; and the ground. The models load as the asset server loads them,
/// each once however many stages show it.
fn rebuild(world: &mut World, solids: &mut Solids, stage: &mut Stage, content: &HeldContent) {
    world.entity_mut(stage.root).despawn_children();
    stage.progress.rebuilt();
    stage.picking = None;
    stage.anchors = (Vec::new(), Vec::new());
    stage.parents.clear();
    stage.moves = None;
    stage.playing.clear();
    stage.grown.clear();
    stage.progress.grown_failed = None;
    stage.nodes.clear();
    stage.models.clear();
    stage.suns.clear();
    stage.ground = None;
    stage.solids = Used::default();
    let HeldContent::Scene {
        nodes,
        models,
        ground,
        bounds,
        ..
    } = content
    else {
        return;
    };
    let root = stage.root;
    let mut builder = Builder {
        server: world.resource::<AssetServer>().clone(),
        solids,
        stage,
        models,
    };
    builder.spawn(world, nodes, (root, None));
    if Scene::neutral_sun(nodes, models) {
        let sun = world
            .spawn((
                DirectionalLight {
                    illuminance: NEUTRAL_SUN_LUX,
                    shadow_maps_enabled: true,
                    ..default()
                },
                Transform::IDENTITY.looking_to(
                    -point(scene::from_angles(scene::SUN_YAW, scene::SUN_ELEVATION)),
                    Vec3::Y,
                ),
                ChildOf(root),
            ))
            .id();
        builder.stage.suns.push(sun);
    }
    if let Some((centre, radius)) = scene::ground_disc(ground.as_deref(), *bounds) {
        let color = match ground.as_deref() {
            Some(Ground::Disc(disc)) => disc.color.as_deref(),
            _ => None,
        };
        let mesh = builder
            .solids
            .mesh(world, MeshKey::Disc, &mut builder.stage.solids);
        let material = builder.solids.material(
            world,
            MaterialKey {
                color: named_or(color, builder.stage.dark, QUIET_GROUND),
                roughness: 1_f32.to_bits(),
                metallic: 0_f32.to_bits(),
                unlit: false,
            },
            &mut builder.stage.solids,
        );
        let ground = world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                NotShadowCaster,
                ground_transform(centre, radius, ground_sink(*bounds, centre[1])),
                Sunk(ground_sink(*bounds, centre[1])),
                ChildOf(root),
            ))
            .id();
        builder.stage.ground = Some(ground);
    }
}

/// Where the ground's disc of radius 1 lies, to be one of `radius` round `centre`, drawn `sink` metres under it
/// ([`GROUND_SINK`]).
fn ground_transform(centre: [f64; 3], radius: f64, sink: f32) -> Transform {
    Transform::from_translation(point(centre) - Vec3::Y * sink)
        .with_scale(Vec3::splat(radius as f32))
}

/// What spawns a stage's nodes: the asset server its models load from, the meshes and materials its solids share, the
/// stage, and the facts of its models by their hashes.
struct Builder<'a> {
    server: AssetServer,
    solids: &'a mut Solids,
    stage: &'a mut Stage,
    models: &'a BTreeMap<String, ModelFacts>,
}

impl Builder<'_> {
    /// Spawns `nodes` under `parent`, the entity of the node at `of` in the stage's order or the root, each with what
    /// it holds, noting each node's entity and its parent's place in the stage's order.
    fn spawn(
        &mut self,
        world: &mut World,
        nodes: &[SceneNode],
        (parent, of): (Entity, Option<usize>),
    ) {
        for node in nodes {
            let placed = (node_transform(node), ChildOf(parent));
            let entity = match &node.geometry {
                NodeGeometry::Model(hash) => {
                    let Some(facts) = self.models.get(hash.as_str()) else {
                        // No scene the canvas holds names a model without its facts; a group stands in its place,
                        // so the nodes keep their order.
                        let entity = world.spawn((placed, Visibility::default())).id();
                        name_node(world, entity, node);
                        self.stage.nodes.push(entity);
                        self.stage.parents.push(of);
                        continue;
                    };
                    // The instance of its scene stands in its place, and gets the scene once the file is there
                    // ([`show_models`]).
                    let instance = world.spawn((placed, Visibility::default())).id();
                    let clip = node.animation.as_ref().and_then(|animation| {
                        facts
                            .animation_names
                            .iter()
                            .position(|name| *name == animation.name)
                    });
                    self.stage.models.push(Model {
                        file: load_model(&self.server, hash.as_str(), facts),
                        scene: usize::try_from(facts.scene).unwrap_or(0),
                        shown: None,
                        instance,
                        node: self.stage.nodes.len(),
                        lights: node.model_lights(),
                        clip,
                    });
                    instance
                }
                NodeGeometry::Group(_) => world.spawn((placed, Visibility::default())).id(),
                NodeGeometry::Light(kind) => self.light(world, node, *kind, placed),
                NodeGeometry::Box(sides) => {
                    self.solid(world, node, MeshKey::Box(bits(*sides)), placed)
                }
                NodeGeometry::Sphere(radius) => {
                    self.solid(world, node, MeshKey::Sphere(bits([*radius])[0]), placed)
                }
                NodeGeometry::Cylinder(two) => {
                    self.solid(world, node, MeshKey::Cylinder(bits(*two)), placed)
                }
                NodeGeometry::Cone(two) => {
                    self.solid(world, node, MeshKey::Cone(bits(*two)), placed)
                }
                NodeGeometry::Plane(two) => {
                    self.solid(world, node, MeshKey::Plane(bits(*two)), placed)
                }
                // What it grows hangs under it, once it has grown ([`GrownNode::step`]).
                NodeGeometry::Avatar(_)
                | NodeGeometry::Plant(_)
                | NodeGeometry::Building(_)
                | NodeGeometry::Terrain(_) => world.spawn((placed, Visibility::default())).id(),
            };
            name_node(world, entity, node);
            self.stage.nodes.push(entity);
            self.stage.parents.push(of);
            let index = self.stage.nodes.len() - 1;
            if grown::grows(node) {
                self.stage.grown.push(GrownNode::new(index, entity));
            }
            self.spawn(world, node.held(), (entity, Some(index)));
        }
    }

    /// Spawns the solid `node`, of the mesh `key`, placed: its colour shaded for the theme, its roughness and its
    /// metalness, lit or not, of the material of those that `solids` shares.
    fn solid(
        &mut self,
        world: &mut World,
        node: &SceneNode,
        key: MeshKey,
        placed: (Transform, ChildOf),
    ) -> Entity {
        let mesh = self.solids.mesh(world, key, &mut self.stage.solids);
        let material = self.solids.material(
            world,
            MaterialKey {
                color: named_or(node.color.as_deref(), self.stage.dark, SOLID_COLOR),
                roughness: (node.roughness.unwrap_or(SOLID_ROUGHNESS) as f32).to_bits(),
                metallic: (node.metallic.unwrap_or(0.0) as f32).to_bits(),
                unlit: node.unlit.unwrap_or(false),
            },
            &mut self.stage.solids,
        );
        world
            .spawn((Mesh3d(mesh), MeshMaterial3d(material), placed))
            .id()
    }

    /// Spawns the light `node`, of `kind`, placed: its colour, a name's light shade whatever the theme, as a light's
    /// colour is its light; its strength, a factor of the neutral light of its kind; its reach, its cone and its
    /// shadows. A sun that casts shadows is noted, for its cascades.
    fn light(
        &mut self,
        world: &mut World,
        node: &SceneNode,
        kind: LightKind,
        placed: (Transform, ChildOf),
    ) -> Entity {
        let [red, green, blue] = named_or(node.color.as_deref(), true, [255, 255, 255]);
        let color = Color::srgb_u8(red, green, blue);
        let strength = node.strength_with(&|_| None) as f32;
        let range = node.range.unwrap_or(scene::LAMP_RANGE) as f32;
        let shadows = node.casts_shadows();
        match kind {
            LightKind::Sun => {
                let sun = world
                    .spawn((
                        DirectionalLight {
                            color,
                            illuminance: NEUTRAL_SUN_LUX * strength,
                            shadow_maps_enabled: shadows,
                            ..default()
                        },
                        placed,
                    ))
                    .id();
                if shadows {
                    self.stage.suns.push(sun);
                }
                sun
            }
            LightKind::Point => world
                .spawn((
                    PointLight {
                        color,
                        intensity: NEUTRAL_LAMP_LUMENS * strength,
                        range,
                        shadow_maps_enabled: shadows,
                        ..default()
                    },
                    placed,
                ))
                .id(),
            LightKind::Spot => {
                let outer = (node.angle.unwrap_or(scene::SPOT_ANGLE) as f32).to_radians();
                world
                    .spawn((
                        SpotLight {
                            color,
                            intensity: NEUTRAL_LAMP_LUMENS * strength,
                            range,
                            shadow_maps_enabled: shadows,
                            outer_angle: outer,
                            inner_angle: outer * SPOT_SOFT,
                            ..default()
                        },
                        placed,
                    ))
                    .id()
            }
        }
    }
}

/// Moves each node's entity of the stage where `content` now puts it, and its ground under what it now shows: the
/// same nodes but for where they stand, how they are turned and scaled and where the lights aim ([`Build::Moved`]),
/// so that nothing loads again.
fn place_nodes(world: &mut World, stage: &Stage, content: &HeldContent) {
    let HeldContent::Scene {
        nodes,
        ground,
        bounds,
        ..
    } = content
    else {
        return;
    };
    let mut entities = stage.nodes.iter();
    scene::walk_nodes(nodes, &mut |node| {
        if let Some(entity) = entities.next()
            && let Some(mut transform) = world.get_mut::<Transform>(*entity)
        {
            *transform = node_transform(node);
        }
    });
    if let Some(entity) = stage.ground
        && let Some((centre, radius)) = scene::ground_disc(ground.as_deref(), *bounds)
        && let Ok(mut ground) = world.get_entity_mut(entity)
    {
        let sink = ground_sink(*bounds, centre[1]);
        ground.insert((ground_transform(centre, radius, sink), Sunk(sink)));
    }
}

/// The file of the model under `hash`, as the asset server loads it from the store, whole: its scenes, of which a node
/// shows the one its facts name, and its animations' clips are parts of the one load, so that the file is read once,
/// however many of its parts a stage takes, and a clip is there when the scene is (canvas #56). A part asked for by
/// its label would be a load of its own, which reads the file again (bevy_asset 0.20.1, `server/mod.rs`,
/// `load_internal`, which loads a labelled asset's file anew). Without the model's own cameras, which would render
/// into the window; with its own lights, which stay on the instances whose node loads them and go from the others
/// before their camera renders ([`model_lights`]), as one asset of a model serves every node that shows it; its meshes
/// and materials kept in the render world alone.
fn load_model(server: &AssetServer, hash: &str, facts: &ModelFacts) -> Handle<Gltf> {
    server
        .load_builder()
        .with_settings(gltf_settings)
        .load(model_path(hash, facts))
}

/// The path the asset server loads the model under `hash` from: `store://<hash>.glb` or `.gltf`.
fn model_path(hash: &str, facts: &ModelFacts) -> String {
    format!("{STORE_SOURCE}://{hash}.{}", facts.format.extension())
}

/// How the canvas loads every model's file ([`load_model`]), the same for every stage, so that the asset server serves
/// each from the one load.
fn gltf_settings(settings: &mut GltfLoaderSettings) {
    settings.load_cameras = false;
    settings.load_lights = true;
    settings.load_meshes = RenderAssetUsages::RENDER_WORLD;
    settings.load_materials = RenderAssetUsages::RENDER_WORLD;
}

/// Takes a stage a frame further, the `frame`th, `note` what the render world said last: its models' loading, and
/// whether its camera renders in the frame ([`Progress::step`]).
fn advance(
    world: &mut World,
    stage: &mut Stage,
    (frame, note): (u32, Note),
    copies: &mut HashMap<AssetId<Mesh>, Arc<PickMesh>>,
) {
    let loading = stage.progress.loading == Loading::Models;
    if loading {
        show_models(world, stage);
    }
    // Its grown nodes, what came of their jobs spawned and new ones started (M6): a node's first growth counts as a
    // model's load.
    let stepped = match &*stage.content {
        HeldContent::Scene { nodes, .. } if !stage.grown.is_empty() => {
            let mut walked = Vec::new();
            scene::walk_nodes(nodes, &mut |node| walked.push(node));
            GrownNode::step(
                world,
                &mut stage.grown,
                &walked,
                stage.moves.as_deref(),
                stage.dark,
            )
        }
        _ => grown::Stepped::default(),
    };
    stage.progress.growing = stepped.growing;
    stage.progress.grown_failed = stepped.failed;
    let loaded = loading.then(|| {
        if stepped.first {
            Loading::Models
        } else {
            models_loading(world, stage)
        }
    });
    if stepped.came && matches!(stage.progress.loading, Loading::Rendered(_)) {
        // A node grew anew in this frame: the camera renders it, and the picking is found again from what it holds,
        // its meshes in the main world still.
        let (picking, anchors) = picking_of(world, stage, copies);
        stage.picking = Some(Arc::new(picking));
        stage.anchors = anchors;
        stage.progress.changed();
    }
    if loaded == Some(Loading::Rendered(0)) {
        // The models came in this frame, and the camera renders them first in it: their lights as their nodes say,
        // what a click on the view can hit, at rest, and the animations they play, at their clocks' positions.
        model_lights(world, stage);
        let (picking, anchors) = picking_of(world, stage, copies);
        stage.picking = Some(Arc::new(picking));
        stage.anchors = anchors;
        start_animations(world, stage);
        seek(world, stage);
    } else if stage
        .playing
        .iter()
        .any(|playing| playing.seconds.is_none())
    {
        // An animation whose clip's length is not known yet is sought again in each frame, its stage settling and
        // so busy meanwhile, as a snapshot waits for it ([`seek`]).
        let sought = seek(world, stage);
        if sought
            || stage
                .playing
                .iter()
                .any(|playing| playing.seconds.is_none())
        {
            stage.progress.changed();
        }
    }
    let renders = stage.progress.step(loaded, frame, note);
    if let Some(mut camera) = world.get_mut::<Camera>(stage.camera)
        && camera.is_active != renders
    {
        camera.is_active = renders;
    }
}

/// The models' own lights of a stage whose instances have all spawned, each instance's as its node says: kept where
/// they load, each casting shadows as the node asks, the suns that cast them fitted to the scene as the scene's own
/// suns are ([`fit_shadows`]); and gone from every other instance. They are on the stage's layer, as its meshes are,
/// handed down to them as they spawned; their colours, intensities and ranges as Bevy's loader converts the file's.
fn model_lights(world: &mut World, stage: &mut Stage) {
    let mut lights = Vec::new();
    for Model {
        instance,
        lights: loads,
        ..
    } in &stage.models
    {
        let mut held = vec![*instance];
        while let Some(entity) = held.pop() {
            if let Some(children) = world.get::<Children>(entity) {
                held.extend(children.iter());
            }
            let light = world.get::<DirectionalLight>(entity).is_some()
                || world.get::<PointLight>(entity).is_some()
                || world.get::<SpotLight>(entity).is_some();
            if light {
                lights.push((entity, *loads));
            }
        }
    }
    let suns = stage.suns.len();
    for (entity, loads) in lights {
        let Some(shadows) = loads else {
            world.entity_mut(entity).despawn();
            continue;
        };
        if let Some(mut sun) = world.get_mut::<DirectionalLight>(entity) {
            sun.shadow_maps_enabled = shadows;
            if shadows {
                stage.suns.push(entity);
            }
        } else if let Some(mut lamp) = world.get_mut::<PointLight>(entity) {
            lamp.shadow_maps_enabled = shadows;
        } else if let Some(mut lamp) = world.get_mut::<SpotLight>(entity) {
            lamp.shadow_maps_enabled = shadows;
        }
    }
    if stage.suns.len() > suns
        && let Some(pose) = stage.pose
    {
        fit_shadows(world, stage, &pose);
    }
}

/// A stage of the window out of sight waits as it is: its camera renders nothing, and its settling and its models'
/// loading go on only once the window draws it again.
fn rest(world: &mut World, stage: &Stage) {
    if let Some(mut camera) = world.get_mut::<Camera>(stage.camera)
        && camera.is_active
    {
        camera.is_active = false;
    }
}

/// Gives each model instance of the stage whose file came its scene, the one its node shows, to spawn.
fn show_models(world: &mut World, stage: &mut Stage) {
    for model in &mut stage.models {
        if model.shown.is_some() {
            continue;
        }
        let Some(scene) = world
            .get_resource::<Assets<Gltf>>()
            .and_then(|files| files.get(&model.file))
            .and_then(|gltf| gltf.scenes.get(model.scene))
            .cloned()
        else {
            continue;
        };
        world
            .entity_mut(model.instance)
            .insert(WorldAssetRoot(scene.clone()));
        model.shown = Some(scene);
    }
}

/// How far a stage's models have come: failed when one failed to load, or what it needs did, or its file has no scene
/// of the place its facts give; there when each file is loaded, its scene with all it needs, the clip of the animation
/// its node plays with it, and its instance has spawned. A stage of no model has them all at once.
///
/// What a model needs fails apart from the model: an image the glTF names as a file of the store (`<hash>.png`) is an
/// asset of its own, which the model's materials depend on, and which the put checks only by its header. When it does
/// not decode, the asset server marks the model's recursive dependency state failed and leaves its own load state
/// loaded (bevy_asset 0.20.1, `server/info.rs`, `process_asset_fail`), so the model is never loaded with all it needs:
/// without the second check its view would wait for good, keeping the window drawing and every snapshot waiting.
fn models_loading(world: &World, stage: &Stage) -> Loading {
    let server = world.resource::<AssetServer>();
    for model in &stage.models {
        let handles = [
            Some(model.file.id().untyped()),
            model.shown.as_ref().map(|shown| shown.id().untyped()),
        ];
        for handle in handles.into_iter().flatten() {
            if let LoadState::Failed(error) = server.load_state(handle) {
                return failed(&stage.key, &error);
            }
            if let RecursiveDependencyLoadState::Failed(error) =
                server.recursive_dependency_load_state(handle)
            {
                return failed(&stage.key, &error);
            }
        }
        if let Some(gltf) = world
            .get_resource::<Assets<Gltf>>()
            .and_then(|files| files.get(&model.file))
        {
            if gltf.scenes.get(model.scene).is_none() {
                return Loading::Failed(format!(
                    "the model's file has {} scenes, and its facts name scene {}",
                    gltf.scenes.len(),
                    model.scene
                ));
            }
            if let Some(clip) = model.clip
                && gltf.animations.get(clip).is_none()
            {
                return Loading::Failed(format!(
                    "the model's file has {} animations, and its facts name animation {clip}",
                    gltf.animations.len()
                ));
            }
        }
    }
    for model in &stage.models {
        let Some(shown) = &model.shown else {
            return Loading::Models;
        };
        let spawned = world
            .get_resource::<WorldInstanceSpawner>()
            .zip(world.get::<WorldInstance>(model.instance))
            .is_some_and(|(spawner, spawned)| spawner.instance_is_ready(**spawned));
        let clip = model.clip.is_none()
            || model.clip(world).is_some_and(|clip| {
                world
                    .get_resource::<Assets<AnimationClip>>()
                    .is_some_and(|clips| clips.contains(&clip))
            });
        if !server.is_loaded_with_dependencies(shown) || !spawned || !clip {
            return Loading::Models;
        }
    }
    Loading::Rendered(0)
}

/// A model of the view `key` failed to load with `error`: the view says in the canvas's own words which of the
/// model's files failed ([`failed_words`]), and that the log says why; the log has the same words and the whole
/// error, with the board and the item, once each time the view's stage is built, as a stage stops asking how its
/// models load once one has failed ([`advance`]), and a stage built again, as a new document or another theme builds
/// one, asks again.
fn failed(key: &ViewKey, error: &AssetLoadError) -> Loading {
    let words = failed_words(error);
    warn!(
        "board {}/{}, item {}: {words}: {error}",
        key.session, key.board, key.item
    );
    Loading::Failed(format!("{words}; the canvas's log says why"))
}

/// What a view says of a model that failed to load with `error`: which of the model's files failed, read from the
/// store name of the asset that failed ([`ModelFile::read`]), the model's own file, one of its images or one of its
/// buffers, and whether the store lacks it or it does not load. An image the glTF names as a file of the store is an
/// asset of its own, which the put checked by its header alone, so it is the file that fails most. Bevy's own words
/// name the file by its store name, the loader by its type, and end in the decoder's error, a debug dump among them:
/// they are the log's ([`failed`]).
fn failed_words(error: &AssetLoadError) -> String {
    let (path, missing) = match error {
        AssetLoadError::AssetLoaderError(failed) => (failed.path().path(), false),
        AssetLoadError::AssetReaderError(AssetReaderError::NotFound(path)) => {
            (path.as_path(), true)
        }
        _ => return "the model does not load".to_owned(),
    };
    let used = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(ModelFile::read)
        .map(|(_, used)| used);
    let file = match used {
        Some(ModelFile::Image(ImageFormat::Png)) => "one of the model's images, a PNG,",
        Some(ModelFile::Image(ImageFormat::Jpeg)) => "one of the model's images, a JPEG,",
        Some(ModelFile::Buffer) => "one of the model's buffers",
        None => "the model's file",
    };
    match (missing, used) {
        (true, _) => format!("{file} is not in the canvas's store"),
        (false, Some(ModelFile::Image(_))) => format!("{file} does not decode"),
        (false, _) => format!("{file} does not load"),
    }
}

/// The id of a scene's node, on the entity a stage spawns for it when the node gives one: what a click on the view
/// names as the innermost node round the surface it hit ([`picking_of`]).
#[derive(Component, Debug, Clone, PartialEq)]
pub struct NodeId(pub Id);

/// Puts the id `node` gives, if any, on its entity `entity`.
fn name_node(world: &mut World, entity: Entity, node: &SceneNode) {
    if let Some(id) = &node.id {
        world.entity_mut(entity).insert(NodeId(id.clone()));
    }
}

/// Copies the positions and indices of each mesh that comes, in the frame it comes, when the render world would take
/// its data whole, as it takes a model's ([`load_model`]); and lets go of the copy of each mesh that goes. The render
/// world takes a mesh's data as it extracts the mesh, at the end of the frame whose `AssetEvent::Added` it reads
/// (bevy_render 0.20.1, `render_asset.rs`, `extract_render_asset`, which calls `Mesh::take_gpu_data` for a mesh whose
/// usage is `RENDER_WORLD` alone); the event is written in `PostUpdate`, in `AssetEventSystems` (bevy_asset 0.20.1,
/// `lib.rs`), which this runs after, so the data is still there. A mesh kept in the main world as well, as the
/// canvas's own solids are, is copied as a stage first picks it ([`copy_of`]).
pub fn copy_meshes(
    mut events: MessageReader<AssetEvent<Mesh>>,
    meshes: Res<Assets<Mesh>>,
    mut views: ResMut<Views>,
) {
    for event in events.read() {
        match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                if let Some(mesh) = meshes
                    .get(*id)
                    .filter(|mesh| mesh.asset_usage == RenderAssetUsages::RENDER_WORLD)
                    && let Some(copy) = PickMesh::shared(mesh)
                {
                    views.copies.insert(*id, copy);
                }
            }
            AssetEvent::Removed { id } | AssetEvent::Unused { id } => {
                views.copies.remove(id);
            }
            AssetEvent::LoadedWithDependencies { .. } => {}
        }
    }
}

/// The copy of the mesh `id` a stage picks on: the one [`copy_meshes`] took, or one made now from the mesh while the
/// main world holds its data, and kept; none for a mesh that has neither, or no surface.
fn copy_of(
    world: &World,
    copies: &mut HashMap<AssetId<Mesh>, Arc<PickMesh>>,
    id: AssetId<Mesh>,
) -> Option<Arc<PickMesh>> {
    if let Some(copy) = copies.get(&id) {
        return Some(Arc::clone(copy));
    }
    let copy = PickMesh::shared(world.get_resource::<Assets<Mesh>>()?.get(id)?)?;
    copies.insert(id, Arc::clone(&copy));
    Some(copy)
}

/// What a click on the stage's view can hit, from what it holds now: each mesh entity under its root, in the scene's
/// space as the entities' transforms place it, each with the innermost node with an id round it, found from the root
/// down as each node's entity carries its id ([`NodeId`]); the ground's without one, as it stands under the root. Each
/// is hit from the sides the view draws: the canvas's own solids and ground from the front, as their back faces are
/// culled; a model's meshes as their materials cull ([`Sides::drawn`]), glTF's default single-sided material from the
/// front, a double-sided one from both, and one whose material is no `StandardMaterial` from both, as one the canvas
/// cannot read is not known to hide anything.
/// Transforms are composed here, not read from `GlobalTransform`, which Bevy propagates after [`sync`]. With it come
/// where each surface stands under the innermost node of the stage round it, and the node of each of the picking's
/// nodes, by their places in the stage's order, so that the picking is placed anew as the nodes move ([`repick`]).
fn picking_of(
    world: &World,
    stage: &Stage,
    copies: &mut HashMap<AssetId<Mesh>, Arc<PickMesh>>,
) -> (Picking, (Vec<Anchor>, Vec<usize>)) {
    let places: HashMap<Entity, usize> = stage
        .nodes
        .iter()
        .enumerate()
        .map(|(index, entity)| (*entity, index))
        .collect();
    let mut picking = Picking::default();
    let (mut anchors, mut node_anchors) = (Vec::new(), Vec::new());
    // Each entity, with where its parent stands in the scene, the picking's node round it, and the stage's node
    // round it with where its parent stands in that node.
    type Walked = (Entity, Affine3A, Option<usize>, (Option<usize>, Affine3A));
    let mut held: Vec<Walked> = vec![(
        stage.root,
        Affine3A::IDENTITY,
        None,
        (None, Affine3A::IDENTITY),
    )];
    while let Some((entity, parent, node, (under, below))) = held.pop() {
        let local = if entity == stage.root {
            Affine3A::IDENTITY
        } else {
            world
                .get::<Transform>(entity)
                .map_or(Affine3A::IDENTITY, Transform::compute_affine)
        };
        let to_scene = parent * local;
        let (under, below) = match places.get(&entity) {
            Some(place) => (Some(*place), Affine3A::IDENTITY),
            None => (under, below * local),
        };
        let node = match world.get::<NodeId>(entity) {
            Some(NodeId(id)) => {
                picking.nodes.push((id.clone(), to_scene));
                node_anchors.push(under.unwrap_or_default());
                Some(picking.nodes.len() - 1)
            }
            None => node,
        };
        if let Some(mesh) = world.get::<Mesh3d>(entity)
            && let Some(copy) = copy_of(world, copies, mesh.0.id())
        {
            let own = stage.ground == Some(entity) || places.contains_key(&entity);
            let cull = if own {
                None
            } else {
                world
                    .get::<MeshMaterial3d<StandardMaterial>>(entity)
                    .and_then(|material| {
                        world
                            .get_resource::<Assets<StandardMaterial>>()?
                            .get(&material.0)
                    })
                    .and_then(|material| material.cull_mode)
            };
            let anchor = Anchor {
                under,
                below,
                own,
                cull,
            };
            if stage.ground == Some(entity) {
                let sink = world.get::<Sunk>(entity).map_or(0.0, |Sunk(sink)| *sink);
                picking.ground = Some((picking.surfaces.len(), sink));
            }
            picking.surfaces.push(Surface {
                mesh: copy,
                to_scene,
                node,
                mesh_name: world.get::<GltfMeshName>(entity).map(|name| name.0.clone()),
                sides: anchor.sides(&to_scene),
            });
            anchors.push(anchor);
        }
        if let Some(children) = world.get::<Children>(entity) {
            held.extend(
                children
                    .iter()
                    .map(|child| (child, to_scene, node, (under, below))),
            );
        }
    }
    (picking, (anchors, node_anchors))
}

/// Where a surface of a stage's picking stands under the innermost node of the stage round it (canvas #56): the
/// node's place in the stage's order, none for a surface under the root, as the ground is; where the surface stands in
/// that node's space, its model's parts at rest; whether it is the canvas's own, a solid or the ground, hit from the
/// front; and how its material culls, for a model's.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    under: Option<usize>,
    below: Affine3A,
    own: bool,
    cull: Option<bevy::render::render_resource::Face>,
}

impl Anchor {
    /// The sides a ray hits of its surface placed by `to_scene` ([`Sides::drawn`]).
    fn sides(&self, to_scene: &Affine3A) -> Sides {
        if self.own {
            Sides::Front
        } else {
            Sides::drawn(self.cull, to_scene)
        }
    }
}

/// The stage's picking placed anew where its nodes' entities stand now (canvas #56): each surface's and each node's
/// place in the scene composed from the transforms of the stage's nodes alone, and each surface where it stands under
/// its node, as [`picking_of`] found it. Its meshes are the same copies, and no hierarchy is built again; none while
/// the stage has no picking.
fn repick(world: &World, stage: &Stage) -> Option<Arc<Picking>> {
    let picking = stage.picking.as_ref()?;
    let mut frames: Vec<Affine3A> = Vec::with_capacity(stage.nodes.len());
    for (entity, parent) in stage.nodes.iter().zip(&stage.parents) {
        let local = world
            .get::<Transform>(*entity)
            .map_or(Affine3A::IDENTITY, Transform::compute_affine);
        let parent = parent
            .and_then(|parent| frames.get(parent).copied())
            .unwrap_or(Affine3A::IDENTITY);
        frames.push(parent * local);
    }
    let frame = |under: Option<usize>| {
        under
            .and_then(|under| frames.get(under).copied())
            .unwrap_or(Affine3A::IDENTITY)
    };
    let (anchors, node_anchors) = &stage.anchors;
    let surfaces = picking
        .surfaces
        .iter()
        .zip(anchors)
        .map(|(surface, anchor)| {
            let to_scene = frame(anchor.under) * anchor.below;
            Surface {
                mesh: Arc::clone(&surface.mesh),
                to_scene,
                node: surface.node,
                mesh_name: surface.mesh_name.clone(),
                sides: anchor.sides(&to_scene),
            }
        })
        .collect();
    let nodes = picking
        .nodes
        .iter()
        .zip(node_anchors)
        .map(|((id, _), under)| (id.clone(), frame(Some(*under))))
        .collect();
    Some(Arc::new(Picking {
        surfaces,
        nodes,
        ground: picking.ground,
    }))
}

/// Applies what the board moves of the stage's scene `content` (canvas #56), from `old` to `new`, each none for the
/// nodes as the content puts them: each node's entity whose place, turn or scale changed moves, and each light whose
/// strength or colour changed takes them. What did not change is not touched.
fn apply_moves(
    world: &mut World,
    stage: &Stage,
    content: &HeldContent,
    (old, new): (Option<&Moves>, Option<&Moves>),
) {
    let HeldContent::Scene { nodes, .. } = content else {
        return;
    };
    let mut index = 0;
    scene::walk_nodes(nodes, &mut |node| {
        let place = index;
        index += 1;
        let rest = || NodeMove::rest(node);
        let was = old
            .and_then(|old| old.0.get(place).copied())
            .unwrap_or_else(rest);
        let now = new
            .and_then(|new| new.0.get(place).copied())
            .unwrap_or_else(rest);
        let Some(entity) = stage.nodes.get(place).copied() else {
            return;
        };
        if (was.at, was.turn, was.scale) != (now.at, now.turn, now.scale)
            && let Some(mut transform) = world.get_mut::<Transform>(entity)
        {
            *transform = node_transform_at(node, &now);
        }
        if let NodeGeometry::Light(_) = node.geometry
            && (was.strength, was.color) != (now.strength, now.color)
        {
            light_as(world, entity, node, &now);
        }
        if was.seconds != now.seconds {
            grown::moved_at(world, entity, node, now.seconds);
        }
    });
}

/// The light `entity`, of the node `node`, as `moved` gives its strength and colour (canvas #56): its colour as
/// [`Builder::light`] takes it when a track gives none.
fn light_as(world: &mut World, entity: Entity, node: &SceneNode, moved: &NodeMove) {
    let [red, green, blue] = moved
        .color
        .unwrap_or_else(|| named_or(node.color.as_deref(), true, [255, 255, 255]));
    let color = Color::srgb_u8(red, green, blue);
    let strength = moved.strength as f32;
    if let Some(mut sun) = world.get_mut::<DirectionalLight>(entity) {
        sun.color = color;
        sun.illuminance = NEUTRAL_SUN_LUX * strength;
    } else if let Some(mut lamp) = world.get_mut::<PointLight>(entity) {
        lamp.color = color;
        lamp.intensity = NEUTRAL_LAMP_LUMENS * strength;
    } else if let Some(mut lamp) = world.get_mut::<SpotLight>(entity) {
        lamp.color = color;
        lamp.intensity = NEUTRAL_LAMP_LUMENS * strength;
    }
}

/// An animation a model's instance plays (canvas #56): the node's place in the stage's order, the animation players
/// of its instance, which hold the graph of the animation's clip, the clip and its node in the graph, and the time it
/// was seeked to last.
struct Playing {
    node: usize,
    players: Vec<Entity>,
    clip: Handle<AnimationClip>,
    index: AnimationNodeIndex,
    seconds: Option<f64>,
}

/// Starts, paused, the animation each model node of the stage plays, once its instance has spawned (canvas #56): the
/// clip of that name, a part of the model's file that the stage holds ([`Model`]), in a graph of its own, on every
/// animation player the glTF loader put in the instance, one for each root of the file's animations. The graph is
/// threaded in the next frame (bevy_animation 0.20.1, `thread_animation_graphs`, which runs before the frame's asset
/// events), so the pose shows a frame after the models, within the frames the camera settles in.
fn start_animations(world: &mut World, stage: &mut Stage) {
    let wanted: Vec<(usize, Entity, Handle<AnimationClip>)> = stage
        .models
        .iter()
        .filter_map(|model| Some((model.node, model.instance, model.clip(world)?)))
        .collect();
    for (node, instance, clip) in wanted {
        let (graph, index) = AnimationGraph::from_clip(clip.clone());
        let graph = world.resource_mut::<Assets<AnimationGraph>>().add(graph);
        let mut players = Vec::new();
        let mut held = vec![instance];
        while let Some(entity) = held.pop() {
            if let Some(children) = world.get::<Children>(entity) {
                held.extend(children.iter());
            }
            if let Some(mut player) = world.get_mut::<AnimationPlayer>(entity) {
                player.play(index).pause();
                players.push(entity);
            }
        }
        for player in &players {
            world
                .entity_mut(*player)
                .insert(AnimationGraphHandle(graph.clone()));
        }
        stage.playing.push(Playing {
            node,
            players,
            clip,
            index,
            seconds: None,
        });
    }
}

/// Seeks each animation the stage's models play to the time the board gives it now ([`NodeMove::seconds`]), 0 when
/// it gives none, round the clip's length, where it changed since the last seek (canvas #56); whether any did. One
/// whose clip is not there, its length unknown, is not sought and its time not noted, so that it is sought once the
/// clip is there ([`advance`]), and a time past the clip's length is never posed as the clip's end.
fn seek(world: &mut World, stage: &mut Stage) -> bool {
    let mut sought = false;
    for playing in &mut stage.playing {
        let seconds = stage
            .moves
            .as_ref()
            .and_then(|moves| moves.0.get(playing.node))
            .and_then(|moved| moved.seconds)
            .unwrap_or(0.0);
        if playing.seconds == Some(seconds) {
            continue;
        }
        let Some(length) = world
            .get_resource::<Assets<AnimationClip>>()
            .and_then(|clips| clips.get(&playing.clip))
            .map(|clip| f64::from(clip.duration()))
        else {
            continue;
        };
        playing.seconds = Some(seconds);
        sought = true;
        let at = if length > 0.0 && seconds.is_finite() {
            seconds.rem_euclid(length)
        } else {
            seconds.max(0.0)
        };
        for player in &playing.players {
            if let Some(mut player) = world.get_mut::<AnimationPlayer>(*player)
                && let Some(active) = player.animation_mut(playing.index)
            {
                active.set_seek_time(at as f32);
            }
        }
    }
    sought
}

/// A stage goes: its root with all it holds, its camera, its image and egui's texture of it; its layer goes back to
/// the pool, and the meshes and materials only it held go at the next prune ([`Views::prune_solids`]).
fn drop_stage(world: &mut World, views: &mut Views, stage: Stage) {
    if let Ok(root) = world.get_entity_mut(stage.root) {
        root.despawn();
    }
    if let Ok(camera) = world.get_entity_mut(stage.camera) {
        camera.despawn();
    }
    world
        .resource_mut::<EguiUserTextures>()
        .remove_image(stage.image.id());
    world.resource_mut::<Assets<Image>>().remove(&stage.image);
    views.layers.remove(&stage.layer);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use bevy::app::TaskPoolPlugin;
    use symbios_canvas_protocol::{HeldItem, ModelFormat, ModelLights, ModelLightsWith, Point};

    #[test]
    fn a_scene_past_f32s_range_or_of_no_number_gets_no_cascade_and_never_panics() {
        let fit = |bounds: scene::Bounds| {
            let pose = scene::pose(&CameraAt::default(), Some(bounds), 1.6);
            cascades(Some(bounds), &pose)
        };
        // Bounds of +-5e47, finite in f64 alone; past f32 anyway; infinite; and NaN: no cascade, no panic.
        for bounds in [
            [[-5e47; 3], [5e47; 3]],
            [[-1e39; 3], [1e39; 3]],
            [[f64::NEG_INFINITY; 3], [f64::INFINITY; 3]],
            [[f64::NAN; 3], [f64::NAN; 3]],
            [[0.0; 3], [f64::NAN, 1.0, 1.0]],
        ] {
            assert!(fit(bounds).is_none(), "{bounds:?}");
        }
        // Huge but within f32: a cascade, near below far.
        let (config, bias) = fit([[-1e30; 3], [1e30; 3]]).expect("a cascade within f32");
        assert!(config.minimum_distance < config.bounds[0] && bias.is_finite());
        let (config, _) = fit([[-0.05; 3], [0.05; 3]]).expect("a cascade of a small box");
        assert!(config.minimum_distance < config.bounds[0]);
    }

    #[test]
    fn the_store_source_serves_a_hash_named_glb_or_gltf_and_the_files_a_gltf_names_and_nothing_else()
     {
        let hash = "0e7d91c4b2f35a6819e2d3c4b5a69788";
        for extension in ["glb", "gltf", "bin", "png", "jpg"] {
            let name = format!("{hash}.{extension}");
            assert_eq!(model_hash(Path::new(&name)), Some(hash), "{name}");
        }
        for name in [
            format!("{hash}.jpeg"),
            format!("{hash}.webp"),
            format!("{hash}.ktx2"),
            format!("textures/{hash}.glb"),
            format!("textures/{hash}.png"),
            format!("../{hash}.bin"),
            hash.to_owned(),
        ] {
            assert_eq!(model_hash(Path::new(&name)), None, "{name}");
        }
        // Bevy's loader resolves a file's name against the model's own path, which is at the source's root: the file
        // is at the root too, where the reader serves it.
        let gltf = format!("{STORE_SOURCE}://{hash}.gltf");
        let model = bevy::asset::AssetPath::parse(&gltf);
        let file = model
            .resolve_embed_str(&format!("{hash}.bin"))
            .expect("a store name resolves");
        assert_eq!(file.to_string(), format!("{STORE_SOURCE}://{hash}.bin"));
        assert_eq!(model_hash(file.path()), Some(hash));
    }

    /// What the render world says: the last frame it rendered, and the last after which pipelines waited.
    fn note(rendered: u32, waited: Option<u32>) -> Note {
        Note {
            rendered: Some(rendered),
            waited,
        }
    }

    #[test]
    fn a_stage_shows_its_picture_once_the_render_world_rendered_it_after_its_last_render_with_no_pipeline_waiting()
     {
        let texture = egui::TextureId::User(7);
        let mut progress = Progress::new();
        // While its models load, its camera is idle, it shows "loading", and it is busy.
        assert!(!progress.step(Some(Loading::Models), 1, Note::default()));
        assert!(!progress.step(Some(Loading::Models), 2, note(1, None)));
        assert_eq!(progress.showing(texture), Showing::Loading);
        assert!(progress.busy());
        // Its models come in frame 3: it renders frames 3 to 5, the render world a frame or two behind.
        let frames: Vec<bool> = (3..=6)
            .map(|frame| {
                let loaded = (frame == 3).then_some(Loading::Rendered(0));
                progress.step(loaded, frame, note(frame - 2, None))
            })
            .collect();
        assert_eq!(frames, [true, true, true, false]);
        assert_eq!(progress.showing(texture), Showing::Loading);
        assert!(progress.busy());
        // The render world rendered frame 5, its last, and pipelines waited after it: it renders frames 7 to 9 again,
        // while they still wait.
        let frames: Vec<bool> = (7..=10)
            .map(|frame| progress.step(None, frame, note(frame - 2, Some(frame - 2))))
            .collect();
        assert_eq!(frames, [true, true, true, false]);
        assert_eq!(progress.showing(texture), Showing::Loading);
        // The pipelines compiled after frame 8: the render world's word on frame 9, its last, finds none waiting, and
        // its picture is whole.
        assert!(!progress.step(None, 11, note(9, Some(8))));
        assert_eq!(progress.rendered, Some(9));
        assert_eq!(progress.showing(texture), Showing::Ready(texture));
        assert!(!progress.busy());
        // Pipelines another stage waits for leave it at rest.
        assert!(!progress.step(None, 12, note(11, Some(11))));
        assert!(!progress.busy());
        assert_eq!(progress.showing(texture), Showing::Ready(texture));
        // A render world that has not rendered its last frame yet says nothing of it.
        let mut early = Progress::new();
        early.step(Some(Loading::Rendered(0)), 1, Note::default());
        for frame in 2..=10 {
            early.step(None, frame, note(2, None));
        }
        assert_eq!(early.showing(texture), Showing::Loading);
        assert!(early.busy());
        // A model that failed shows why, and keeps nothing busy.
        let mut failed = Progress::new();
        assert!(!failed.step(Some(Loading::Failed("gone".into())), 1, Note::default()));
        assert_eq!(failed.showing(texture), Showing::Failed("gone".into()));
        assert!(!failed.busy());
    }

    #[test]
    fn frame_counts_are_compared_as_they_wrap() {
        assert!(not_before(5, 5) && not_before(6, 5) && !not_before(4, 5));
        assert!(not_before(2, u32::MAX - 1));
        assert!(!not_before(u32::MAX - 1, 2));
    }

    /// A stage's progress to its whole picture: its models came in frame 1, and the render world rendered each frame
    /// with no pipeline waiting.
    fn whole() -> Progress {
        let mut progress = Progress::new();
        progress.step(Some(Loading::Rendered(0)), 1, Note::default());
        for frame in 2..=6 {
            progress.step(None, frame, note(frame - 1, None));
        }
        assert_eq!(progress.picture, Picture::Whole);
        progress
    }

    #[test]
    fn a_stage_built_anew_keeps_its_last_picture_with_its_camera_idle_until_its_new_models_rendered_whole()
     {
        let texture = egui::TextureId::User(3);
        let mut progress = whole();
        progress.rebuilt();
        // Its new models load: its camera is idle, so its image keeps the last picture, drawn but not ready.
        for frame in 7..=9 {
            assert!(!progress.step(Some(Loading::Models), frame, note(frame - 1, None)));
        }
        assert_eq!(progress.showing(texture), Showing::Kept(texture));
        assert!(progress.busy());
        // They come: it renders them, and shows them once they rendered whole.
        let frames: Vec<bool> = (10..=14)
            .map(|frame| {
                let loaded = (frame == 10).then_some(Loading::Rendered(0));
                progress.step(loaded, frame, note(frame - 1, None))
            })
            .collect();
        assert_eq!(frames, [true, true, true, false, false]);
        assert_eq!(progress.showing(texture), Showing::Ready(texture));
        // Made anew at another size while its new models load, its image holds nothing: it shows "loading" until it
        // rendered whole again.
        let mut resized = whole();
        resized.rebuilt();
        resized.resized();
        assert_eq!(resized.showing(texture), Showing::Loading);
    }

    #[test]
    fn a_whole_picture_resized_is_rendered_at_its_new_size_in_the_same_frame_and_kept_until_it_is_whole_again()
     {
        let texture = egui::TextureId::User(5);
        let mut progress = whole();
        progress.resized();
        // Drawn, not "loading", and its camera renders the new size in this very frame, the 7th.
        assert_eq!(progress.showing(texture), Showing::Kept(texture));
        assert!(progress.busy());
        assert!(progress.step(None, 7, note(6, None)));
        assert_eq!(progress.showing(texture), Showing::Kept(texture));
        // It settles, and the render world's word on its last render makes it whole again.
        let frames: Vec<bool> = (8..=10)
            .map(|frame| progress.step(None, frame, note(frame - 1, None)))
            .collect();
        assert_eq!(frames, [true, true, false]);
        assert_eq!(progress.showing(texture), Showing::Ready(texture));
        // A stage whose first models still load has no picture to keep: blank at its new size.
        let mut loading = Progress::new();
        loading.step(Some(Loading::Models), 1, Note::default());
        loading.resized();
        assert_eq!(loading.showing(texture), Showing::Loading);
        // Nor has one that came but has not rendered whole yet.
        let mut settling = Progress::new();
        settling.step(Some(Loading::Rendered(0)), 1, Note::default());
        settling.resized();
        assert_eq!(settling.showing(texture), Showing::Loading);
    }

    #[test]
    fn a_resize_of_a_stage_at_rest_makes_its_image_anew_and_its_camera_renders_it_in_the_same_sync()
    {
        // A scene of no model the stage loads, whose models are there at once, and a render world that rendered
        // every frame with no pipeline waiting: a stage with no frame count runs as frame 0.
        let content = scene_content(&[("a", [0.0; 3])], false);
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        *app.world().resource::<Views>().note.lock().unwrap() = note(0, None);
        let now = Instant::now();
        for _ in 0..=SETTLE_FRAMES {
            want(
                &link,
                key(),
                (&content, CameraAt::default(), None),
                [64, 48],
                [32, 48, 64],
                true,
            );
            sync_at(app.world_mut(), now);
        }
        let stage = |app: &App| -> (Handle<Image>, egui::TextureId, Entity) {
            let stage = &app.world().resource::<Views>().stages[0];
            (stage.image.clone(), stage.texture, stage.camera)
        };
        let (image, texture, camera) = stage(&app);
        let active = |app: &App| app.world().get::<Camera>(camera).unwrap().is_active;
        assert_eq!(
            want(
                &link,
                key(),
                (&content, CameraAt::default(), None),
                [64, 48],
                [32, 48, 64],
                true
            )
            .0,
            Showing::Ready(texture)
        );
        sync_at(app.world_mut(), now);
        assert!(!active(&app), "at rest");
        // The window grows: the pass draws the picture it has at its new place, and the same sync makes the image
        // anew at the new size and has the camera render it.
        assert_eq!(
            want(
                &link,
                key(),
                (&content, CameraAt::default(), None),
                [96, 72],
                [32, 48, 64],
                true
            )
            .0,
            Showing::Ready(texture)
        );
        sync_at(app.world_mut(), now);
        let size = app
            .world()
            .resource::<Assets<Image>>()
            .get(&image)
            .unwrap()
            .size();
        assert_eq!(size, UVec2::new(96, 72));
        assert!(
            active(&app),
            "the camera renders the new size in the frame of the resize"
        );
        assert_eq!(stage(&app).1, texture, "the same texture of egui's");
        assert_eq!(
            want(
                &link,
                key(),
                (&content, CameraAt::default(), None),
                [96, 72],
                [32, 48, 64],
                true
            )
            .0,
            Showing::Kept(texture),
            "the next pass draws it, not \"loading\""
        );
    }

    #[test]
    fn a_picture_waits_for_every_scene_its_pass_drew_to_be_ready_and_not_for_a_kept_picture() {
        let link = Link::default();
        let content = scene_content(&[("a", [0.0; 3])], false);
        let texture = egui::TextureId::User(1);
        for (showing, ready) in [
            (Showing::Loading, false),
            (Showing::Kept(texture), false),
            (Showing::Ready(texture), true),
            (Showing::Failed("gone".into()), true),
        ] {
            {
                let mut seen = link.lock().unwrap();
                seen.wanted.clear();
                seen.shows
                    .insert(key(), (showing.clone(), Arc::new(content.clone()), None));
            }
            assert_eq!(
                want(
                    &link,
                    key(),
                    (&content, CameraAt::default(), None),
                    [8, 8],
                    [0; 3],
                    true
                )
                .0,
                showing
            );
            assert_eq!(all_ready(&link), ready, "{showing:?}");
        }
    }

    #[test]
    fn a_view_drawn_before_another_turned_the_values_both_name_takes_them_in_the_same_frame() {
        let content = held(serde_json::json!({
            "nodes": [{"box": [1, 1, 1]}],
            "camera": {"yaw": "yaw", "pitch": 10, "target": [0, "high", 0]}
        }));
        let link = Link::default();
        let before = CameraAt {
            yaw: Some(30.0),
            pitch: Some(10.0),
            target: [Some(0.0), Some(1.0), Some(0.0)],
            ..CameraAt::default()
        };
        want(
            &link,
            key(),
            (&content, before, None),
            [64, 48],
            [0; 3],
            true,
        );
        let changed = State::from([
            (id("yaw"), StateValue::Number(-90.0)),
            (id("high"), StateValue::Number(2.5)),
            (id("pitch"), StateValue::Number(45.0)),
        ]);

        follow(&link, &changed);

        let seen = link.lock().unwrap();
        assert_eq!(
            seen.wanted[0].camera,
            CameraAt {
                yaw: Some(-90.0),
                target: [Some(0.0), Some(2.5), Some(0.0)],
                ..before
            },
            "the named yaw and target take the pass's values; the pitch given as a number names nothing"
        );
    }

    #[test]
    fn a_named_background_is_shaded_for_the_theme_the_pass_draws_in_as_the_ground_is() {
        let mut content = scene_content(&[("a", [0.0; 3])], false);
        let ground = [32, 48, 64];
        assert_eq!(
            background(&content, ground, true),
            Color::srgb_u8(32, 48, 64)
        );
        if let HeldContent::Scene { background, .. } = &mut content {
            *background = Some("gray".into());
        }
        let gray = symbios_canvas_protocol::Color::parse("gray").unwrap();
        let shaded = |dark: bool| {
            let [red, green, blue, _] = crate::styled::shade(gray, dark).to_array();
            Color::srgb_u8(red, green, blue)
        };
        assert_eq!(background(&content, ground, true), shaded(true));
        assert_eq!(background(&content, ground, false), shaded(false));
        assert_ne!(shaded(true), shaded(false));
    }

    #[test]
    fn the_stages_are_synced_after_egui_drew_and_before_the_transforms_and_cameras_update() {
        #[derive(Resource, Default)]
        struct Ran(Vec<&'static str>);
        fn noting(name: &'static str) -> impl FnMut(ResMut<Ran>) {
            move |mut ran: ResMut<Ran>| ran.0.push(name)
        }
        let mut app = App::new();
        app.init_resource::<Ran>()
            .configure_sets(
                PostUpdate,
                (
                    EguiPostUpdateSet::EndPass,
                    TransformSystems::Propagate,
                    CameraUpdateSystems,
                ),
            )
            .add_systems(
                PostUpdate,
                (
                    noting("cameras").in_set(CameraUpdateSystems),
                    noting("transforms").in_set(TransformSystems::Propagate),
                    noting("layers").in_set(PropagateSet::<RenderLayers>::default()),
                    in_order(noting("sync")),
                    noting("egui").in_set(EguiPostUpdateSet::EndPass),
                ),
            );
        app.update();
        let ran = &app.world().resource::<Ran>().0;
        let at = |name: &str| ran.iter().position(|ran| *ran == name).unwrap();
        assert!(at("egui") < at("sync"), "{ran:?}");
        for later in ["transforms", "cameras", "layers"] {
            assert!(at("sync") < at(later), "{ran:?}");
        }
    }

    #[test]
    fn layers_come_from_one_up_the_lowest_free_first() {
        let mut views = Views::default();
        assert_eq!(
            [views.take_layer(), views.take_layer(), views.take_layer()],
            [1, 2, 3]
        );
        views.layers.remove(&2);
        assert_eq!(views.take_layer(), 2);
        assert_eq!(views.take_layer(), 4);
    }

    #[test]
    fn a_place_is_its_pixels_rounded_each_side_from_one_to_the_largest() {
        assert_eq!(pixels_of(egui::vec2(640.0, 400.0), 1.0), [640, 400]);
        assert_eq!(pixels_of(egui::vec2(640.0, 400.0), 1.5), [960, 600]);
        assert_eq!(pixels_of(egui::vec2(0.2, 9000.0), 1.0), [1, MAX_SIDE]);
    }

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// The key of the scene `view` of session `s1`'s board `plan`.
    fn key() -> ViewKey {
        ViewKey {
            session: id("s1"),
            board: id("plan"),
            item: id("view"),
        }
    }

    /// The hash of the model named `name`.
    fn hash_of(name: &str) -> String {
        symbios_canvas_protocol::ContentHash::of(name.as_bytes()).to_string()
    }

    /// A scene of a node for each of `nodes`, its model by name and its `move`; with the facts of each model when
    /// `facts`, so that the stage loads them, or without, so that it shows nothing and loads nothing.
    fn scene_content(nodes: &[(&str, [f64; 3])], facts: bool) -> HeldContent {
        let nodes: Vec<SceneNode> = nodes
            .iter()
            .map(|(model, at)| {
                serde_json::from_value(serde_json::json!({"model": hash_of(model), "move": at}))
                    .unwrap()
            })
            .collect();
        let models: BTreeMap<String, ModelFacts> = nodes
            .iter()
            .filter(|_| facts)
            .map(|node| {
                (
                    node.model().unwrap().to_string(),
                    ModelFacts {
                        format: ModelFormat::Glb,
                        size: 1,
                        scene: 0,
                        triangles: 12,
                        entities: 2,
                        images: 0,
                        pixels: 0,
                        decoded: 0,
                        animations: 0,
                        animation_names: Vec::new(),
                        suns: 0,
                        point_lights: 0,
                        spot_lights: 0,
                        bounds: [[-0.5; 3], [0.5; 3]],
                    },
                )
            })
            .collect();
        HeldContent::Scene {
            nodes,
            camera: None,
            orbit: None,
            size: None,
            background: None,
            ground: None,
            ambient: None,
            tonemapping: None,
            models,
            bounds: Some([[-0.5; 3], [0.5; 3]]),
        }
    }

    /// The scene `wire`, the JSON object of its fields, of solids, groups and lights alone, held as the canvas holds
    /// it, with its bounds.
    fn held(wire: serde_json::Value) -> HeldContent {
        let scene: Scene = serde_json::from_value(wire).unwrap();
        scene.check().unwrap();
        let bounds = scene.check_models(&BTreeMap::new()).unwrap();
        HeldContent::Scene {
            nodes: scene.nodes,
            camera: scene.camera.map(Box::new),
            orbit: scene.orbit,
            size: scene.size,
            background: scene.background,
            ground: scene.ground.map(Box::new),
            ambient: scene.ambient,
            tonemapping: scene.tonemapping,
            models: BTreeMap::new(),
            bounds,
        }
    }

    /// A world [`sync`] runs in, with no renderer: assets, egui's textures, the views, and a live board `plan` of
    /// session `s1` that holds `content` as its item `view`.
    fn bench(content: &HeldContent) -> App {
        bench_of([(key(), content)])
    }

    /// The [`bench`] with each scene of `scenes`, its key and its content, on its board of session `s1`.
    fn bench_of<'a>(scenes: impl IntoIterator<Item = (ViewKey, &'a HeldContent)>) -> App {
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<WorldAsset>()
            .init_asset::<Gltf>()
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_resource::<EguiUserTextures>()
            .init_resource::<Views>();
        let mut boards = Boards::default();
        for (key, content) in scenes {
            if boards.find(&key.session, &key.board).is_none() {
                boards.make(&key.session, &key.board, "The plan").unwrap();
            }
            boards
                .put_item(
                    &key.session,
                    &key.board,
                    HeldItem {
                        id: key.item,
                        title: None,
                        caption: None,
                        mark: false,
                        marks: Vec::new(),
                        content: content.clone(),
                        actions: Vec::new(),
                        links: Default::default(),
                        live: Default::default(),
                    },
                )
                .unwrap();
        }
        app.insert_resource(boards);
        app
    }

    /// What a stage holds in the world, to see that it all goes with it.
    struct Held {
        root: Entity,
        camera: Entity,
        image: AssetId<Image>,
        layer: usize,
    }

    impl Held {
        /// What the bench's one stage holds.
        fn of(app: &App) -> Self {
            let views = app.world().resource::<Views>();
            assert_eq!(views.stages.len(), 1, "one stage");
            let stage = &views.stages[0];
            let held = Self {
                root: stage.root,
                camera: stage.camera,
                image: stage.image.id(),
                layer: stage.layer,
            };
            assert!(held.is_there(app));
            held
        }

        /// Whether all of it is there: the root, the camera, the image, egui's texture of it, and the layer.
        fn is_there(&self, app: &App) -> bool {
            let world = app.world();
            world.get_entity(self.root).is_ok()
                && world.get_entity(self.camera).is_ok()
                && world.resource::<Assets<Image>>().contains(self.image)
                && world
                    .resource::<EguiUserTextures>()
                    .image_id(self.image)
                    .is_some()
                && world.resource::<Views>().layers.contains(&self.layer)
        }

        /// Whether none of it is there any more.
        fn is_gone(&self, app: &App) -> bool {
            let world = app.world();
            world.get_entity(self.root).is_err()
                && world.get_entity(self.camera).is_err()
                && !world.resource::<Assets<Image>>().contains(self.image)
                && world
                    .resource::<EguiUserTextures>()
                    .image_id(self.image)
                    .is_none()
                && world.resource::<Views>().layers.is_empty()
                && world.resource::<Views>().stages.is_empty()
        }
    }

    /// A pass of the context of `link` draws `content` as the scene of [`key`].
    fn draw(link: &Link, content: &HeldContent) {
        want(
            link,
            key(),
            (content, CameraAt::default(), None),
            [64, 48],
            [32, 48, 64],
            true,
        );
    }

    /// A pass of the context of `link` draws `content` as the scene of `key`, `pixels` in size, through the camera's
    /// numbers `camera`.
    fn draw_item(
        link: &Link,
        key: &ViewKey,
        content: &HeldContent,
        pixels: [u32; 2],
        camera: CameraAt,
    ) {
        want(
            link,
            key.clone(),
            (content, camera, None),
            pixels,
            [32, 48, 64],
            true,
        );
    }

    /// The keys of the stages of the context of `link`.
    fn staged(app: &App, link: &Link) -> HashSet<ViewKey> {
        let ours = Arc::downgrade(link);
        app.world()
            .resource::<Views>()
            .stages
            .iter()
            .filter(|stage| Weak::ptr_eq(&stage.owner, &ours))
            .map(|stage| stage.key.clone())
            .collect()
    }

    /// The scene `item` of the board `board` of session `s1`.
    fn key_on(board: &str, item: &str) -> ViewKey {
        ViewKey {
            board: id(board),
            item: id(item),
            ..key()
        }
    }

    /// The scenes `view` of the boards `plan-0` up, `count` of them: a board holds at most 16 scenes.
    fn views_named(count: usize) -> Vec<ViewKey> {
        (0..count)
            .map(|number| key_on(&format!("plan-{number}"), "view"))
            .collect()
    }

    #[test]
    fn past_the_count_kept_the_window_drops_the_stages_it_drew_longest_ago_and_a_pictures_count_for_nothing()
     {
        let content = scene_content(&[("a", [0.0; 3])], false);
        let names = views_named(KEPT_STAGES + 2);
        let mut app = bench_of(names.iter().map(|name| (name.clone(), &content)));
        let window = app.world_mut().resource_mut::<Views>().link(true);
        let picture = app.world_mut().resource_mut::<Views>().link(false);
        let start = Instant::now();
        // The window turns from one view to the next, a frame each, and a picture draws each as well.
        for (frame, name) in names.iter().enumerate() {
            for link in [&window, &picture] {
                draw_item(link, name, &content, [64, 48], CameraAt::default());
            }
            sync_at(app.world_mut(), start + Duration::from_millis(frame as u64));
        }
        assert_eq!(
            staged(&app, &window),
            names[2..].iter().cloned().collect(),
            "the two it drew first went"
        );
        assert_eq!(staged(&app, &picture).len(), names.len());
        // Layers past 63 among them, which a stage holds as it holds any other.
        assert_eq!(
            app.world().resource::<Views>().layers.len(),
            KEPT_STAGES + names.len()
        );
    }

    #[test]
    fn past_the_pixels_kept_the_window_drops_the_stages_it_drew_longest_ago() {
        let content = scene_content(&[("a", [0.0; 3])], false);
        let names = views_named(6);
        let mut app = bench_of(names.iter().map(|name| (name.clone(), &content)));
        let window = app.world_mut().resource_mut::<Views>().link(true);
        let start = Instant::now();
        let largest = [MAX_SIDE, MAX_SIDE];
        for (frame, name) in names[..5].iter().enumerate() {
            draw_item(&window, name, &content, largest, CameraAt::default());
            sync_at(app.world_mut(), start + Duration::from_millis(frame as u64));
        }
        // Four of the largest are the pixels kept, not past them: the fifth sent the first away.
        assert_eq!(staged(&app, &window), names[1..5].iter().cloned().collect());
        // A small one more passes the cap again: the one drawn longest ago goes.
        draw_item(&window, &names[5], &content, [2, 2], CameraAt::default());
        sync_at(app.world_mut(), start + Duration::from_millis(5));
        assert_eq!(staged(&app, &window), names[2..].iter().cloned().collect());
    }

    #[test]
    fn the_stages_the_window_draws_in_a_frame_stay_past_either_cap_and_the_rest_go_down_to_it() {
        let content = scene_content(&[("a", [0.0; 3])], false);
        let names = views_named(KEPT_STAGES + 2);
        let mut app = bench_of(names.iter().map(|name| (name.clone(), &content)));
        let window = app.world_mut().resource_mut::<Views>().link(true);
        let start = Instant::now();
        for name in &names {
            draw_item(&window, name, &content, [64, 48], CameraAt::default());
        }
        sync_at(app.world_mut(), start);
        assert_eq!(
            staged(&app, &window).len(),
            names.len(),
            "all drawn, all stay"
        );
        // The next frame draws the last two: two of those it did not draw go, and the two it drew stay.
        for name in &names[KEPT_STAGES..] {
            draw_item(&window, name, &content, [64, 48], CameraAt::default());
        }
        sync_at(app.world_mut(), start + Duration::from_millis(1));
        let kept = staged(&app, &window);
        assert_eq!(kept.len(), KEPT_STAGES);
        assert!(names[KEPT_STAGES..].iter().all(|name| kept.contains(name)));
        // Five of the largest drawn in one frame stay, past the pixels kept.
        let mut app = bench_of(names[..5].iter().map(|name| (name.clone(), &content)));
        let window = app.world_mut().resource_mut::<Views>().link(true);
        for name in &names[..5] {
            draw_item(
                &window,
                name,
                &content,
                [MAX_SIDE, MAX_SIDE],
                CameraAt::default(),
            );
        }
        sync_at(app.world_mut(), start);
        assert_eq!(staged(&app, &window).len(), 5);
    }

    #[test]
    fn a_window_stage_that_leaves_sight_while_it_settles_renders_nothing_and_keeps_nothing_busy_until_drawn_again()
     {
        // A scene of no model the stage loads, and a render world that rendered every frame with no pipeline waiting.
        let content = scene_content(&[("a", [0.0; 3])], false);
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        *app.world().resource::<Views>().note.lock().unwrap() = note(0, None);
        let now = Instant::now();
        draw(&link, &content);
        sync_at(app.world_mut(), now);
        let camera = only_stage(&app).camera;
        let active = |app: &App| app.world().get::<Camera>(camera).unwrap().is_active;
        let busy = |app: &App| app.world().resource::<Views>().busy();
        assert!(active(&app) && busy(&app), "it renders and settles");
        let mut rendered = 1;
        let settling = only_stage(&app).progress.clone();
        // Scrolled out of its region: its camera stops, it waits as it was, and the window may wait quietly.
        for _ in 0..2 * SETTLE_FRAMES {
            sync_at(app.world_mut(), now);
            assert!(!active(&app), "out of sight, it renders nothing");
            assert!(!busy(&app), "out of sight, it keeps nothing busy");
            assert_eq!(only_stage(&app).progress, settling, "it waits");
        }
        // Drawn again, it goes on settling where it stopped, and comes to rest whole.
        draw(&link, &content);
        sync_at(app.world_mut(), now);
        assert!(active(&app) && busy(&app), "drawn again, it goes on");
        while busy(&app) {
            rendered += usize::from(active(&app));
            assert!(rendered <= 2 * SETTLE_FRAMES as usize, "it comes to rest");
            draw(&link, &content);
            sync_at(app.world_mut(), now);
        }
        assert_eq!(
            rendered, SETTLE_FRAMES as usize,
            "it settled no frame more for the pause"
        );
        assert_eq!(
            only_stage(&app).progress.showing(only_stage(&app).texture),
            Showing::Ready(only_stage(&app).texture)
        );
        // A picture's stage goes on whether its pass draws it again or not, and keeps the views busy meanwhile.
        let mut app = bench(&content);
        let picture = app.world_mut().resource_mut::<Views>().link(false);
        *app.world().resource::<Views>().note.lock().unwrap() = note(0, None);
        draw(&picture, &content);
        sync_at(app.world_mut(), now);
        let camera = only_stage(&app).camera;
        sync_at(app.world_mut(), now);
        assert!(app.world().get::<Camera>(camera).unwrap().is_active);
        assert!(app.world().resource::<Views>().busy());
    }

    #[test]
    fn three_views_each_have_a_stage_and_a_layer_and_a_turn_of_a_value_two_name_poses_those_two_alone()
     {
        let named = held(serde_json::json!({
            "nodes": [{"box": [1, 1, 1]}],
            "camera": {"yaw": "yaw", "pitch": 10}
        }));
        let other = held(serde_json::json!({
            "nodes": [{"box": [1, 1, 1]}],
            "camera": {"yaw": "other", "pitch": 10}
        }));
        let views = [
            (key_on("plan", "left"), &named),
            (key_on("plan", "right"), &named),
            (key_on("plan", "apart"), &other),
        ];
        // The board holds plain scenes of the same ids, as it has no state that names `yaw` and `other`: a stage of
        // the window stays while its item is a scene on the board, and draws what the pass gives it.
        let plain = scene_content(&[("a", [0.0; 3])], false);
        let mut app = bench_of(views.iter().map(|(key, _)| (key.clone(), &plain)));
        let link = app.world_mut().resource_mut::<Views>().link(true);
        *app.world().resource::<Views>().note.lock().unwrap() = note(0, None);
        let at = |yaw: f64| CameraAt {
            yaw: Some(yaw),
            pitch: Some(10.0),
            ..CameraAt::default()
        };
        let now = Instant::now();
        for _ in 0..=SETTLE_FRAMES {
            for (key, content) in &views {
                draw_item(&link, key, content, [64, 48], at(30.0));
            }
            sync_at(app.world_mut(), now);
        }
        let cameras = |app: &App| -> Vec<(String, Transform, bool)> {
            let world = app.world();
            world
                .resource::<Views>()
                .stages
                .iter()
                .map(|stage| {
                    (
                        stage.key.item.to_string(),
                        *world.get::<Transform>(stage.camera).unwrap(),
                        world.get::<Camera>(stage.camera).unwrap().is_active,
                    )
                })
                .collect()
        };
        let before = cameras(&app);
        assert_eq!(before.len(), 3, "a stage each");
        let layers: BTreeSet<usize> = app
            .world()
            .resource::<Views>()
            .stages
            .iter()
            .map(|stage| stage.layer)
            .collect();
        assert_eq!(layers.len(), 3, "a layer each");
        assert!(before.iter().all(|(_, _, active)| !active), "at rest");
        // The person turns the right view: the left, drawn before it, takes the named yaw in the same frame.
        draw_item(&link, &views[0].0, &named, [64, 48], at(30.0));
        draw_item(&link, &views[2].0, &other, [64, 48], at(30.0));
        draw_item(&link, &views[1].0, &named, [64, 48], at(120.0));
        follow(
            &link,
            &State::from([(id("yaw"), StateValue::Number(120.0))]),
        );
        sync_at(app.world_mut(), now);
        for ((item, was, _), (_, is, active)) in before.iter().zip(cameras(&app)) {
            let turned = item != "apart";
            assert_eq!(was != &is, turned, "{item} moved");
            assert_eq!(active, turned, "{item} renders");
        }
    }

    #[test]
    fn a_stage_the_window_draws_in_a_frame_stays_and_one_it_has_not_drawn_for_the_time_kept_goes_with_all_it_held()
     {
        let content = scene_content(&[("a", [0.0; 3])], false);
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        let start = Instant::now();
        draw(&link, &content);
        sync_at(app.world_mut(), start);
        let held = Held::of(&app);
        // The window waited quietly for longer than the time kept, and draws the scene in its first frame since: the
        // stage stays as it was.
        let later = start + KEPT_FOR + Duration::from_secs(1);
        draw(&link, &content);
        sync_at(app.world_mut(), later);
        assert_eq!(Held::of(&app).root, held.root);
        // Not drawn since, it stays until the time kept has passed ...
        sync_at(app.world_mut(), later + KEPT_FOR - Duration::from_secs(1));
        assert!(held.is_there(&app));
        // ... and then goes, with its root, its camera, its image, egui's texture of it and its layer.
        sync_at(app.world_mut(), later + KEPT_FOR);
        assert!(held.is_gone(&app));
    }

    #[test]
    fn a_pictures_stages_go_with_its_loader_and_a_window_stage_with_its_item() {
        let content = scene_content(&[("a", [0.0; 3])], false);
        let mut app = bench(&content);
        let picture = app.world_mut().resource_mut::<Views>().link(false);
        draw(&picture, &content);
        sync_at(app.world_mut(), Instant::now());
        let held = Held::of(&app);
        // A picture's stage stays however long its pass does not draw it, while the picture lasts.
        sync_at(app.world_mut(), Instant::now() + 2 * KEPT_FOR);
        assert!(held.is_there(&app));
        drop(picture);
        sync_at(app.world_mut(), Instant::now());
        assert!(held.is_gone(&app));
        // The window's stage of an item that left its board goes in the next frame.
        let window = app.world_mut().resource_mut::<Views>().link(true);
        draw(&window, &content);
        sync_at(app.world_mut(), Instant::now());
        let held = Held::of(&app);
        app.world_mut()
            .resource_mut::<Boards>()
            .remove_item(&id("s1"), &id("plan"), &id("view"))
            .unwrap();
        sync_at(app.world_mut(), Instant::now());
        assert!(held.is_gone(&app));
    }

    #[test]
    fn a_node_moved_moves_its_instance_in_place_and_new_models_build_the_stage_anew() {
        let content = scene_content(&[("a", [0.0; 3]), ("b", [0.0; 3])], true);
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        draw(&link, &content);
        sync_at(app.world_mut(), Instant::now());
        let instances = |app: &App| -> Vec<Entity> {
            app.world().resource::<Views>().stages[0]
                .models
                .iter()
                .map(|model| model.instance)
                .collect()
        };
        let first = instances(&app);
        assert_eq!(first.len(), 2);
        assert_eq!(
            build_change(
                &content,
                &scene_content(&[("a", [0.0; 3]), ("b", [0.0; 3])], true)
            ),
            Build::Same
        );
        // The second node moves: the same instances, the second where the node now is.
        let moved = scene_content(&[("a", [0.0; 3]), ("b", [2.0, 0.0, 0.0])], true);
        assert_eq!(build_change(&content, &moved), Build::Moved);
        draw(&link, &moved);
        sync_at(app.world_mut(), Instant::now());
        assert_eq!(instances(&app), first);
        let at = |entity: Entity| app.world().get::<Transform>(entity).unwrap().translation;
        assert_eq!(at(first[1]), Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(at(first[0]), Vec3::ZERO);
        // Another model, or another list of nodes, builds it anew: the old instances go.
        for changed in [
            scene_content(&[("a", [0.0; 3]), ("c", [0.0; 3])], true),
            scene_content(&[("a", [0.0; 3])], true),
        ] {
            assert_eq!(build_change(&moved, &changed), Build::New);
        }
        let other = scene_content(&[("a", [0.0; 3]), ("c", [0.0; 3])], true);
        draw(&link, &other);
        sync_at(app.world_mut(), Instant::now());
        let rebuilt = instances(&app);
        assert_eq!(rebuilt.len(), 2);
        assert!(rebuilt.iter().all(|instance| !first.contains(instance)));
        assert!(
            first
                .iter()
                .all(|instance| app.world().get_entity(*instance).is_err())
        );
    }

    /// The bench's one stage, as the views hold it.
    fn only_stage(app: &App) -> &Stage {
        let views = app.world().resource::<Views>();
        assert_eq!(views.stages.len(), 1, "one stage");
        &views.stages[0]
    }

    #[test]
    fn a_stage_holds_its_groups_solids_lights_and_ground_its_solids_sharing_one_mesh_a_size_and_one_material_a_look()
     {
        let content = held(serde_json::json!({"nodes": [
            {"box": [1, 1, 1], "color": "#808080"},
            {"group": [
                {"box": [1, 1, 1], "color": "#808080", "move": [2, 0, 0]},
                {"sphere": 0.5, "color": "#808080", "roughness": 0.9},
                {"light": "point", "move": [0, 3, 0]}
            ], "move": [0, 1, 0], "turn": 90}
        ], "ambient": 0.5, "tonemapping": false}));
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        draw(&link, &content);
        sync_at(app.world_mut(), Instant::now());
        let stage = only_stage(&app);
        let world = app.world();
        assert_eq!(
            stage.nodes.len(),
            5,
            "an entity for each node, the group's among them"
        );
        let group = stage.nodes[1];
        for held in &stage.nodes[2..] {
            assert_eq!(world.get::<ChildOf>(*held).unwrap().parent(), group);
        }
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), stage.root);
        assert_eq!(
            world.get::<Transform>(stage.nodes[2]).unwrap().translation,
            Vec3::new(2.0, 0.0, 0.0),
            "a held node stands where it does inside its group"
        );
        // The two boxes of one size share a mesh and a material; the sphere has its own of each.
        let mesh = |entity: Entity| world.get::<Mesh3d>(entity).unwrap().0.id();
        let material = |entity: Entity| {
            world
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap()
                .0
                .id()
        };
        assert_eq!(mesh(stage.nodes[0]), mesh(stage.nodes[2]));
        assert_eq!(material(stage.nodes[0]), material(stage.nodes[2]));
        assert_ne!(mesh(stage.nodes[0]), mesh(stage.nodes[3]));
        assert_ne!(material(stage.nodes[0]), material(stage.nodes[3]));
        // The point light, and no neutral sun as the scene has a light of its own; the ground, which casts no shadow.
        assert!(world.get::<PointLight>(stage.nodes[4]).is_some());
        assert!(stage.suns.is_empty());
        let suns = world
            .get::<Children>(stage.root)
            .unwrap()
            .iter()
            .filter(|child| world.get::<DirectionalLight>(*child).is_some())
            .count();
        assert_eq!(suns, 0, "no neutral sun");
        let ground = stage.ground.expect("the neutral ground");
        assert!(world.get::<NotShadowCaster>(ground).is_some());
        // The camera's ambient light and tonemapping, as the scene says.
        assert_eq!(
            world.get::<AmbientLight>(stage.camera).unwrap().brightness,
            NEUTRAL_AMBIENT * 0.5
        );
        assert_eq!(
            *world.get::<Tonemapping>(stage.camera).unwrap(),
            Tonemapping::None
        );
        assert_eq!(
            *world.get::<DebandDither>(stage.camera).unwrap(),
            DebandDither::Disabled
        );
        let materials = app.world().resource::<Views>().solids.materials.len();
        assert_eq!(materials, 3, "the boxes', the sphere's and the ground's");
    }

    #[test]
    fn a_scene_without_lights_has_the_neutral_sun_casting_shadows_fitted_to_its_size_and_one_without_ground_has_none()
     {
        let content = |side: f64| {
            held(serde_json::json!({"nodes": [{"box": [side, side, side]}], "ground": false}))
        };
        let fitted = |side: f64| {
            let content = content(side);
            let mut app = bench(&content);
            let link = app.world_mut().resource_mut::<Views>().link(true);
            draw(&link, &content);
            sync_at(app.world_mut(), Instant::now());
            let stage = only_stage(&app);
            assert_eq!(stage.ground, None);
            assert_eq!(stage.suns.len(), 1, "the neutral sun");
            let world = app.world();
            let sun = world.get::<DirectionalLight>(stage.suns[0]).unwrap();
            assert!(sun.shadow_maps_enabled);
            assert_eq!(sun.illuminance, NEUTRAL_SUN_LUX);
            let config = world.get::<CascadeShadowConfig>(stage.suns[0]).unwrap();
            (
                config.minimum_distance,
                config.bounds.clone(),
                sun.shadow_depth_bias,
            )
        };
        // A box of 10 cm and one of 100 m: the same cascade, at a thousandth of the size.
        let (near, far, bias) = fitted(0.1);
        let (big_near, big_far, big_bias) = fitted(100.0);
        assert_eq!((far.len(), big_far.len()), (1, 1), "one cascade");
        let close = |small: f32, big: f32| (big / small / 1000.0 - 1.0).abs() < 1e-3;
        assert!(close(near, big_near), "{near} {big_near}");
        assert!(close(far[0], big_far[0]), "{far:?} {big_far:?}");
        assert!(close(bias, big_bias), "{bias} {big_bias}");
        // The cascade holds the box, seen from the camera that frames it.
        let pose = scene::pose(
            &CameraAt::default(),
            Some([[-0.05; 3], [0.05; 3]]),
            64.0 / 48.0,
        );
        let away = pose.distance as f32;
        assert!(
            near < away - 0.0866 && far[0] > away + 0.0866,
            "{near} {far:?} {away}"
        );
    }

    #[test]
    fn a_models_own_lights_stay_on_the_instances_that_load_them_on_the_stages_layer_casting_shadows_as_asked()
     {
        // Three nodes of models that each hold a sun and a point light: the first loads them, the second loads them
        // casting shadows, and the third does not load them.
        let mut content = scene_content(
            &[
                ("a", [0.0; 3]),
                ("b", [2.0, 0.0, 0.0]),
                ("c", [4.0, 0.0, 0.0]),
            ],
            true,
        );
        let HeldContent::Scene { nodes, models, .. } = &mut content else {
            unreachable!()
        };
        nodes[0].lights = Some(ModelLights::Load(true));
        nodes[1].lights = Some(ModelLights::With(ModelLightsWith {
            shadows: Some(true),
        }));
        for facts in models.values_mut() {
            facts.suns = 1;
            facts.point_lights = 1;
        }
        let mut app = bench(&content);
        app.add_plugins(HierarchyPropagatePlugin::<RenderLayers>::new(PostUpdate));
        let link = app.world_mut().resource_mut::<Views>().link(true);
        draw(&link, &content);
        sync_at(app.world_mut(), Instant::now());
        let stage = only_stage(&app);
        assert!(
            stage.suns.is_empty(),
            "no neutral sun, as the models whose lights load hold lights"
        );
        // Each instance as the loader spawns it: a node, and under it the node's sun and point light, which cast no
        // shadows.
        let instances: Vec<(Entity, Option<bool>)> = stage
            .models
            .iter()
            .map(|model| (model.instance, model.lights))
            .collect();
        assert_eq!(
            instances
                .iter()
                .map(|(_, loads)| *loads)
                .collect::<Vec<_>>(),
            [Some(false), Some(true), None]
        );
        let world = app.world_mut();
        let lights: Vec<[Entity; 2]> = instances
            .iter()
            .map(|(instance, _)| {
                let node = world.spawn((Transform::default(), ChildOf(*instance))).id();
                let sun = world
                    .spawn((DirectionalLight::default(), ChildOf(node)))
                    .id();
                let lamp = world.spawn((PointLight::default(), ChildOf(node))).id();
                [sun, lamp]
            })
            .collect();
        world.resource_scope(|world, mut views: Mut<Views>| {
            model_lights(world, &mut views.stages[0]);
        });
        app.world_mut().run_schedule(PostUpdate);
        let stage = only_stage(&app);
        let world = app.world();
        // The third instance's lights are gone, its node stays.
        for light in lights[2] {
            assert!(world.get_entity(light).is_err());
        }
        assert!(world.get::<Children>(instances[2].0).is_some());
        // The first's cast no shadows, the second's do, its sun fitted to the scene as the scene's own suns are.
        let [sun, lamp] = lights[0];
        assert!(
            !world
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        );
        assert!(!world.get::<PointLight>(lamp).unwrap().shadow_maps_enabled);
        let [sun, lamp] = lights[1];
        assert!(
            world
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_maps_enabled
        );
        assert!(world.get::<PointLight>(lamp).unwrap().shadow_maps_enabled);
        assert_eq!(stage.suns, [sun]);
        let HeldContent::Scene { bounds, .. } = &content else {
            unreachable!()
        };
        let (fitted, bias) = cascades(*bounds, &stage.pose.unwrap()).unwrap();
        let config = world.get::<CascadeShadowConfig>(sun).unwrap();
        assert_eq!(
            (config.minimum_distance, &config.bounds),
            (fitted.minimum_distance, &fitted.bounds)
        );
        assert_eq!(
            world
                .get::<DirectionalLight>(sun)
                .unwrap()
                .shadow_depth_bias,
            bias
        );
        // Both kept on the stage's layer, as its camera is, and no other.
        let layers = world.get::<RenderLayers>(stage.camera).unwrap();
        for light in lights[0].into_iter().chain(lights[1]) {
            assert_eq!(world.get::<RenderLayers>(light), Some(layers));
        }
        assert_ne!(layers, &RenderLayers::layer(0));
    }

    #[test]
    fn a_change_of_where_a_groups_nodes_stand_moves_them_in_place_and_a_change_of_their_look_builds_the_stage_anew()
     {
        let rig = |at: f64, color: &str, ambient: f64| {
            held(serde_json::json!({"nodes": [
                {"group": [{"box": [1, 1, 1], "color": color}, {"light": "spot", "move": [0, 3, 0], "aim": [at, 0, 0]}],
                 "move": [at, 0, 0]}
            ], "ambient": ambient}))
        };
        let content = rig(0.0, "red", 1.0);
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        draw(&link, &content);
        sync_at(app.world_mut(), Instant::now());
        let first = only_stage(&app).nodes.clone();
        let ground = only_stage(&app).ground.unwrap();
        let at =
            |app: &App, entity: Entity| app.world().get::<Transform>(entity).unwrap().translation;
        let ground_at = at(&app, ground);
        // The ambient light alone: the camera's, and nothing of the stage.
        let dimmer = rig(0.0, "red", 0.25);
        assert_eq!(build_change(&content, &dimmer), Build::Same);
        draw(&link, &dimmer);
        sync_at(app.world_mut(), Instant::now());
        assert_eq!(only_stage(&app).nodes, first);
        assert_eq!(
            app.world()
                .get::<AmbientLight>(only_stage(&app).camera)
                .unwrap()
                .brightness,
            NEUTRAL_AMBIENT * 0.25
        );
        // The group moves, and its spot light aims elsewhere: the same entities, the group and the ground moved.
        let moved = rig(4.0, "red", 0.25);
        assert_eq!(build_change(&dimmer, &moved), Build::Moved);
        draw(&link, &moved);
        sync_at(app.world_mut(), Instant::now());
        assert_eq!(only_stage(&app).nodes, first);
        assert_eq!(at(&app, first[0]), Vec3::new(4.0, 0.0, 0.0));
        assert_eq!(at(&app, ground).x, ground_at.x + 4.0);
        let spot = app.world().get::<Transform>(first[2]).unwrap();
        let shines = spot.rotation * Vec3::NEG_Z;
        assert!(
            (shines - Vec3::new(4.0, -3.0, 0.0).normalize()).length() < 1e-5,
            "{shines}"
        );
        // A colour changes: the stage is built anew.
        let blue = rig(4.0, "blue", 0.25);
        assert_eq!(build_change(&moved, &blue), Build::New);
        draw(&link, &blue);
        sync_at(app.world_mut(), Instant::now());
        let rebuilt = only_stage(&app).nodes.clone();
        assert!(rebuilt.iter().all(|entity| !first.contains(entity)));
        assert!(
            first
                .iter()
                .all(|entity| app.world().get_entity(*entity).is_err())
        );
    }

    #[test]
    fn the_meshes_and_materials_go_once_no_stage_holds_them() {
        let content = held(serde_json::json!({"nodes": [{"cone": [1, 2], "color": "green"}]}));
        let mut app = bench(&content);
        let window = app.world_mut().resource_mut::<Views>().link(true);
        let picture = app.world_mut().resource_mut::<Views>().link(false);
        draw(&window, &content);
        draw(&picture, &content);
        sync_at(app.world_mut(), Instant::now());
        let solids = |app: &App| {
            let views = app.world().resource::<Views>();
            (views.solids.meshes.len(), views.solids.materials.len())
        };
        // The cone's mesh and material, the ground's, shared by the two stages.
        assert_eq!(solids(&app), (2, 2));
        drop(picture);
        sync_at(app.world_mut(), Instant::now());
        assert_eq!(solids(&app), (2, 2), "the window's stage holds them still");
        app.world_mut()
            .resource_mut::<Boards>()
            .remove_item(&id("s1"), &id("plan"), &id("view"))
            .unwrap();
        sync_at(app.world_mut(), Instant::now());
        assert_eq!(solids(&app), (0, 0));
    }

    #[test]
    fn a_light_aims_from_where_it_stands_and_one_that_does_not_shines_as_its_kind_does_turned_by_its_turn()
     {
        let node = |wire: serde_json::Value| -> SceneNode { serde_json::from_value(wire).unwrap() };
        let shines = |wire: serde_json::Value| node_transform(&node(wire)).rotation * Vec3::NEG_Z;
        let near = |one: Vec3, other: Vec3| (one - other).length() < 1e-5;
        assert!(near(
            shines(serde_json::json!({"light": "spot", "move": [0, 2, 0], "aim": [2, 0, 0]})),
            Vec3::new(1.0, -1.0, 0.0).normalize()
        ));
        assert!(near(
            shines(serde_json::json!({"light": "spot"})),
            Vec3::NEG_Y
        ));
        assert!(near(
            shines(serde_json::json!({"light": "spot", "turn": [0, 0, 90]})),
            Vec3::X
        ));
        let neutral = -point(scene::from_angles(scene::SUN_YAW, scene::SUN_ELEVATION));
        assert!(near(shines(serde_json::json!({"light": "sun"})), neutral));
        // A solid is turned by its turn alone.
        let turned = node_transform(&node(serde_json::json!({"box": [1, 1, 1], "turn": 90})));
        assert!(near(turned.rotation * Vec3::X, Vec3::NEG_Z));
    }

    #[test]
    fn a_pass_gets_the_picking_of_the_scene_its_stage_built_and_none_for_one_it_must_build_anew() {
        let content = held(serde_json::json!({"nodes": [{"id": "a", "box": [1, 1, 1]}]}));
        let link = Link::default();
        show_ready(&link, key(), &content, crate::picks::Picking::default());
        let picking_of = |content: &HeldContent| {
            want(
                &link,
                key(),
                (content, CameraAt::default(), None),
                [8, 8],
                [0; 3],
                true,
            )
            .1
        };
        let moved =
            held(serde_json::json!({"nodes": [{"id": "a", "box": [1, 1, 1], "move": [1, 0, 0]}]}));
        let another = held(serde_json::json!({"nodes": [{"id": "a", "sphere": 1}]}));
        let behind = held(
            serde_json::json!({"nodes": [{"id": "a", "box": [1, 1, 1]}], "background": "#102030"}),
        );
        assert!(picking_of(&content).is_some(), "the scene the stage built");
        assert!(
            picking_of(&behind).is_some(),
            "a change of what stands nowhere in the scene keeps its surfaces"
        );
        assert!(
            picking_of(&moved).is_none(),
            "a node moved: the stage places it anew, and the picking with it, in its next sync"
        );
        assert!(
            picking_of(&another).is_none(),
            "a scene the stage builds anew"
        );
    }

    /// The view of `content`, a scene whose camera gives every number, as a pass of 64 by 48 pixels drew it once its
    /// stage on the [`bench`] was built: with what a click on it hits.
    fn built_view(content: &HeldContent) -> (App, crate::picks::View) {
        let HeldContent::Scene {
            camera: Some(given),
            ..
        } = content
        else {
            panic!("a scene with a camera")
        };
        let camera = given.at(|_| None);
        let pixels = [64, 48];
        let mut app = bench(content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        draw_item(&link, &key(), content, pixels, camera);
        sync_at(app.world_mut(), Instant::now());
        let (_, picking) = want(
            &link,
            key(),
            (content, camera, None),
            pixels,
            [32, 48, 64],
            true,
        );
        let view = crate::picks::View {
            place: egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(64.0, 48.0)),
            pixels,
            pose: pose_of(content, &camera, pixels).unwrap(),
            picking,
        };
        (app, view)
    }

    /// Whether two points are the same to within a tenth of a millimetre, as f32's steps are at a few metres.
    fn near(one: Vec3, other: Vec3) -> bool {
        (one - other).length() < 1e-4
    }

    #[test]
    fn a_click_through_the_middle_of_a_view_hits_the_box_there_with_its_normal_its_node_and_the_point_in_its_space()
     {
        // A box of 2 metres a side, standing on the ground, seen level from +z.
        let content = held(serde_json::json!({
            "nodes": [{"id": "crate", "box": [1, 1, 1], "scale": 2, "move": [0, 1, 0]}],
            "camera": {"yaw": 0, "pitch": 0, "distance": 6, "target": [0, 1, 0]}
        }));
        let (app, view) = built_view(&content);
        let stage = only_stage(&app);
        assert_eq!(
            app.world().get::<NodeId>(stage.nodes[0]),
            Some(&NodeId(id("crate"))),
            "the node's entity carries its id"
        );
        assert!(
            app.world().get::<NodeId>(stage.ground.unwrap()).is_none(),
            "the ground is no node"
        );

        let hit = view.hit_at(view.place.center()).expect("the box is hit");

        assert!(near(hit.point, Vec3::new(0.0, 1.0, 1.0)), "{hit:?}");
        assert!((hit.distance - 5.0).abs() < 1e-4, "{hit:?}");
        assert!(near(hit.normal, Vec3::Z), "{hit:?}");
        let (point, picked) = hit.sent();
        assert_eq!(point, Point::Scene([0.0, 1.0, 1.0]));
        assert_eq!(picked.node, Some(id("crate")));
        assert_eq!(
            picked.at,
            Some([0.0, 0.0, 0.5]),
            "the point in the box's own space, its move and its scale undone"
        );
        assert_eq!(picked.normal, [0.0, 0.0, 1.0]);
        assert_eq!(picked.mesh, None, "a solid is no model's mesh");
        // Past the box's edge, at the view's top, the click hits nothing: the background.
        assert!(
            view.hit_at(view.place.center_top() + egui::vec2(0.0, 0.5))
                .is_none()
        );
        // Beside the view, nothing either.
        assert!(view.hit_at(view.place.min - egui::vec2(1.0, 1.0)).is_none());
    }

    #[test]
    fn a_solid_without_an_id_names_the_group_round_it_and_the_ground_names_no_node() {
        let content = held(serde_json::json!({
            "nodes": [{"id": "shelf", "move": [0, 1, 0], "group": [{"box": [1, 1, 1], "move": [0, 0, 1]}]}],
            "camera": {"yaw": 0, "pitch": 0, "distance": 6, "target": [0, 1, 1]}
        }));
        let (_app, view) = built_view(&content);

        let (point, picked) = view.hit_at(view.place.center()).expect("the box").sent();
        assert_eq!(point, Point::Scene([0.0, 1.0, 1.5]));
        assert_eq!(
            picked.node,
            Some(id("shelf")),
            "the innermost node with an id"
        );
        assert_eq!(picked.at, Some([0.0, 0.0, 1.5]), "in the group's space");

        // Looking down at the ground beside the box: a point and a normal, and no node.
        let content = held(serde_json::json!({
            "nodes": [{"id": "crate", "box": [1, 1, 1], "move": [0, 0.5, 0]}],
            "camera": {"yaw": 0, "pitch": 60, "distance": 4, "target": [1.5, 0, 0]}
        }));
        let (_app, view) = built_view(&content);

        let hit = view.hit_at(view.place.center()).expect("the ground");
        assert!(near(hit.point, Vec3::new(1.5, 0.0, 0.0)), "{hit:?}");
        let (_, picked) = hit.sent();
        assert_eq!(picked.node, None);
        assert_eq!(picked.at, None, "no node, no point in its space");
        assert_eq!(picked.normal, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn a_plane_on_the_ground_is_drawn_over_it_and_a_click_anywhere_on_it_hits_it_not_the_ground() {
        // A rug at the scene's lowest point, where the ground lies, seen at a slant.
        let content = held(serde_json::json!({
            "nodes": [{"id": "rug", "plane": [2, 2]}],
            "camera": {"yaw": 20, "pitch": 35, "distance": 5, "target": [0, 0, 0]}
        }));
        let (app, view) = built_view(&content);
        let (world, stage) = (app.world(), only_stage(&app));
        // The ground drawn a thousandth of the scene's radius under the rug, where a ray hits it.
        let ground = stage.ground.expect("the ground");
        let sink = GROUND_SINK as f32 * 2_f32.sqrt();
        let lies = world.get::<Transform>(ground).unwrap().translation;
        assert!(near(lies, Vec3::new(0.0, -sink, 0.0)), "{lies}");
        let Sunk(sunk) = *world.get::<Sunk>(ground).unwrap();
        assert!((sunk - sink).abs() < 1e-7, "{sunk} {sink}");
        let picking = view.picking.as_ref().expect("the picking");
        let (surface, picked_sink) = picking.ground.expect("the ground's surface");
        assert_eq!(picked_sink, sunk);
        let picked = picking.surfaces[surface].to_scene.translation;
        assert!(
            near(picked.into(), lies),
            "picked at {picked}, drawn at {lies}"
        );

        // Each pixel's centre over the rug hits the rug, and the ground only past it.
        let (mut on_rug, mut on_ground) = (0, 0);
        for x in 0..view.pixels[0] {
            for y in 0..view.pixels[1] {
                let spot = view.place.min + egui::vec2(x as f32 + 0.5, y as f32 + 0.5);
                let Some(hit) = view.hit_at(spot) else {
                    continue;
                };
                let (across, along) = (hit.point.x.abs(), hit.point.z.abs());
                match hit.node {
                    Some((node, _)) => {
                        assert_eq!(node, id("rug"));
                        on_rug += 1;
                    }
                    None => {
                        assert!(
                            across > 0.999 || along > 0.999,
                            "{spot:?} hit the ground under the rug, at {:?}",
                            hit.point
                        );
                        // Within what 32-bit floats tell apart some metres off, far under the 0.001 a point is sent at.
                        assert!(
                            hit.point.y.abs() < 1e-4,
                            "at the ground's height: {:?}",
                            hit.point
                        );
                        on_ground += 1;
                    }
                }
            }
        }
        assert!(
            on_rug > 100 && on_ground > 100,
            "{on_rug} on the rug, {on_ground} on the ground"
        );

        // A rug a centimetre under a ground the scene lays at 0 is under it: the ground is hit there.
        let content = held(serde_json::json!({
            "nodes": [{"id": "rug", "plane": [2, 2], "move": [0, -0.01, 0]}],
            "ground": {"y": 0},
            "camera": {"yaw": 20, "pitch": 35, "distance": 5, "target": [0, 0, 0]}
        }));
        let (_app, view) = built_view(&content);
        let hit = view.hit_at(view.place.center()).expect("the ground");
        assert_eq!(hit.node, None, "{hit:?}");
    }

    #[test]
    fn a_pin_shows_where_its_point_does_and_hides_behind_a_box_behind_the_camera_or_in_a_node_gone()
    {
        let content = held(serde_json::json!({
            "nodes": [{"id": "crate", "box": [1, 1, 1], "move": [0, 0.5, 0]}],
            "camera": {"yaw": 0, "pitch": 0, "distance": 5, "target": [0, 0.5, 0]}
        }));
        let (_app, view) = built_view(&content);

        let pins = view.pins(&[
            // On the box's front face, in its space: shown, where the middle of the view is.
            ([0.0, 0.0, 0.5], Some(id("crate"))),
            // On its back face, behind it.
            ([0.0, 0.0, -0.5], Some(id("crate"))),
            // Beside it, in the scene's space: shown, to the right of the middle.
            ([1.5, 0.5, 0.0], None),
            // Behind the camera.
            ([0.0, 0.5, 8.0], None),
            // In a node the scene has not.
            ([0.0, 0.0, 0.5], Some(id("gone"))),
            // Half a millimetre inside the front face, as a point rounded to 0.001 may be: shown, within the tolerance.
            ([0.0, 0.0, 0.4995], Some(id("crate"))),
        ]);

        let middle = view.place.center();
        let shown = |pin: Option<egui::Pos2>| pin.expect("shown");
        assert!((shown(pins[0]) - middle).length() < 1e-3, "{pins:?}");
        assert_eq!(pins[1], None, "hidden by the box in front of it");
        assert!(
            shown(pins[2]).x > middle.x && (shown(pins[2]).y - middle.y).abs() < 1e-3,
            "{pins:?}"
        );
        assert_eq!(pins[3], None, "behind the camera");
        assert_eq!(pins[4], None, "no node of that id");
        assert!((shown(pins[5]) - middle).length() < 1e-3, "{pins:?}");
        // Off the view, past its edge.
        assert_eq!(view.pins(&[([40.0, 0.5, 0.0], None)]), [None]);
    }

    /// A pass of the context of `link` draws `content` as the scene of [`key`], its nodes moved as `moves` says, and
    /// the stages sync.
    fn pass_moved(app: &mut App, link: &Link, content: &HeldContent, moves: Option<Moves>) {
        want(
            link,
            key(),
            (content, CameraAt::default(), moves),
            [64, 48],
            [0; 3],
            true,
        );
        sync_at(app.world_mut(), Instant::now());
    }

    #[test]
    fn what_the_board_moves_moves_nodes_and_lights_in_place_and_the_picking_with_them_and_rests_when_it_stays()
     {
        let content = held(serde_json::json!({"nodes": [
            {"group": [{"id": "crate", "box": [1, 1, 1]}], "id": "cart"},
            {"light": "point", "id": "lamp", "move": [0, 3, 0], "color": "#00ff00"}
        ], "ground": false}));
        let HeldContent::Scene { nodes, .. } = &content else {
            unreachable!()
        };
        let rest: Vec<NodeMove> = {
            let mut rest = Vec::new();
            scene::walk_nodes(nodes, &mut |node| rest.push(NodeMove::rest(node)));
            rest
        };
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        pass_moved(&mut app, &link, &content, None);
        let before = Arc::clone(only_stage(&app).picking.as_ref().expect("built"));
        let (cart, lamp) = (only_stage(&app).nodes[0], only_stage(&app).nodes[2]);
        let crate_at = |app: &App| {
            let picking = only_stage(app).picking.clone().unwrap();
            let (_, frame) = picking
                .nodes
                .iter()
                .find(|(id, _)| id.as_str() == "crate")
                .cloned()
                .expect("the crate");
            (Vec3::from(frame.translation), picking)
        };
        assert!(near(crate_at(&app).0, Vec3::ZERO));

        // The cart moved and turned, the lamp brighter and red.
        let mut moved = rest.clone();
        moved[0].at = [2.0, 0.0, 0.0];
        moved[0].turn = [0.0, 90.0, 0.0];
        moved[2].strength = 2.0;
        moved[2].color = Some([255, 0, 0]);
        pass_moved(&mut app, &link, &content, Some(Moves(moved.clone())));
        let world = app.world();
        let placed = world.get::<Transform>(cart).unwrap();
        assert!(near(placed.translation, Vec3::new(2.0, 0.0, 0.0)));
        assert!(
            near(placed.rotation * Vec3::X, Vec3::NEG_Z),
            "turned 90 degrees about y"
        );
        let light = world.get::<PointLight>(lamp).unwrap();
        assert_eq!(light.intensity, NEUTRAL_LAMP_LUMENS * 2.0);
        assert_eq!(light.color, Color::srgb_u8(255, 0, 0));
        let (at, picking) = crate_at(&app);
        assert!(near(at, Vec3::new(2.0, 0.0, 0.0)), "{at}");
        assert!(
            Arc::ptr_eq(&picking.surfaces[0].mesh, &before.surfaces[0].mesh),
            "the same copy of the mesh, placed anew"
        );
        assert!(near(
            Vec3::from(picking.surfaces[0].to_scene.translation),
            Vec3::new(2.0, 0.0, 0.0)
        ));
        assert_eq!(
            app.world().resource::<Views>().stages[0].progress.settle,
            SETTLE_FRAMES - 1,
            "its camera rendered the move, and settles"
        );
        // The same again changes nothing: the camera settles, and the picking stays the one it has.
        for _ in 0..=SETTLE_FRAMES {
            pass_moved(&mut app, &link, &content, Some(Moves(moved.clone())));
        }
        assert_eq!(only_stage(&app).progress.settle, 0, "at rest");
        assert!(Arc::ptr_eq(&crate_at(&app).1, &picking));
        // Back to the scene as put: the lamp its own colour and strength again.
        pass_moved(&mut app, &link, &content, None);
        let world = app.world();
        assert!(near(
            world.get::<Transform>(cart).unwrap().translation,
            Vec3::ZERO
        ));
        let light = world.get::<PointLight>(lamp).unwrap();
        assert_eq!(
            (light.intensity, light.color),
            (NEUTRAL_LAMP_LUMENS, Color::srgb_u8(0, 255, 0))
        );
        assert!(near(crate_at(&app).0, Vec3::ZERO));
    }

    #[test]
    fn a_drag_carries_a_move_into_the_space_of_the_nodes_parent_as_the_board_moves_it() {
        let content = held(serde_json::json!({"nodes": [
            {"group": [{"id": "crate", "box": [1, 1, 1], "move": ["x", "y", "z"]}], "id": "cart",
             "move": [5, 0, 0], "scale": 2}
        ]}));
        let HeldContent::Scene { nodes, .. } = &content else {
            unreachable!()
        };
        let inner = &nodes[0].held()[0];
        let frame = parent_frame(nodes, None, inner).unwrap();
        assert!(near(
            Vec3::from(frame.translation),
            Vec3::new(5.0, 0.0, 0.0)
        ));
        assert!(near(frame.matrix3 * Vec3::X, Vec3::new(2.0, 0.0, 0.0)));
        let mut moved = vec![NodeMove::rest(&nodes[0]), NodeMove::rest(inner)];
        moved[0].at = [0.0, 1.0, 0.0];
        let frame = parent_frame(nodes, Some(&Moves(moved)), inner).unwrap();
        assert!(near(
            Vec3::from(frame.translation),
            Vec3::new(0.0, 1.0, 0.0)
        ));
        assert_eq!(
            parent_frame(nodes, None, &nodes[0]),
            Some(Affine3A::IDENTITY)
        );
    }

    #[test]
    fn an_animation_is_seeked_paused_to_its_time_round_its_length_and_poses_its_joint_there() {
        use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve};
        use bevy::animation::{AnimatedBy, AnimationPlugin, AnimationTargetId, animated_field};
        let content = held(serde_json::json!({"nodes": [{"box": [1, 1, 1]}]}));
        let mut app = bench(&content);
        app.add_plugins((bevy::time::TimePlugin, AnimationPlugin));
        let link = app.world_mut().resource_mut::<Views>().link(true);
        pass_moved(&mut app, &link, &content, None);
        // A joint of a model, as the glTF loader spawns one: under an animation player, which plays a clip that
        // moves it 2 metres along x in 2 seconds.
        let name = Name::new("joint");
        let target = AnimationTargetId::from_name(&name);
        let mut clip = AnimationClip::default();
        clip.add_curve_to_target(
            target,
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                AnimatableKeyframeCurve::new([(0.0, Vec3::ZERO), (2.0, Vec3::new(2.0, 0.0, 0.0))])
                    .unwrap(),
            ),
        );
        let clip = app
            .world_mut()
            .resource_mut::<Assets<AnimationClip>>()
            .add(clip);
        let (graph, index) = AnimationGraph::from_clip(clip.clone());
        let graph = app
            .world_mut()
            .resource_mut::<Assets<AnimationGraph>>()
            .add(graph);
        let mut player = AnimationPlayer::default();
        player.play(index).pause();
        let player = app
            .world_mut()
            .spawn((player, AnimationGraphHandle(graph)))
            .id();
        let joint = app
            .world_mut()
            .spawn((name, target, AnimatedBy(player), Transform::default()))
            .id();
        // The graph is threaded in the frame after it came.
        app.update();
        let HeldContent::Scene { nodes, .. } = &content else {
            unreachable!()
        };
        let mut pose_at = |seconds: f64| -> (bool, Vec3) {
            let mut views = app.world_mut().remove_resource::<Views>().unwrap();
            let stage = &mut views.stages[0];
            if stage.playing.is_empty() {
                stage.playing.push(Playing {
                    node: 0,
                    players: vec![player],
                    clip: clip.clone(),
                    index,
                    seconds: None,
                });
            }
            stage.moves = Some(Arc::new(Moves(vec![NodeMove {
                seconds: Some(seconds),
                ..NodeMove::rest(&nodes[0])
            }])));
            let sought = seek(app.world_mut(), stage);
            app.world_mut().insert_resource(views);
            app.update();
            (
                sought,
                app.world().get::<Transform>(joint).unwrap().translation,
            )
        };
        for (seconds, x) in [(0.5, 0.5), (1.5, 1.5), (3.0, 1.0), (-0.5, 1.5), (0.0, 0.0)] {
            let (sought, at) = pose_at(seconds);
            assert!(sought, "{seconds}");
            assert!(near(at, Vec3::new(x, 0.0, 0.0)), "at {seconds} s: {at}");
        }
        // The same time again seeks nothing, and the pose holds, paused, as the frames go on.
        let (sought, at) = pose_at(0.0);
        assert!(!sought && near(at, Vec3::ZERO));
        app.update();
        assert!(near(
            app.world().get::<Transform>(joint).unwrap().translation,
            Vec3::ZERO
        ));
    }

    #[test]
    fn a_put_that_moves_a_node_places_the_grounds_picking_where_the_ground_now_lies() {
        let content = held(
            serde_json::json!({"nodes": [{"id": "crate", "box": [1, 1, 1], "move": [0, 0.5, 0]}]}),
        );
        let moved = held(
            serde_json::json!({"nodes": [{"id": "crate", "box": [1, 1, 1], "move": [10, 0.5, 0]}]}),
        );
        assert_eq!(build_change(&content, &moved), Build::Moved);
        let mut app = bench(&content);
        let link = app.world_mut().resource_mut::<Views>().link(true);
        pass_moved(&mut app, &link, &content, None);
        pass_moved(&mut app, &link, &content, None);
        pass_moved(&mut app, &link, &moved, None);
        pass_moved(&mut app, &link, &moved, None);
        let stage = only_stage(&app);
        let ground = stage.ground.expect("a ground");
        let lies = app.world().get::<Transform>(ground).unwrap().translation;
        let Sunk(sink) = *app.world().get::<Sunk>(ground).unwrap();
        assert!(
            sink > 0.0 && near(lies, Vec3::new(10.0, -sink, 0.0)),
            "{lies}"
        );
        let picking = stage.picking.clone().expect("picking");
        let surface = picking
            .surfaces
            .iter()
            .find(|surface| surface.node.is_none())
            .expect("the ground's surface");
        let picked = Vec3::from(surface.to_scene.translation);
        assert!(
            near(lies, picked),
            "the ground lies at {lies}, its picking at {picked}"
        );
    }

    #[test]
    fn a_view_drawn_before_another_changed_the_values_its_nodes_name_moves_them_in_the_same_frame()
    {
        let content = held(serde_json::json!({"nodes": [
            {"box": [1, 1, 1], "move": ["x", 0, "z"], "turn": "spin", "scale": "big"},
            {"group": [{"light": "point", "strength": "glow"}], "scale": [1, "tall", 1]}
        ]}));
        let HeldContent::Scene { nodes, .. } = &content else {
            unreachable!()
        };
        let mut rest = Vec::new();
        scene::walk_nodes(nodes, &mut |node| rest.push(NodeMove::rest(node)));
        let link = Link::default();
        want(
            &link,
            key(),
            (&content, CameraAt::default(), Some(Moves(rest.clone()))),
            [64, 48],
            [0; 3],
            true,
        );
        let changed = State::from([
            (id("x"), StateValue::Number(2.0)),
            (id("z"), StateValue::Number(-1.0)),
            (id("spin"), StateValue::Number(90.0)),
            (id("big"), StateValue::Number(0.0)),
            (id("tall"), StateValue::Number(3.0)),
            (id("glow"), StateValue::Number(-1.0)),
            (id("other"), StateValue::Number(5.0)),
        ]);

        follow(&link, &changed);

        let seen = link.lock().unwrap();
        let moves = seen.wanted[0].moves.as_deref().expect("its moves");
        assert_eq!(moves.0[0].at, [2.0, 0.0, -1.0]);
        assert_eq!(
            moves.0[0].turn,
            [0.0, 90.0, 0.0],
            "a number turns it about y"
        );
        assert_eq!(
            moves.0[0].scale,
            [scene::MIN_SCENE_SCALE; 3],
            "one name scales it along each axis, held to the least scale"
        );
        assert_eq!(moves.0[1].scale, [1.0, 3.0, 1.0]);
        assert_eq!(moves.0[2].strength, 0.0, "a strength held at least 0");
        assert_eq!(
            moves.0[2].at, rest[2].at,
            "what names nothing the pass changed stands"
        );
    }

    #[test]
    fn an_animation_whose_clip_is_not_there_is_sought_again_each_frame_its_stage_busy_until_it_is()
    {
        use bevy::animation::animation_curves::{AnimatableCurve, AnimatableKeyframeCurve};
        use bevy::animation::{AnimationPlugin, AnimationTargetId, animated_field};
        let content = held(serde_json::json!({"nodes": [{"box": [1, 1, 1]}]}));
        let HeldContent::Scene { nodes, .. } = &content else {
            unreachable!()
        };
        let mut app = bench(&content);
        app.add_plugins((bevy::time::TimePlugin, AnimationPlugin));
        let link = app.world_mut().resource_mut::<Views>().link(true);
        let at = |seconds: f64| {
            Some(Moves(vec![NodeMove {
                seconds: Some(seconds),
                ..NodeMove::rest(&nodes[0])
            }]))
        };
        pass_moved(&mut app, &link, &content, at(2.5));
        // A clip of a second that is not there yet.
        let clip = app
            .world()
            .resource::<Assets<AnimationClip>>()
            .reserve_handle();
        app.world_mut().resource_mut::<Views>().stages[0]
            .playing
            .push(Playing {
                node: 0,
                players: Vec::new(),
                clip: clip.clone(),
                index: AnimationNodeIndex::new(0),
                seconds: None,
            });
        let mut views = app.world_mut().remove_resource::<Views>().unwrap();
        let sought = seek(app.world_mut(), &mut views.stages[0]);
        assert!(
            !sought && views.stages[0].playing[0].seconds.is_none(),
            "not sought without its length"
        );
        app.world_mut().insert_resource(views);
        for _ in 0..=SETTLE_FRAMES {
            pass_moved(&mut app, &link, &content, at(2.5));
            let stage = only_stage(&app);
            assert_eq!(
                stage.playing[0].seconds, None,
                "no time noted while its length is unknown"
            );
            assert!(stage.progress.settle > 0, "it keeps its stage busy");
        }
        let mut whole = AnimationClip::default();
        whole.add_curve_to_target(
            AnimationTargetId::from_name(&Name::new("joint")),
            AnimatableCurve::new(
                animated_field!(Transform::translation),
                AnimatableKeyframeCurve::new([(0.0, Vec3::ZERO), (1.0, Vec3::X)]).unwrap(),
            ),
        );
        app.world_mut()
            .resource_mut::<Assets<AnimationClip>>()
            .insert(&clip, whole)
            .unwrap();
        for _ in 0..=SETTLE_FRAMES {
            pass_moved(&mut app, &link, &content, at(2.5));
        }
        let stage = only_stage(&app);
        assert_eq!(
            stage.playing[0].seconds,
            Some(2.5),
            "sought once its length is known"
        );
        assert_eq!(stage.progress.settle, 0, "and at rest");
    }
}
