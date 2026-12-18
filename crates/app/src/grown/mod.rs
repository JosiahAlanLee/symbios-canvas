//! What a scene grows with the Symbios family's engines (milestone M6): a body from a symbios-avatar record or a seed
//! (canvas #27), a plant from an L-system and a building from a CGA shape grammar (canvas #28), a terrain from a
//! heightmap or a generator's parameters and a generated texture on a node's surface (canvas #29), each behind the
//! app's feature of its crate (#26). What the protocol reads of them, and their caps: `symbios_canvas_protocol::grown`.
//!
//! - **As a scene is put** ([`check_scene`]), on the socket's thread: a grown node or a texture whose feature this
//!   build lacks is refused, in the canvas's own words; the rest are read by their engines, so that a grammar that
//!   does not read is refused at its place, and each grown node's bounds at rest are found, which the scene's framing,
//!   ground and shadows take in, as they take in a model's.
//! - **As a stage shows it**, each grown node, and each solid with a texture, is a [`GrownNode`] of the stage: its
//!   entity holds what it grows. What it grows is read from the scene and from what the board moves of it in the pass,
//!   the values of the board's state its fields name ([`Wanted`]). A change of it starts a job on the canvas's own pool
//!   of [`POOL_THREADS`] threads ([`Grower`]), a pure function from what the node gives to meshes and maps, under
//!   `catch_unwind`; at most one job a node runs at a time, and the newest wish waits for it. What a job grows is
//!   spawned in place of what the node showed, in the frame it comes ([`GrownNode::step`]): until then the old one
//!   shows. A node's first growth counts as a model's load, so a stage's first picture waits for it; a regrowth keeps
//!   the stage busy, and a picture waits for it too. A failed growth shows the view's failure, as a model that fails
//!   to load does, until a later growth of the node succeeds; so does a growth that takes the triangles of the
//!   scene's grown nodes past their cap.
//!
//! A synth's note (canvas #65) is no node: a sound item's, read as it is put and baked on the same pool, which the
//! sound engine plays ([`synth`], [`crate::sound::Bake`]).

#[cfg(feature = "grow")]
use std::sync::Arc;

use bevy::prelude::*;
use symbios_canvas_protocol::grown::{
    GrownAt, MAX_GROWN_TRIANGLES, MAX_NODE_NAMES, MAX_SCENE_GROWN_TRIANGLES, TextureAt,
};
use symbios_canvas_protocol::scene::{self, Bounds};
use symbios_canvas_protocol::{Code, Failure, Id, NodeGeometry, Scene, SceneNode};

use crate::views::Moves;

#[cfg(feature = "avatar")]
mod avatar;
#[cfg(feature = "shape")]
mod building;
#[cfg(feature = "lsystem")]
mod plant;
pub mod synth;
#[cfg(feature = "ground")]
mod terrain;
#[cfg(feature = "texture")]
mod texture;

#[cfg(feature = "avatar")]
pub use avatar::plugin as avatar_plugin;

/// Each adapter of the Symbios family, by the feature that brings it and the key of what it shows, and whether this
/// build has it: what the canvas describes and refuses by.
pub const ADAPTERS: [(&str, &str, bool); 6] = [
    ("avatar", "avatar", cfg!(feature = "avatar")),
    ("lsystem", "plant", cfg!(feature = "lsystem")),
    ("shape", "building", cfg!(feature = "shape")),
    ("ground", "terrain", cfg!(feature = "ground")),
    ("texture", "texture", cfg!(feature = "texture")),
    ("audio", "synth", cfg!(feature = "audio")),
];

/// The keys of what this build does not show of the Symbios family's content, each with its feature.
pub fn lacked() -> Vec<(&'static str, &'static str)> {
    ADAPTERS
        .iter()
        .filter(|(_, _, built)| !*built)
        .map(|(feature, key, _)| (*key, *feature))
        .collect()
}

/// The refusal of `key`, at `place`, which this build cannot show, its feature `feature` off: unused in a build with
/// every feature.
#[cfg_attr(
    all(
        feature = "avatar",
        feature = "lsystem",
        feature = "shape",
        feature = "ground",
        feature = "texture",
        feature = "audio"
    ),
    allow(dead_code)
)]
pub fn refused(place: &str, key: &str, feature: &str) -> Failure {
    Failure::new(
        Code::BadContent,
        format!(
            "`{place}` is a {key}, and this canvas was built without its `{feature}` feature, so it shows none"
        ),
        "run a canvas built with every feature, as a full build is, or show it another way, such as a model \
         exported from its engine; `canvas kinds` says in `lacks` what this canvas was built without",
    )
}

/// Checks the grown nodes and the textures of `scene` as it is put, after its own check: each one whose feature this
/// build lacks is refused; each other one is read by its engine, its grammar parsed and grown at rest where its
/// bounds need it, its record or its config read; and each grown node's bounds at rest, round its origin, are given,
/// with the node, for the scene's bounds ([`Scene::check_models_with`]). Each fault is [`Code::BadContent`] at its
/// place, such as `content.nodes[2].plant.source`.
pub fn check_scene(scene: &Scene) -> Result<Vec<(&SceneNode, Bounds)>, Failure> {
    let mut found = Vec::new();
    for (place, node) in scene::node_places(&scene.nodes) {
        if let Some(texture) = &node.texture {
            check_texture(texture, &format!("{place}.texture"))?;
        }
        if let Some(bounds) = check_node(node, &place)? {
            found.push((node, bounds));
        }
    }
    Ok(found)
}

