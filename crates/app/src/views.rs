//! 3D views (canvas #22): each `scene` item a pass draws gets a stage of its own, rendered off screen into an image
//! that the pass paints at the item's place.
//!
//! - A stage is a root entity on a render layer of its own, which it hands down to all it holds as they spawn
//!   (`Propagate<RenderLayers>`): an entity for each node, under its group's, a group's holding its nodes; a glTF
//!   instance of each model, loaded from the canvas's store through the asset source `store` ([`register_source`]);
//!   each solid of a mesh and a material that every stage shares, one for each shape and size and one for each colour
//!   and surface; the scene's lights, or the neutral sun when it has none; and the ground, which receives shadows and
//!   casts none. Beside it, a 3D camera on the same layer renders into an image of the item's size in pixels, before
//!   the egui cameras that paint it (order -1), with 4x MSAA, the scene's ambient light and its tonemapping. Lights
//!   filter by layer, so stages never light each other: point and spot lights as the CPU clusters them, which
//!   [`cluster_by_layer`] asks for, as Bevy 0.20's GPU clustering hands every camera every one.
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
//!   frame. A snapshot poses its own stages from its page's values, or each moment's, and the window's stay as they
//!   are.
//! - A change of a node's `move`, `turn` or `scale`, or of a light's `aim`, any node's inside its groups, moves its
//!   entity in place, and the ground with what the scene shows, and nothing loads again. A change of the ambient
//!   light, the tonemapping, the background or the camera changes the camera alone. Any other change, and a change of
//!   theme, which shades the colours a scene names, builds the stage anew: its camera stays idle while the new models
//!   load, and the pass draws the last picture meanwhile, unless the image was made anew at another size, which leaves
//!   it blank, "loading".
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
//! - The scenes the passes of a frame drew are staged first, then the stages of the window whose item, board or
//!   session went, or that it has not drawn for [`KEPT_FOR`], go; then, while the window keeps more than
//!   [`KEPT_STAGES`] stages or more than [`KEPT_PIXELS`] pixels in their images, the one it drew longest ago goes. A
//!   stage drawn in a frame never goes in it, even past a cap. A picture's stages count for neither cap: they go with
//!   the picture, whose link goes with its loader.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use bevy::app::{HierarchyPropagatePlugin, Propagate, PropagateSet};
use bevy::asset::io::{
    AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, Reader, VecReader,
};
use bevy::asset::{LoadState, RecursiveDependencyLoadState, RenderAssetUsages};
use bevy::camera::visibility::{RenderLayers, VisibilitySystems};
use bevy::camera::{CameraUpdateSystems, ClearColorConfig, ImageRenderTarget, RenderTarget};
use bevy::diagnostic::FrameCount;
use bevy::ecs::schedule::{IntoScheduleConfigs, ScheduleConfigs};
use bevy::ecs::system::ScheduleSystem;
use bevy::gltf::{GltfAssetLabel, GltfLoaderSettings};
use bevy::light::cluster::GlobalClusterSettings;
use bevy::light::{
    AmbientLight, CascadeShadowConfig, CascadeShadowConfigBuilder, DirectionalLight,
    NotShadowCaster, PointLight, SpotLight,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, PipelineCache, TextureDimension, TextureFormat, TextureUsages,
};
use bevy::render::view::{DebandDither, Msaa, Tonemapping};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::transform::TransformSystems;
use bevy::world_serialization::{WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner};
use bevy_egui::{EguiPostUpdateSet, EguiTextureHandle, EguiUserTextures, egui};
use symbios_canvas_protocol::scene::{self, Pose};
use symbios_canvas_protocol::{
    CameraAt, CameraField, Ground, HeldContent, Id, LightKind, ModelFacts, NodeGeometry, Scene,
    SceneNode, State, StateValue,
};

use crate::boards::Boards;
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
const SOLID_COLOR: [u8; 3] = [200, 200, 200];

/// A solid's roughness when it gives none.
const SOLID_ROUGHNESS: f64 = 0.5;

/// The ground's colour when it gives none, in sRGB: a quiet grey, lit by the scene's lights.
const QUIET_GROUND: [u8; 3] = [140, 140, 140];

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
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let hash = model_hash(path).ok_or_else(|| AssetReaderError::NotFound(path.to_owned()))?;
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
        .add_systems(PostUpdate, in_order(sync));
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
/// transforms propagate, the cameras update and the stages' layers are handed down, so that the frame that moved a
/// camera renders it, from where it was moved to.
fn in_order<M>(
    system: impl IntoScheduleConfigs<ScheduleSystem, M>,
) -> ScheduleConfigs<ScheduleSystem> {
    system
        .after(EguiPostUpdateSet::EndPass)
        .before(TransformSystems::Propagate)
        .before(CameraUpdateSystems)
        .before(PropagateSet::<RenderLayers>::default())
}

/// What the render world says of the frames it rendered, each by the [`FrameCount`] it extracted for it: the last it
/// rendered, and the last after which pipelines still waited to compile, which that frame drew without. With
/// pipelined rendering the render world renders one frame while the main world runs the next, so a word without its
/// frame could be a frame old.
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

/// A scene a pass drew: the stage's key, its content, its camera's numbers as the pass has them, its size in pixels,
/// the colour behind it when it gives none and whether the pass draws in the dark theme, which shades a background
/// named by its colour.
struct Wanted {
    key: ViewKey,
    content: Option<Arc<HeldContent>>,
    camera: CameraAt,
    follows: Vec<(CameraField, Id)>,
    pixels: [u32; 2],
    behind: [u8; 3],
    dark: bool,
}

/// What one egui context's passes and the stages share: the scenes the last pass drew, and what each stage has ready.
#[derive(Default)]
pub struct Seen {
    wanted: Vec<Wanted>,
    shows: HashMap<ViewKey, (Showing, Arc<HeldContent>)>,
}

/// The link of one egui context to its stages ([`Views::link`]).
pub type Link = Arc<Mutex<Seen>>;

/// What the scene `content` of `key` shows, seen through its camera's numbers `camera` as the pass has them, drawn
/// `pixels` in size with `behind` behind it when it gives no background, in the dark theme when `dark`: noted for
/// [`sync`], with the content when the stage has another or none; and what its stage has ready now, from the frame
/// before, its last picture while it is rebuilt.
pub fn want(
    link: &Link,
    key: ViewKey,
    (content, camera): (&HeldContent, CameraAt),
    pixels: [u32; 2],
    behind: [u8; 3],
    dark: bool,
) -> Showing {
    let mut seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    let (showing, same) = match seen.shows.get(&key) {
        Some((showing, held)) => (showing.clone(), **held == *content),
        None => (Showing::Loading, false),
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
    seen.wanted.push(Wanted {
        key,
        content: (!same).then(|| Arc::new(content.clone())),
        camera,
        follows,
        pixels,
        behind,
        dark,
    });
    showing
}

/// Takes the values of the board's state the pass changed, `changed`, into the cameras of the scenes it drew that name
/// them: a view drawn before another view's turn in the pass turns with it in the same frame, as two views that name
/// the same values turn together.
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
    }
}