/// Checks the texture `texture`, at `place`: refused without the `texture` feature, read by symbios-texture with it.
fn check_texture(
    texture: &symbios_canvas_protocol::grown::TextureGiven,
    place: &str,
) -> Result<(), Failure> {
    #[cfg(feature = "texture")]
    {
        texture::check(texture, place)
    }
    #[cfg(not(feature = "texture"))]
    {
        let _ = texture;
        Err(refused(place, "texture", "texture"))
    }
}

/// Checks the grown node `node`, at `place`, as [`check_scene`] says: its bounds at rest, or none for a node that
/// grows nothing.
fn check_node(node: &SceneNode, place: &str) -> Result<Option<Bounds>, Failure> {
    let at = format!("{place}.{}", node.geometry.key());
    match &node.geometry {
        #[cfg(feature = "avatar")]
        NodeGeometry::Avatar(given) => avatar::check(given, node, place).map(Some),
        #[cfg(not(feature = "avatar"))]
        NodeGeometry::Avatar(_) => Err(refused(&at, "avatar", "avatar")),
        #[cfg(feature = "lsystem")]
        NodeGeometry::Plant(given) => plant::check(given, node, &at).map(Some),
        #[cfg(not(feature = "lsystem"))]
        NodeGeometry::Plant(_) => Err(refused(&at, "plant", "lsystem")),
        #[cfg(feature = "shape")]
        NodeGeometry::Building(given) => building::check(given, node, &at).map(Some),
        #[cfg(not(feature = "shape"))]
        NodeGeometry::Building(_) => Err(refused(&at, "building", "shape")),
        #[cfg(feature = "ground")]
        NodeGeometry::Terrain(given) => terrain::check(given, node).map(Some),
        #[cfg(not(feature = "ground"))]
        NodeGeometry::Terrain(_) => Err(refused(&at, "terrain", "ground")),
        _ => Ok(None),
    }
}

/// What a grown node grows, as a pass reads it: its geometry's numbers, none for a solid, and its texture's, none for
/// a node without one. A change of it grows the node again.
pub type Wanted = (Option<GrownAt>, Option<TextureAt>);

/// What a node wants grown, `values` the numbers its names hold in the pass, in the order of
/// [`SceneNode::grown_names`], none for one that holds none: as [`SceneNode::grown_at`] and [`SceneNode::texture_at`]
/// read them.
pub fn wanted_of(node: &SceneNode, values: Option<&[Option<f64>]>) -> Wanted {
    let names = node.grown_names();
    let number = |name: &Id| -> Option<f64> {
        let index = names.iter().position(|named| *named == name)?;
        values?.get(index).copied().flatten()
    };
    (node.grown_at(&number), node.texture_at(&number))
}

/// The numbers the names of `node`'s grown fields hold, `number` reading the board's state, in the order of
/// [`SceneNode::grown_names`]: what [`crate::views::NodeMove::values`] holds.
pub fn values_of(
    node: &SceneNode,
    number: &dyn Fn(&Id) -> Option<f64>,
) -> [Option<f64>; MAX_NODE_NAMES] {
    let mut values = [None; MAX_NODE_NAMES];
    for (value, name) in values.iter_mut().zip(node.grown_names()) {
        *value = number(name);
    }
    values
}

/// Whether a node is grown or textured: whether a stage keeps a [`GrownNode`] of it.
pub fn grows(node: &SceneNode) -> bool {
    node.geometry.is_grown() || node.texture.is_some()
}

/// A part of what a job grows: a mesh in its node's space, of its own colour in sRGB, which the node's `color` takes
/// the place of when it gives one, and drawn from both sides or from its front.
pub struct Part {
    /// The mesh.
    pub mesh: Mesh,
    /// Its colour in sRGB.
    pub color: [u8; 3],
    /// Whether it is drawn from both sides, as a leaf is.
    pub two_sided: bool,
}

/// What a job grows for a node: the parts of a plant, a building or a terrain, a body, and the maps of its texture.
#[derive(Default)]
pub struct Grown {
    /// Its parts: none for an avatar and for a solid, whose mesh is the canvas's own.
    pub parts: Vec<Part>,
    /// The body of an avatar.
    #[cfg(feature = "avatar")]
    pub body: Option<avatar::Body>,
    /// The maps of its texture.
    #[cfg(feature = "texture")]
    pub texture: Option<texture::Maps>,
}

impl Grown {
    /// What grows as `parts`: no body, and its texture's maps still to come.
    #[cfg(any(feature = "lsystem", feature = "shape", feature = "ground"))]
    fn of(parts: Vec<Part>) -> Self {
        Self {
            parts,
            #[cfg(feature = "avatar")]
            body: None,
            #[cfg(feature = "texture")]
            texture: None,
        }
    }

    /// The triangles its parts draw.
    fn triangles(&self) -> u64 {
        self.parts.iter().map(|part| triangles_of(&part.mesh)).sum()
    }
}

/// The triangles `mesh` draws: its indices by three, or its vertices by three without them.
pub fn triangles_of(mesh: &Mesh) -> u64 {
    let count = mesh
        .indices()
        .map_or_else(|| mesh.count_vertices(), |indices| indices.len());
    count as u64 / 3
}

/// Grows `node` as `wanted` says, drawn in the dark theme when `dark`, which shades the colours it names: its
/// geometry's parts or body, then its texture's maps; an error, in the canvas's own words, where an engine refused it
/// or it grew past [`MAX_GROWN_TRIANGLES`]. Run on the canvas's pool ([`Grower`]).
fn grow(node: &SceneNode, wanted: &Wanted, dark: bool) -> Result<Grown, String> {
    let (at, texture_at) = wanted;
    #[cfg(not(feature = "lsystem"))]
    let _ = dark;
    #[cfg_attr(not(feature = "texture"), allow(unused_mut))]
    let mut grown = match (&node.geometry, at) {
        #[cfg(feature = "avatar")]
        (NodeGeometry::Avatar(given), Some(GrownAt::Avatar(at))) => Grown {
            body: Some(avatar::grow(
                given,
                at,
                node.animation
                    .as_ref()
                    .map(|animation| animation.name.as_str()),
            )?),
            ..Grown::default()
        },
        #[cfg(feature = "lsystem")]
        (NodeGeometry::Plant(given), Some(GrownAt::Plant(at))) => {
            Grown::of(plant::grow(given, at, dark)?)
        }
        #[cfg(feature = "shape")]
        (NodeGeometry::Building(given), Some(GrownAt::Building(at))) => {
            Grown::of(building::grow(given, at)?)
        }
        #[cfg(feature = "ground")]
        (NodeGeometry::Terrain(given), Some(GrownAt::Terrain(at))) => {
            Grown::of(terrain::grow(given, at, texture_at.is_some())?)
        }
        (geometry, _) if geometry.is_grown() => return Err(lacking(geometry.key())),
        _ => Grown::default(),
    };
    let triangles = grown.triangles();
    if triangles > MAX_GROWN_TRIANGLES {
        return Err(format!(
            "it grows {triangles} triangles, and a grown node draws at most {MAX_GROWN_TRIANGLES}: give it fewer \
             steps, a smaller grid or a coarser grammar"
        ));
    }
    #[cfg(feature = "texture")]
    if let (Some(given), Some(at)) = (&node.texture, texture_at) {
        grown.texture = Some(texture::grow(given, at)?);
    }
    #[cfg(not(feature = "texture"))]
    if node.texture.is_some() {
        let _ = texture_at;
        return Err(lacking("texture"));
    }
    Ok(grown)
}

/// Why a node of `key`, which this build cannot grow, its feature off, grows nothing: a scene kept from a canvas
/// built with the feature, shown by one built without it.
fn lacking(key: &str) -> String {
    let feature = ADAPTERS
        .iter()
        .find(|(_, shown, _)| *shown == key)
        .map_or(key, |(feature, _, _)| *feature);
    format!("this canvas was built without its `{feature}` feature, so it grows no {key}")
}

/// How many threads the canvas grows its Symbios content on: a few of its own, so that growing never takes every core
/// of the desktop, a texture's generator, which fans out with rayon, among them.
#[cfg(feature = "grow")]
pub const POOL_THREADS: usize = 4;

/// The canvas's pool for growing its Symbios content: [`POOL_THREADS`] threads, made the first time something grows.
/// A build without the feature `grow`, which every adapter brings, runs a job where it starts, as all it does there is
/// say that the build grows nothing ([`lacking`]).
#[derive(Resource, Clone)]
#[cfg_attr(not(feature = "grow"), derive(Default))]
pub struct Grower {
    #[cfg(feature = "grow")]
    pool: Arc<rayon::ThreadPool>,
}

#[cfg(feature = "grow")]
impl Default for Grower {
    fn default() -> Self {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(POOL_THREADS)
            .thread_name(|index| format!("canvas-grow-{index}"))
            .build()
            .unwrap_or_else(|error| {
                warn!("the pool to grow on did not start ({error}); growing runs on one thread");
                rayon::ThreadPoolBuilder::new()
                    .num_threads(1)
                    .build()
                    .expect("a pool of one thread starts")
            });
        Self {
            pool: Arc::new(pool),
        }
    }
}

impl Grower {
    /// Runs `job` on the pool, under `catch_unwind`, and gives the ticket its answer comes on: an engine that panics
    /// on what a node gives answers an error, and the canvas goes on.
    pub fn start<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Ticket<T> {
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let run = move || {
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                .unwrap_or_else(|panic| Err(panic_words(panic.as_ref())));
            // INTENTIONAL: a ticket dropped, as its stage went, wants no answer.
            let _ = send.send(answer);
        };
        #[cfg(feature = "grow")]
        self.pool.spawn(run);
        #[cfg(not(feature = "grow"))]
        run();
        Ticket(std::sync::Mutex::new(receive))
    }
}

/// The words of an engine's panic: its message when it gave one as text.
pub fn panic_words(panic: &(dyn std::any::Any + Send)) -> String {
    let said = panic
        .downcast_ref::<&str>()
        .map(|said| (*said).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned());
    match said {
        Some(said) => format!("the engine stopped on it: {said}"),
        None => "the engine stopped on it".to_owned(),
    }
}

/// Where a job's answer comes, once: behind a lock, as a stage that holds it is in a resource, which threads share.
pub struct Ticket<T>(std::sync::Mutex<std::sync::mpsc::Receiver<Result<T, String>>>);