/// Whether every scene the context's pass drew so far is ready, rendered or failed, from a stage of its content at
/// its size: what a picture waits for before it counts its settled frames.
pub fn all_ready(link: &Link) -> bool {
    let seen = link.lock().unwrap_or_else(PoisonError::into_inner);
    seen.wanted.iter().all(|wanted| {
        wanted.content.is_none()
            && seen.shows.get(&wanted.key).is_some_and(|(showing, _)| {
                matches!(showing, Showing::Ready(_) | Showing::Failed(_))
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

    /// Whether a stage loads, settles, or waits for the render world to say that it rendered whole: the window then
    /// draws a frame every [`BUSY_FRAME`].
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
}

impl Progress {
    /// A new stage's: its models loading, its image blank.
    fn new() -> Self {
        Self {
            loading: Loading::Models,
            settle: SETTLE_FRAMES,
            rendered: None,
            picture: Picture::Blank,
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
    /// is rebuilt, or why a model failed.
    fn showing(&self, texture: egui::TextureId) -> Showing {
        match (&self.loading, self.picture) {
            (Loading::Failed(why), _) => Showing::Failed(why.clone()),
            (_, Picture::Whole) => Showing::Ready(texture),
            (_, Picture::Kept) => Showing::Kept(texture),
            (_, Picture::Blank) => Showing::Loading,
        }
    }

    /// Whether the stage keeps the views busy: its models load, or they are there and it settles or waits for the
    /// render world to say it rendered them whole. Pipelines that wait for another stage leave one at rest at rest.
    fn busy(&self) -> bool {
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
    /// Each model's scene and the instance of it, one for each node whose model has facts, with whether its own
    /// lights load and cast shadows, as its node says ([`SceneNode::model_lights`]): none when they do not load.
    models: Vec<(Handle<WorldAsset>, Entity, Option<bool>)>,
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
    /// When its context's pass drew it last.
    drawn: Instant,
    /// Whether its context's pass drew it in this frame: a stage of the window that it did not draw is out of sight,
    /// and neither renders nor moves on.
    in_sight: bool,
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
    for (stage, window) in views.stages.iter_mut().zip(&windows) {
        if *window && !stage.in_sight {
            rest(world, stage);
        } else {
            advance(world, stage, frame, note);
        }
    }
    // Only what is in sight keeps the views busy: the stages the window drew in this frame, and every picture's.
    views.busy = views
        .stages
        .iter()
        .zip(&windows)
        .any(|(stage, window)| (stage.in_sight || !*window) && stage.progress.busy());
    for link in &owners {
        let mut seen = link.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = Arc::downgrade(link);
        seen.shows = views
            .stages
            .iter()
            .filter(|stage| Weak::ptr_eq(&stage.owner, &ours))
            .map(|stage| {
                let showing = stage.progress.showing(stage.texture);
                (stage.key.clone(), (showing, Arc::clone(&stage.content)))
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
    let Views { stages, solids, .. } = views;
    let stage = &mut stages[index];
    stage.drawn = now;
    stage.in_sight = true;
    let mut placed = false;
    if let Some(content) = wanted.content
        && *content != *stage.content
    {
        match build_change(&stage.content, &content) {
            Build::Same => {}
            Build::Moved => {
                place_nodes(world, stage, &content);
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
fn shaded(color: symbios_canvas_protocol::Color, dark: bool) -> [u8; 3] {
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
fn pose_of(content: &HeldContent, camera: &CameraAt, pixels: [u32; 2]) -> Option<Pose> {
    let HeldContent::Scene { bounds, .. } = content else {
        return None;
    };
    let aspect = f64::from(pixels[0]) / f64::from(pixels[1].max(1));
    Some(scene::pose(camera, *bounds, aspect))
}

/// Places the camera `camera` where `pose` says, looking at its target, with its field of view.
fn place_camera(world: &mut World, camera: Entity, pose: &Pose) {
    let eye = point(pose.eye());
    let target = point(pose.target);
    let distance = pose.distance as f32;
    if let Some(mut transform) = world.get_mut::<Transform>(camera) {
        *transform = Transform::from_translation(eye).looking_at(target, Vec3::Y);
    }
    if let Some(mut projection) = world.get_mut::<Projection>(camera) {
        *projection = Projection::Perspective(PerspectiveProjection {
            fov: (pose.fov as f32).to_radians(),
            near: (distance * 1e-3).max(1e-3),
            far: (distance * 100.0).max(1000.0),
            ..default()
        });
    }
}

/// A point of a scene, in the GPU's numbers.
fn point([x, y, z]: [f64; 3]) -> Vec3 {
    Vec3::new(x as f32, y as f32, z as f32)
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

/// Where a node puts what it shows, inside its parent: its `move`, `turn` and `scale`; a light that aims turned to
/// shine from where it stands toward its `aim`, a sun that does not toward where the neutral sun shines from, and a
/// spot light that does not straight down, each turned by its `turn`, as a light shines along its own -z.
fn node_transform(node: &SceneNode) -> Transform {
    let at = node.at.unwrap_or([0.0; 3]);
    let [x, y, z, w] = scene::turn_quaternion(node.turn_degrees());
    let [sx, sy, sz] = node.scale_factors();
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
    builder.spawn(world, nodes, root);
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
                ground_transform(centre, radius),
                ChildOf(root),
            ))
            .id();
        builder.stage.ground = Some(ground);
    }
}

/// Where the ground's disc of radius 1 lies, to be one of `radius` round `centre`.
fn ground_transform(centre: [f64; 3], radius: f64) -> Transform {
    Transform::from_translation(point(centre)).with_scale(Vec3::splat(radius as f32))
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
    /// Spawns `nodes` under `parent`, each with what it holds, noting each node's entity in the stage's order.
    fn spawn(&mut self, world: &mut World, nodes: &[SceneNode], parent: Entity) {
        for node in nodes {
            let placed = (node_transform(node), ChildOf(parent));
            let entity = match &node.geometry {
                NodeGeometry::Model(hash) => {
                    let Some(facts) = self.models.get(hash.as_str()) else {
                        // No scene the canvas holds names a model without its facts; a group stands in its place,
                        // so the nodes keep their order.
                        self.stage
                            .nodes
                            .push(world.spawn((placed, Visibility::default())).id());
                        continue;
                    };
                    let handle = load_model(&self.server, hash.as_str(), facts);
                    let instance = world.spawn((WorldAssetRoot(handle.clone()), placed)).id();
                    self.stage
                        .models
                        .push((handle, instance, node.model_lights()));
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
            };
            self.stage.nodes.push(entity);
            self.spawn(world, node.held(), entity);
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
        let strength = node.strength.unwrap_or(1.0) as f32;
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
        && let Some(mut transform) = world.get_mut::<Transform>(entity)
    {
        *transform = ground_transform(centre, radius);
    }
}

/// The scene of the model under `hash` that the canvas shows, as the asset server loads it from the store: without
/// the model's own cameras, which would render into the window; with its own lights, which stay on the instances
/// whose node loads them and go from the others before their camera renders ([`model_lights`]), as one asset of a
/// model serves every node that shows it; its meshes and materials kept in the render world alone.
fn load_model(server: &AssetServer, hash: &str, facts: &ModelFacts) -> Handle<WorldAsset> {
    let scene = usize::try_from(facts.scene).unwrap_or(0);
    let path = format!("{STORE_SOURCE}://{hash}.{}", facts.format.extension());
    server
        .load_builder()
        .with_settings(|settings: &mut GltfLoaderSettings| {
            settings.load_cameras = false;
            settings.load_lights = true;
            settings.load_meshes = RenderAssetUsages::RENDER_WORLD;
            settings.load_materials = RenderAssetUsages::RENDER_WORLD;
        })
        .load(GltfAssetLabel::Scene(scene).from_asset(path))
}

/// Takes a stage a frame further, the `frame`th, `note` what the render world said last: its models' loading, and
/// whether its camera renders in the frame ([`Progress::step`]).
fn advance(world: &mut World, stage: &mut Stage, frame: u32, note: Note) {
    let loaded = (stage.progress.loading == Loading::Models).then(|| models_loading(world, stage));
    if loaded == Some(Loading::Rendered(0)) {
        // The models came in this frame, and the camera renders them first in it: their lights as their nodes say.
        model_lights(world, stage);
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
    for (_, instance, loads) in &stage.models {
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

/// How far a stage's models have come: failed when one failed to load, or what it needs did, there when each is loaded
/// with all it needs and its instance has spawned. A stage of no model has them all at once.
///
/// What a model needs fails apart from the model: an image the glTF names as a file of the store (`<hash>.png`) is an
/// asset of its own, which the model's materials depend on, and which the put checks only by its header. When it does
/// not decode, the asset server marks the model's recursive dependency state failed and leaves its own load state
/// loaded (bevy_asset 0.20.1, `server/info.rs`, `process_asset_fail`), so the model is never loaded with all it needs:
/// without the second check its view would wait for good, keeping the window drawing and every snapshot waiting.
fn models_loading(world: &World, stage: &Stage) -> Loading {
    let server = world.resource::<AssetServer>();
    for (handle, ..) in &stage.models {
        if let LoadState::Failed(error) = server.load_state(handle) {
            return Loading::Failed(error.to_string());
        }
        if let RecursiveDependencyLoadState::Failed(error) =
            server.recursive_dependency_load_state(handle)
        {
            return Loading::Failed(error.to_string());
        }
    }
    for (handle, instance, _) in &stage.models {
        let spawned = world
            .get_resource::<WorldInstanceSpawner>()
            .zip(world.get::<WorldInstance>(*instance))
            .is_some_and(|(spawner, spawned)| spawner.instance_is_ready(**spawned));
        if !server.is_loaded_with_dependencies(handle) || !spawned {
            return Loading::Models;
        }
    }
    Loading::Rendered(0)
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
    use symbios_canvas_protocol::{HeldItem, ModelFormat, ModelLights, ModelLightsWith};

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
                (&content, CameraAt::default()),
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
                (&content, CameraAt::default()),
                [64, 48],
                [32, 48, 64],
                true
            ),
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
                (&content, CameraAt::default()),
                [96, 72],
                [32, 48, 64],
                true
            ),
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
                (&content, CameraAt::default()),
                [96, 72],
                [32, 48, 64],
                true
            ),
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
                    .insert(key(), (showing.clone(), Arc::new(content.clone())));
            }
            assert_eq!(
                want(
                    &link,
                    key(),
                    (&content, CameraAt::default()),
                    [8, 8],
                    [0; 3],
                    true
                ),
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
        want(&link, key(), (&content, before), [64, 48], [0; 3], true);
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
            (content, CameraAt::default()),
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
            (content, camera),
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
                .map(|(_, instance, _)| *instance)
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
            .map(|(_, instance, loads)| (*instance, *loads))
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
}