impl<T> Ticket<T> {
    /// The job's answer, once it is there; none while it runs.
    pub fn take(&self) -> Option<Result<T, String>> {
        let receiver = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match receiver.try_recv() {
            Ok(answer) => Some(answer),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("the job ended without an answer".to_owned()))
            }
        }
    }
}

/// A grown node of a stage, or a solid with a texture: its place in the stage's order, its entity, what it shows and
/// the triangles its parts draw, the job that grows what it wants next, and why its last growth failed.
pub struct GrownNode {
    /// Its place in the stage's order, as [`scene::walk_nodes`] visits the nodes.
    pub node: usize,
    /// Its entity: what a grown node grows hangs under it; a textured solid's material is set on it.
    pub entity: Entity,
    /// What it shows now: none before its first growth.
    shown: Option<Wanted>,
    /// The triangles of the parts it shows.
    triangles: u64,
    /// The job that grows what it wants, with what it was asked.
    job: Option<(Wanted, Ticket<Grown>)>,
    /// Why its last growth failed, while it still wants what that growth was asked.
    failed: Option<Failed>,
}

/// Why a node's growth failed: what it was asked, the words, and, where the scene's cap on its grown nodes' triangles
/// refused what grew rather than the engine, the triangles the other grown nodes drew then, so that it grows again
/// once they draw fewer.
struct Failed {
    asked: Wanted,
    why: String,
    others: Option<u64>,
}

/// What a step of a stage's grown nodes did ([`GrownNode::step`]).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Stepped {
    /// Whether a node's growth came, so that the stage renders again and finds its picking anew.
    pub came: bool,
    /// Whether a node still grows: the stage is busy, and a picture waits.
    pub growing: bool,
    /// Whether a node has not grown yet: the stage loads.
    pub first: bool,
    /// Why a node's last growth failed, the first of them.
    pub failed: Option<String>,
}

/// How a node's surface looks, from its node: its colour in sRGB when it gives one, shaded for the theme, its
/// roughness, its metalness and whether it is unlit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    /// The node's own colour, when it gives one.
    pub color: Option<[u8; 3]>,
    /// Its roughness.
    pub roughness: f32,
    /// Its metalness.
    pub metallic: f32,
    /// Whether it is drawn unlit.
    pub unlit: bool,
}

impl GrownNode {
    /// A grown node of the stage at `node` in its order, its entity `entity`, not grown yet.
    pub fn new(node: usize, entity: Entity) -> Self {
        Self {
            node,
            entity,
            shown: None,
            triangles: 0,
            job: None,
            failed: None,
        }
    }

    /// One frame of the grown nodes `grown` of a stage whose nodes in its order are `nodes`, the board moving them as
    /// `moves` says, drawn in the dark theme when `dark`: each job's answer that came is spawned, the old one going,
    /// an avatar posed at its clock's position, unless it takes the triangles of the stage's grown nodes past
    /// [`MAX_SCENE_GROWN_TRIANGLES`]; and a node that wants other than it shows, and grows nothing, starts a job on
    /// the canvas's pool ([`Grower`]).
    pub fn step(
        world: &mut World,
        grown: &mut [GrownNode],
        nodes: &[&SceneNode],
        moves: Option<&Moves>,
        dark: bool,
    ) -> Stepped {
        let mut stepped = Stepped::default();
        let grower = world.get_resource_or_init::<Grower>().clone();
        let mut total: u64 = grown.iter().map(|one| one.triangles).sum();
        for one in grown.iter_mut() {
            let Some(node) = nodes.get(one.node).copied() else {
                continue;
            };
            let moved = moves.and_then(|moves| moves.0.get(one.node));
            let wanted = wanted_of(node, moved.map(|moved| &moved.values[..]));
            if let Some((asked, ticket)) = &one.job
                && let Some(answer) = ticket.take()
            {
                let asked = asked.clone();
                one.job = None;
                let others = total - one.triangles;
                let answer = match answer {
                    Ok(came) => {
                        let triangles = came.triangles();
                        let together = others + triangles;
                        if together > MAX_SCENE_GROWN_TRIANGLES {
                            Err((
                                format!(
                                    "the scene's grown nodes would draw {together} triangles together, and they \
                                     draw at most {MAX_SCENE_GROWN_TRIANGLES}: grow them smaller, or show fewer"
                                ),
                                Some(others),
                            ))
                        } else {
                            Ok((came, triangles))
                        }
                    }
                    Err(why) => Err((why, None)),
                };
                match answer {
                    Ok((came, triangles)) => {
                        let repeat = asked.1.as_ref().map_or(1.0, |at| at.repeat);
                        let surface = surface_of(node, dark);
                        spawn_grown(world, one.entity, node, came, (surface, repeat));
                        moved_at(
                            world,
                            one.entity,
                            node,
                            moved.and_then(|moved| moved.seconds),
                        );
                        #[cfg(feature = "avatar")]
                        if let NodeGeometry::Avatar(_) = node.geometry {
                            avatar::pose_now(world);
                        }
                        total = total - one.triangles + triangles;
                        one.triangles = triangles;
                        one.shown = Some(asked);
                        one.failed = None;
                    }
                    Err((why, others)) => {
                        warn!("a grown node failed to grow: {why}");
                        one.failed = Some(Failed { asked, why, others });
                    }
                }
                stepped.came = true;
            }
            // A failure stands for what it was asked alone: once the node wants other numbers, those of what it shows
            // or new ones it grows, it goes; and one the scene's cap made goes once the other nodes draw fewer.
            let others = total - one.triangles;
            if one.failed.as_ref().is_some_and(|failed| {
                failed.asked != wanted || failed.others.is_some_and(|then| others < then)
            }) {
                one.failed = None;
            }
            if one.job.is_none() && one.shown.as_ref() != Some(&wanted) && one.failed.is_none() {
                let owned = node.clone();
                let asked = wanted.clone();
                let ticket = grower.start(move || grow(&owned, &asked, dark));
                one.job = Some((wanted, ticket));
            }
            stepped.growing |= one.job.is_some();
            stepped.first |= one.shown.is_none() && one.failed.is_none();
            if stepped.failed.is_none()
                && let Some(failed) = &one.failed
            {
                stepped.failed = Some(failed.why.clone());
            }
        }
        stepped
    }
}

/// How a grown part's surface is rough when its node gives no roughness: a plant's, a building's and a terrain's are
/// matt, where a solid's shine a little.
pub const GROWN_ROUGHNESS: f64 = 0.8;

/// How the surface of `node` looks, drawn in the dark theme when `dark`: its colour shaded for the theme, as a solid's
/// is, its roughness, its metalness and whether it is unlit.
fn surface_of(node: &SceneNode, dark: bool) -> Surface {
    let rough = if node.geometry.is_grown() {
        GROWN_ROUGHNESS
    } else {
        crate::views::SOLID_ROUGHNESS
    };
    Surface {
        color: node
            .color
            .as_deref()
            .and_then(symbios_canvas_protocol::Color::parse)
            .map(|color| crate::views::shaded(color, dark)),
        roughness: node.roughness.unwrap_or(rough) as f32,
        metallic: node.metallic.unwrap_or(0.0) as f32,
        unlit: node.unlit.unwrap_or(false),
    }
}

/// Poses what `node` grew under `entity` at `seconds` of its animation's clock: an avatar's motion; nothing for any
/// other node.
pub fn moved_at(world: &mut World, entity: Entity, node: &SceneNode, seconds: Option<f64>) {
    #[cfg(feature = "avatar")]
    if let NodeGeometry::Avatar(_) = node.geometry {
        let animation = node
            .animation
            .as_ref()
            .map(|animation| animation.name.as_str());
        avatar::moved(world, entity, animation, seconds);
    }
    #[cfg(not(feature = "avatar"))]
    let _ = (world, entity, node, seconds);
}

/// Spawns what a job grew for `node` under its entity `entity`, in place of what it held, its surface as `surface`
/// says: its parts, each of the node's colour or its own, white under a texture, its body, and its texture on each
/// part's material, or on a solid's own, whose mesh then takes the tangents its texture's relief needs, repeated
/// `repeat` times along each side of a face, as the job was asked.
fn spawn_grown(
    world: &mut World,
    entity: Entity,
    node: &SceneNode,
    grown: Grown,
    (surface, repeat): (Surface, f64),
) {
    #[cfg(feature = "texture")]
    let images = grown.texture.map(|maps| texture::images(world, maps));
    #[cfg(not(feature = "texture"))]
    let images: Option<()> = None;
    let textured = images.is_some();
    let material = |color: [u8; 3], two_sided: bool| {
        let [red, green, blue] = match (surface.color, textured) {
            (Some(color), _) => color,
            (None, true) => [255, 255, 255],
            (None, false) => color,
        };
        #[cfg_attr(not(feature = "texture"), allow(unused_mut))]
        let mut material = StandardMaterial {
            base_color: Color::srgb_u8(red, green, blue),
            perceptual_roughness: surface.roughness,
            metallic: surface.metallic,
            unlit: surface.unlit,
            double_sided: two_sided,
            cull_mode: (!two_sided).then_some(bevy::render::render_resource::Face::Back),
            ..default()
        };
        #[cfg(feature = "texture")]
        if let Some(images) = &images {
            texture::dress(&mut material, images, repeat);
        }
        #[cfg(not(feature = "texture"))]
        let _ = repeat;
        material
    };
    if node.geometry.is_grown() {
        world.entity_mut(entity).despawn_children();
    }
    #[cfg(feature = "avatar")]
    if let Some(body) = grown.body {
        avatar::spawn(world, entity, body);
    }
    for part in grown.parts {
        let made = material(part.color, part.two_sided);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(part.mesh);
        let made = world.resource_mut::<Assets<StandardMaterial>>().add(made);
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(made),
            Transform::IDENTITY,
            ChildOf(entity),
        ));
    }
    // A solid's mesh is the canvas's own, shared, on its entity: its texture goes on a material of its own, and its
    // relief on a copy of its mesh with tangents.
    if node.geometry.is_solid() {
        #[cfg(feature = "texture")]
        tangents_for(world, entity);
        let made = material(crate::views::SOLID_COLOR, false);
        let handle = world.resource_mut::<Assets<StandardMaterial>>().add(made);
        world.entity_mut(entity).insert(MeshMaterial3d(handle));
    }
}

/// Gives the solid `entity` a copy of its mesh with tangents, which a texture's normal map needs, where its mesh has
/// none: the shared mesh stays as it is for every other solid.
#[cfg(feature = "texture")]
fn tangents_for(world: &mut World, entity: Entity) {
    let Some(handle) = world.get::<Mesh3d>(entity).map(|mesh| mesh.0.clone()) else {
        return;
    };
    let Some(mut mesh) = world.resource::<Assets<Mesh>>().get(&handle).cloned() else {
        return;
    };
    if mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some() {
        return;
    }
    if let Err(error) = mesh.generate_tangents() {
        warn!(
            "a textured solid's mesh took no tangents ({error}): its texture shows without relief"
        );
        return;
    }
    let copy = world.resource_mut::<Assets<Mesh>>().add(mesh);
    world.entity_mut(entity).insert(Mesh3d(copy));
}

#[cfg(test)]
mod tests {
    #[cfg(any(
        feature = "avatar",
        feature = "lsystem",
        feature = "shape",
        feature = "ground",
        feature = "texture"
    ))]
    use serde_json::json;
    #[cfg(any(
        feature = "avatar",
        feature = "lsystem",
        feature = "shape",
        feature = "ground",
        feature = "texture"
    ))]
    use symbios_canvas_protocol::Scene;

    use super::*;

    /// The scene `nodes` make, as an agent puts it.
    #[cfg(any(
        feature = "avatar",
        feature = "lsystem",
        feature = "shape",
        feature = "ground",
        feature = "texture"
    ))]
    fn scene(nodes: serde_json::Value) -> Scene {
        serde_json::from_value(json!({ "nodes": nodes })).unwrap()
    }

    /// A world with the assets grown nodes spawn into, and a stage's grown node for the first node of a scene.
    #[cfg(any(feature = "lsystem", feature = "texture"))]
    fn stage() -> (World, Vec<GrownNode>) {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Assets<StandardMaterial>>();
        world.init_resource::<Assets<Image>>();
        let entity = world.spawn_empty().id();
        (world, vec![GrownNode::new(0, entity)])
    }

    /// Steps `grown`, the grown nodes of `nodes`, as a stage's frames do, the first name of each node holding `value`,
    /// until none grows: what the last step did.
    #[cfg(any(feature = "lsystem", feature = "texture"))]
    fn settle(
        world: &mut World,
        grown: &mut [GrownNode],
        nodes: &[&SceneNode],
        value: f64,
    ) -> Stepped {
        let moves = Moves(
            nodes
                .iter()
                .map(|node| {
                    let mut moved = crate::views::NodeMove::rest(node);
                    moved.values[0] = Some(value);
                    moved
                })
                .collect(),
        );
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let stepped = GrownNode::step(world, grown, nodes, Some(&moves), false);
            if !stepped.growing || std::time::Instant::now() > until {
                return stepped;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[cfg(feature = "lsystem")]
    #[test]
    fn a_growths_failure_goes_once_the_node_wants_what_it_shows_again() {
        let bushy = scene(
            json!([{"plant": {"source": "omega: F\nF -> F[+F][-F][&F][^F]F", "steps": "n"}}]),
        );
        let nodes: Vec<&SceneNode> = bushy.nodes.iter().collect();
        let (mut world, mut grown) = stage();
        let stepped = settle(&mut world, &mut grown, &nodes, 2.0);
        assert!(stepped.came && stepped.failed.is_none(), "{stepped:?}");
        let stepped = settle(&mut world, &mut grown, &nodes, 9.0);
        assert!(
            stepped.failed.is_some(),
            "past the modules' cap: {stepped:?}"
        );
        let stepped = settle(&mut world, &mut grown, &nodes, 2.0);
        assert_eq!(
            stepped,
            Stepped::default(),
            "the plant of 2 steps shows, as it did, and nothing failed or grows"
        );
    }

    #[cfg(feature = "texture")]
    #[test]
    fn a_textures_repeat_that_names_a_value_lays_it_as_often_as_the_value_says() {
        let tiled = scene(json!([{"box": [1, 1, 1],
            "texture": {"config": {"$type": "Brick"}, "size": 16, "repeat": "tiles"}}]));
        let nodes: Vec<&SceneNode> = tiled.nodes.iter().collect();
        let (mut world, mut grown) = stage();
        let stepped = settle(&mut world, &mut grown, &nodes, 4.0);
        assert!(stepped.came && stepped.failed.is_none(), "{stepped:?}");
        let material = world
            .get::<MeshMaterial3d<StandardMaterial>>(grown[0].entity)
            .expect("the box's own material");
        let made = world
            .resource::<Assets<StandardMaterial>>()
            .get(&material.0)
            .unwrap();
        assert_eq!(
            made.uv_transform,
            bevy::math::Affine2::from_scale(Vec2::splat(4.0))
        );
    }

    /// What `scene`'s first node grows at rest, each name read as its field's default.
    #[cfg(any(
        feature = "avatar",
        feature = "lsystem",
        feature = "shape",
        feature = "ground",
        feature = "texture"
    ))]
    fn grown(scene: &Scene) -> Result<Grown, String> {
        let node = &scene.nodes[0];
        grow(node, &wanted_of(node, None), false)
    }

    #[cfg(any(feature = "lsystem", feature = "shape", feature = "ground"))]
    #[test]
    fn each_engine_reads_its_node_as_it_is_put_and_grows_it_with_bounds_round_its_origin() {
        let mut each = Vec::new();
        #[cfg(feature = "lsystem")]
        each.push(json!([{"plant": {"source": "omega: F\nF -> F[+F]F", "steps": 3, "angle": 30}}]));
        #[cfg(feature = "shape")]
        each.push(json!([{"building": {"rules": "Lot --> Extrude(6) Comp(Faces) { Top: Roof | Side: Wall }", "lot": [8, 6]}}]));
        #[cfg(feature = "ground")]
        each.extend([
            json!([{"terrain": {"size": 17, "height": 2, "noise": "fbm", "seed": 3}}]),
            json!([{"terrain": {"heights": [[0, 1], [1, 2]], "spacing": 0.5}}]),
        ]);
        for nodes in each {
            let scene = scene(nodes.clone());
            scene.check().unwrap();
            let checked =
                check_scene(&scene).unwrap_or_else(|failure| panic!("{nodes}: {failure:?}"));
            let [(_, bounds)] = checked.as_slice() else {
                panic!("{nodes}: one grown node");
            };
            let [low, high] = bounds;
            assert!(
                low.iter()
                    .zip(high)
                    .all(|(low, high)| low.is_finite() && low <= high),
                "{nodes}: {bounds:?}"
            );
            let grown = grown(&scene).unwrap_or_else(|why| panic!("{nodes}: {why}"));
            assert!(!grown.parts.is_empty() && grown.triangles() > 0, "{nodes}");
        }
    }

    #[cfg(feature = "shape")]
    #[test]
    fn a_building_names_its_lot_when_it_derives_from_no_rule_and_its_parts_take_a_colour_by_their_name()
     {
        let walls = scene(
            json!([{"building": {"rules": "Lot --> Extrude(3) Comp(Faces) { Side: Wall | Top: Roof }"}}]),
        );
        let grown = grown(&walls).unwrap();
        let colors: std::collections::BTreeSet<[u8; 3]> =
            grown.parts.iter().map(|part| part.color).collect();
        assert_eq!(
            colors.len(),
            2,
            "the walls and the roof each a colour of their own"
        );
    }

    #[cfg(feature = "lsystem")]
    #[test]
    fn a_grammar_that_does_not_read_is_refused_at_its_place_and_one_past_the_cap_does_not_grow() {
        let bad = scene(json!([{"group": [{"plant": {"source": "omega: F(\nF -> F"}}]}]));
        let failure = check_scene(&bad).unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.contains("content.nodes[0].group[0].plant"),
            "{}",
            failure.message
        );
        let bushy =
            scene(json!([{"plant": {"source": "omega: F\nF -> F[+F][-F][&F][^F]F", "steps": 9}}]));
        let why = match grown(&bushy) {
            Ok(_) => panic!("a plant of over a million triangles grows"),
            Err(why) => why,
        };
        assert!(
            why.contains("triangles") || why.contains("modules"),
            "{why}"
        );
    }

    #[cfg(feature = "lsystem")]
    #[test]
    fn a_plant_gives_at_most_16_prop_shapes_and_its_prop_scale_reads_a_name_held_to_its_range() {
        let with_shapes = |count: u16| {
            let shapes: serde_json::Map<String, serde_json::Value> = (0..count)
                .map(|number| (number.to_string(), json!("leaf")))
                .collect();
            scene(json!([{"plant": {"source": "omega: ~", "props": shapes}}]))
        };
        let full = with_shapes(16);
        full.check().unwrap();
        check_scene(&full).unwrap();
        let failure = with_shapes(17).check().unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.contains(".plant.props` gives 17 shapes"),
            "{}",
            failure.message
        );
        let too_large = scene(json!([{"plant": {"source": "omega: ~", "prop_scale": 2000}}]));
        let failure = too_large.check().unwrap_err();
        assert!(
            failure.message.contains("plant.prop_scale"),
            "{}",
            failure.message
        );
        let named = scene(json!([{"plant": {"source": "omega: ~", "prop_scale": "size"}}]));
        named.check().unwrap();
        let names: Vec<&str> = named.nodes[0]
            .grown_names()
            .into_iter()
            .map(|name| name.as_str())
            .collect();
        assert_eq!(names, ["size"], "a name the board's state declares");
        let read = |value: Option<f64>| match named.nodes[0].grown_at(&|_| value) {
            Some(GrownAt::Plant(at)) => at.prop_scale,
            _ => panic!("a plant reads as one"),
        };
        assert_eq!(read(Some(0.5)), 0.5);
        assert_eq!(read(Some(5000.0)), 1000.0, "held to its range");
        assert_eq!(read(None), 1.0, "1 where the name holds no number");
    }

    #[test]
    #[cfg(feature = "lsystem")]
    fn a_plants_finalization_tropism_and_elasticity_are_held_to_their_rules_and_read_names() {
        let refused = |plant: serde_json::Value| {
            let failure = scene(json!([{ "plant": plant }])).check().unwrap_err();
            assert_eq!(failure.code, Code::BadContent, "{}", failure.message);
            failure.message
        };
        let source = "omega: F";
        assert!(
            refused(json!({"source": source, "elasticity": 1001})).contains("plant.elasticity")
        );
        assert!(
            refused(json!({"source": source, "elasticity": -1001})).contains("plant.elasticity")
        );
        // One at or under 0 bends the plant by none, and Overlands takes it, so it is taken here.
        scene(json!([{"plant": {"source": source, "elasticity": -0.5}}]))
            .check()
            .unwrap();
        assert!(
            refused(json!({"source": source, "tropism": [0, -1001, 0]}))
                .contains("plant.tropism[1]")
        );
        let long = "B -> F\n".repeat(symbios_canvas_protocol::grown::MAX_GROWN_TEXT / 7 + 1);
        assert!(
            refused(json!({"source": source, "finalization": long})).contains("plant.finalization")
        );
        // A blank finalization is none, as Overlands writes a generator without one.
        let blank = scene(json!([{"plant": {"source": source, "finalization": " \n"}}]));
        blank.check().unwrap();
        check_scene(&blank).unwrap();
        // One that does not read is refused at its place, on its own line, a node's define in place of its own.
        let unread = scene(json!([{"plant": {
            "source": "#define m 1\nomega: B",
            "finalization": "#define m 2\nB",
            "define": {"m": 3}
        }}]));
        unread.check().unwrap();
        let failure = check_scene(&unread).unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure
                .message
                .contains("`content.nodes[0].plant.finalization` does not grow a plant")
                && failure.message.contains("line 2"),
            "{}",
            failure.message
        );
        // A source's line that is no rule is refused too, as Overlands refuses it, on its own line, where a node's
        // define the source lacks is set before it.
        let unread = scene(json!([{"plant": {
            "source": "omega: F\n// a comment\nF F",
            "define": {"m": 3}
        }}]));
        unread.check().unwrap();
        let failure = check_scene(&unread).unwrap_err();
        assert!(
            failure
                .message
                .contains("`content.nodes[0].plant.source` does not grow a plant")
                && failure.message.contains("line 3"),
            "{}",
            failure.message
        );
        let named = scene(json!([{"plant": {
            "source": source,
            "elasticity": "bend",
            "tropism": [0, "down", 0.5]
        }}]));
        named.check().unwrap();
        let names: Vec<&str> = named.nodes[0]
            .grown_names()
            .into_iter()
            .map(|name| name.as_str())
            .collect();
        assert_eq!(
            names,
            ["bend", "down"],
            "the names the board's state declares"
        );
        let read = |value: Option<f64>| match named.nodes[0].grown_at(&|_| value) {
            Some(GrownAt::Plant(at)) => (at.elasticity, at.tropism),
            _ => panic!("a plant reads as one"),
        };
        assert_eq!(read(Some(-2.0)), (-2.0, Some([0.0, -2.0, 0.5])));
        assert_eq!(
            read(Some(5000.0)),
            (1000.0, Some([0.0, 1000.0, 0.5])),
            "held to their ranges"
        );
        assert_eq!(
            read(None),
            (0.0, Some([0.0, 0.0, 0.5])),
            "0 where a name holds no number"
        );
        let plain = scene(json!([{"plant": {"source": source}}]));
        match plain.nodes[0].grown_at(&|_| None) {
            Some(GrownAt::Plant(at)) => assert_eq!((at.elasticity, at.tropism), (0.0, None)),
            _ => panic!("a plant reads as one"),
        }
    }

    #[cfg(feature = "texture")]
    #[test]
    fn a_texture_lays_its_fields_over_its_generators_defaults_and_refuses_one_it_lacks() {
        let textured = scene(
            json!([{"box": [1, 1, 1], "texture": {"config": {"$type": "Brick"}, "size": 32}}]),
        );
        check_scene(&textured).unwrap();
        let grown = grown(&textured).unwrap();
        assert!(grown.texture.is_some());
        for (config, says) in [
            (
                json!({"$type": "Brick", "mortar": "thick"}),
                "content.nodes[0].texture",
            ),
            (json!({"$type": "Nothing"}), "content.nodes[0].texture"),
        ] {
            let refused = scene(json!([{"box": [1, 1, 1], "texture": {"config": config}}]));
            let failure = check_scene(&refused).unwrap_err();
            assert!(
                failure.message.contains(says),
                "{config}: {}",
                failure.message
            );
        }
    }

    #[cfg(feature = "avatar")]
    #[test]
    fn an_avatar_rolls_from_a_seed_and_refuses_a_face_or_a_gesture_it_lacks() {
        let rolled =
            scene(json!([{"avatar": {"seed": 7, "archetype": "quadruped", "face": "happy"}}]));
        check_scene(&rolled).unwrap();
        assert!(grown(&rolled).unwrap().body.is_some());
        for avatar in [
            json!({"seed": 7, "face": "smug"}),
            json!({"seed": 7, "pose": {"name": "Moonwalk"}}),
        ] {
            let refused = scene(json!([{ "avatar": avatar }]));
            let failure = check_scene(&refused).unwrap_err();
            assert_eq!(failure.code, Code::BadContent, "{avatar}");
        }
    }

    #[test]
    fn a_build_names_what_it_lacks_by_its_feature() {
        let lacked = lacked();
        for (key, feature) in &lacked {
            assert!(
                ADAPTERS
                    .iter()
                    .any(|(named, by, built)| named == feature && by == key && !*built),
                "{key}"
            );
        }
        assert_eq!(
            lacked.len(),
            ADAPTERS.iter().filter(|(_, _, built)| !built).count()
        );
    }
}
