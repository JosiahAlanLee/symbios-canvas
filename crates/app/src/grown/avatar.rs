//! Avatars (canvas #27): a body rolled from a seed or given by a symbios-avatar record, built on the canvas's pool by
//! the published engine (`Avatar::build_with`) and spawned by bevy_symbios_avatar's `spawn_avatar` under its node's
//! entity: a skinned body, its joints and its meshes.
//!
//! - It stands in a still pose, worked out as it is built: its idle settled from its seed for [`STILL_SECS`], its eyes
//!   open, its face in the expression its `face` names, and the gesture its `pose` names held at its point.
//! - Its node's `animation` moves it on a clock of the board, the clock's position in beats as seconds, as a model's
//!   animation plays: `idle` breathes, sways and blinks, `talk` moves its jaw over the speaking idle, `walk` walks on
//!   the spot, and a gesture of its body plays round and round over the idle, each gesture taking the engine's own
//!   time. The idle, the walk and the talk are the engine's driver, stepped in steps of [`STEP`] seconds; where the
//!   clock goes back or jumps past [`MOST_STEPPED`], the driver starts anew [`WARM_SECS`] before the clock's position,
//!   so that a snapshot of a moment poses the body alike every time. The walk's cycle and a gesture's point are pure
//!   functions of the clock's position.
//! - The engine's `AvatarPlugin` writes a pose onto the joints as it changes. Its animator, which would drive every
//!   body by a window of its own, is not added.

use bevy::ecs::system::{RunSystemOnce as _, SystemState};
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::prelude::*;
use bevy_symbios_avatar::{AvatarBody, AvatarPlugin, AvatarPose, spawn_avatar};
use symbios_avatar::anim::driver::{Inputs, level_ground};
use symbios_avatar::anim::{emote, gesture};
use symbios_avatar::{
    Archetype, Avatar, AvatarConfig, AvatarRecord, Driver, Expression, IdleConfig, Pose, Rig, Talk,
};
use symbios_canvas_protocol::grown::{Archetype as Kind, AvatarAt, AvatarGiven};
use symbios_canvas_protocol::scene::Bounds;
use symbios_canvas_protocol::{Code, Failure, SceneNode};

/// The motions a node's `animation` names for an avatar, beside its body's gestures.
pub const MOTIONS: [&str; 3] = ["idle", "walk", "talk"];

/// The seconds of one step of an avatar's driver.
const STEP: f32 = 1.0 / 60.0;

/// The seconds an avatar's driver is stepped through before the clock's position, when it starts anew there.
const WARM_SECS: f64 = 2.0;

/// The seconds of standing a still body is settled through.
const STILL_SECS: f32 = 1.0;

/// The most seconds of a clock a frame steps an avatar's driver through: past them it starts anew.
const MOST_STEPPED: f64 = 2.0;

/// The speed of a walk on the spot, in metres a second, which picks its gait.
const WALK_SPEED: f32 = 1.2;

/// The walk's cycles a second of its clock.
const WALK_CADENCE: f64 = 0.9;

/// A gesture's length in seconds where the engine gives none: its gestures' own time.
const GESTURE_SECS: f32 = 1.5;

/// Adds the engine's plugin: a pose written onto a body's joints as it changes, its skin's material, and its hair's
/// tiers.
pub fn plugin(app: &mut App) {
    app.add_plugins(AvatarPlugin);
}

/// A body built on the pool: the engine's avatar, its still pose and how shut its eyes are in it, its seed, and the
/// expression its face rests in.
pub struct Body {
    avatar: Avatar,
    still: Pose,
    closure: f32,
    seed: u64,
    face: Expression,
}

/// The record an avatar gives: its own, sanitised, or one rolled from `seed`, of its archetype.
fn record_of(given: &AvatarGiven, seed: u64) -> Result<AvatarRecord, String> {
    let mut record = match &given.record {
        Some(record) => serde_json::from_value::<AvatarRecord>(record.clone())
            .map_err(|error| error.to_string())?,
        None => {
            let archetype = match given.archetype.unwrap_or(Kind::Humanoid) {
                Kind::Humanoid => Archetype::default(),
                Kind::Quadruped => Archetype::Quadruped(Default::default()),
                Kind::Winged => Archetype::Winged(Default::default()),
            };
            // INTENTIONAL: a seed is at most 2^53 - 1 (`MAX_SEED`), which an i64 holds.
            AvatarRecord::rolled("", archetype, seed as i64)
        }
    };
    record.sanitize();
    Ok(record)
}

/// The gestures a body of `archetype` plays, where they are known before its rig is built: a person's, and a beast's
/// with a person's, as `gesture::for_body` finds them; none for a body with wings or of a plan this engine does not
/// know, whose rig tells.
fn roster_of(archetype: &Archetype) -> Option<Vec<&'static str>> {
    match archetype {
        Archetype::Humanoid(_) => Some(gesture::ROSTER.to_vec()),
        Archetype::Quadruped(_) => Some(
            emote::ROSTER
                .iter()
                .chain(gesture::ROSTER)
                .copied()
                .collect(),
        ),
        _ => None,
    }
}

/// Checks the avatar `node` gives, `given`, at `place`, as it is put: its record reads as the engine's, its face names
/// an expression, and its pose and its node's animation name what its body plays, where its plan tells that before
/// its rig is built; and gives its bounds at rest, round its feet, from its plan's size.
pub fn check(given: &AvatarGiven, node: &SceneNode, place: &str) -> Result<Bounds, Failure> {
    let at = format!("{place}.avatar");
    let record = record_of(given, 0).map_err(|why| {
        Failure::new(
            Code::BadContent,
            format!("`{at}.record` does not read as a symbios-avatar record: {why}"),
            "give the record as symbios-avatar writes it, or roll a body from a `seed`",
        )
    })?;
    if let Some(face) = &given.face
        && Expression::named(face).is_none()
    {
        let names: Vec<&str> = Expression::PRESETS.iter().map(|(name, _)| *name).collect();
        return Err(Failure::new(
            Code::BadContent,
            format!("`{at}.face` is `{face}`, which names no expression"),
            format!("name one of {}", names.join(", ")),
        ));
    }
    let roster = roster_of(&record.archetype);
    if let (Some(pose), Some(roster)) = (&given.pose, &roster)
        && !roster.contains(&pose.name.as_str())
    {
        return Err(Failure::new(
            Code::BadContent,
            format!(
                "`{at}.pose.name` is `{}`, which this body does not play",
                pose.name
            ),
            format!("name one of its gestures: {}", roster.join(", ")),
        ));
    }
    if let Some(animation) = &node.animation {
        let name = animation.name.as_str();
        let plays =
            MOTIONS.contains(&name) || roster.as_ref().is_none_or(|roster| roster.contains(&name));
        if !plays {
            let gestures = roster.unwrap_or_default().join(", ");
            return Err(Failure::new(
                Code::BadContent,
                format!(
                    "`{place}.animation.name` is `{name}`, which an avatar of this body does not play"
                ),
                format!(
                    "name one of {}, or one of its gestures: {gestures}",
                    MOTIONS.join(", ")
                ),
            ));
        }
    }
    Ok(bounds_of(&record.archetype))
}

/// Where a body of `archetype` stands, round its feet, for its scene's framing: a box of its plan's size, with room
/// for its arms, its tail and its wings.
fn bounds_of(archetype: &Archetype) -> Bounds {
    match archetype {
        Archetype::Humanoid(params) => {
            let height = f64::from(params.height);
            [
                [-0.35 * height, 0.0, -0.2 * height],
                [0.35 * height, height, 0.2 * height],
            ]
        }
        Archetype::Quadruped(params) => {
            let (height, long) = (f64::from(params.height), f64::from(params.body_length));
            let reach = 0.5 * long + 0.6 * height;
            [
                [-0.35 * height, 0.0, -reach],
                [0.35 * height, 1.5 * height, reach],
            ]
        }
        Archetype::Winged(params) => {
            let size = f64::from(params.size);
            let span = f64::from(params.wing_length).max(size);
            [[-span, 0.0, -size], [span, 1.5 * size, size]]
        }
        _ => [[-0.5, 0.0, -0.5], [0.5, 1.0, 0.5]],
    }
}

/// Builds the body `given` gives, as `at` reads its numbers, its node playing `animation`: its record, its avatar, and
/// its still pose. An error, in the canvas's words, for a record that builds no body, or a pose or an animation its
/// body does not play.
pub fn grow(given: &AvatarGiven, at: &AvatarAt, animation: Option<&str>) -> Result<Body, String> {
    let seed = at.seed.unwrap_or(0);
    let record = record_of(given, seed)?;
    let avatar = Avatar::build_with(&record, &AvatarConfig::default()).ok_or_else(|| {
        "the body does not build, as two of its limbs overlap; roll another seed".to_owned()
    })?;
    let plays = |name: &str| gesture::for_body(&avatar.rig, name);
    let refused = |name: &str| {
        format!(
            "its body does not play `{name}`: it plays {}",
            gesture::roster(&avatar.rig).join(", ")
        )
    };
    if let Some(name) = animation
        && !MOTIONS.contains(&name)
        && plays(name).is_none()
    {
        return Err(refused(name));
    }
    let face = face_of(given);
    let mut driver = Driver::seeded(seed);
    let mut stood = None;
    for _ in 0..(STILL_SECS / STEP).round() as u32 {
        stood = drive(&mut driver, &avatar, face, None, Some(0.0)).or(stood);
    }
    let (mut still, closure) = stood.unwrap_or_else(|| (Pose::rest(&avatar.rig), 0.0));
    face.apply(&avatar.rig, &mut still);
    if let Some(pose) = &given.pose {
        let clip = plays(&pose.name).ok_or_else(|| refused(&pose.name))?;
        clip.apply(&avatar.rig, &mut still, at.pose_at as f32);
    }
    Ok(Body {
        avatar,
        still,
        closure,
        seed,
        face,
    })
}

/// The expression an avatar's face rests in: its `face`, neutral when it names none.
fn face_of(given: &AvatarGiven) -> Expression {
    given
        .face
        .as_deref()
        .and_then(Expression::named)
        .unwrap_or_default()
}

/// One step of `driver` for `avatar`, its face resting in `face`: walking on the spot at the walk's point `cycle`, or
/// standing without one; its lids held at `lids`, or blinking without it. The pose it gives, with how shut its eyes
/// are; none where the engine poses nothing in the step.
fn drive(
    driver: &mut Driver,
    avatar: &Avatar,
    face: Expression,
    cycle: Option<f32>,
    lids: Option<f32>,
) -> Option<(Pose, f32)> {
    let speed = if cycle.is_some() { WALK_SPEED } else { 0.0 };
    let inputs = Inputs {
        delta: STEP,
        velocity: Vec3::new(0.0, 0.0, speed),
        cycle,
        lids,
        face,
        eyes: avatar.parts.eyes.as_ref(),
        ..Inputs::default()
    };
    driver
        .drive(&avatar.rig, &inputs, level_ground)
        .map(|driven| (driven.pose, driven.closure))
}

/// What a body's spawning takes from the world: the commands that spawn its entities, and the assets its meshes,
/// materials, images and skins go to.
type BodyParams = (
    Commands<'static, 'static>,
    ResMut<'static, Assets<Mesh>>,
    ResMut<'static, Assets<StandardMaterial>>,
    ResMut<'static, Assets<Image>>,
    ResMut<'static, Assets<SkinnedMeshInverseBindposes>>,
);

/// Spawns `body` under its node's entity, `entity`, in place of what it held, standing in its still pose.
pub fn spawn(world: &mut World, entity: Entity, body: Body) {
    let Body {
        avatar,
        still,
        closure,
        seed,
        face,
    } = body;
    // The old body's pose and motion name its joints, which went with it.
    world
        .entity_mut(entity)
        .remove::<(AvatarPose, Motion, Still)>();
    let mut state: SystemState<BodyParams> = SystemState::new(world);
    {
        let Ok((mut commands, mut meshes, mut materials, mut images, mut bindposes)) =
            state.get_mut(world)
        else {
            warn!("an avatar's body was not spawned: the world lacks the assets it is made of");
            return;
        };
        spawn_avatar(
            &mut commands,
            entity,
            avatar,
            closure,
            &mut meshes,
            &mut materials,
            &mut images,
            &mut bindposes,
        );
    }
    state.apply(world);
    world.entity_mut(entity).insert((
        AvatarPose(still.clone()),
        Still {
            pose: still,
            seed,
            face,
        },
    ));
}

/// What a body stands in while no clock moves it, and what its motion starts from: its still pose, its seed and the
/// expression its face rests in.
#[derive(Component)]
struct Still {
    pose: Pose,
    seed: u64,
    face: Expression,
}

/// A body's motion on a clock: the motion's name, its driver and its talk, and the clock's position it was stepped to
/// last, in seconds.
#[derive(Component)]
struct Motion {
    name: String,
    driver: Driver,
    talk: Talk,
    at: f64,
}

impl Motion {
    /// The motion `name` of a body of `seed`, starting at `at` seconds of its clock: the speaking idle for `talk`, the
    /// idle for the rest.
    fn new(name: &str, seed: u64, at: f64) -> Self {
        let mut driver = Driver::seeded(seed);
        if name == "talk" {
            driver.set_idle_config(IdleConfig::talking());
        }
        Self {
            name: name.to_owned(),
            driver,
            talk: Talk::seeded(seed),
            at,
        }
    }
}

/// Puts each body's pose on its joints now, as the engine's own system does in the next frame's `Update`: a body
/// spawned in place of another shows posed in the frame it comes, before the frame's transforms are propagated,
/// never once in its bind pose.
pub fn pose_now(world: &mut World) {
    if let Err(error) = world.run_system_once(bevy_symbios_avatar::spawn::apply_avatar_poses) {
        warn!("an avatar's new body takes its pose a frame late: {error}");
    }
}

/// Poses the body under `entity` as its node's animation `animation` has it at `seconds` of its clock, or in its still
/// pose without one: its motion stepped on from where it was, or anew from [`WARM_SECS`] before. Nothing for an
/// entity that holds no body yet: its body takes the clock's position as it spawns.
pub fn moved(world: &mut World, entity: Entity, animation: Option<&str>, seconds: Option<f64>) {
    let Some(still) = world.get::<Still>(entity) else {
        return;
    };
    let Some(name) = animation else {
        let pose = still.pose.clone();
        world
            .entity_mut(entity)
            .insert(AvatarPose(pose))
            .remove::<Motion>();
        return;
    };
    let (seed, face) = (still.seed, still.face);
    let seconds = seconds
        .filter(|seconds| seconds.is_finite())
        .unwrap_or(0.0)
        .max(0.0);
    let kept = world.entity_mut(entity).take::<Motion>().filter(|motion| {
        motion.name == name && motion.at <= seconds && seconds - motion.at <= MOST_STEPPED
    });
    let mut motion =
        kept.unwrap_or_else(|| Motion::new(name, seed, (seconds - WARM_SECS).max(0.0)));
    let Some(body) = world.get::<AvatarBody>(entity) else {
        return;
    };
    let avatar = &body.avatar;
    let mut posed = None;
    let mut jaw = None;
    while motion.at + f64::from(STEP) <= seconds + 1e-9 {
        motion.at += f64::from(STEP);
        let cycle = (name == "walk").then(|| (motion.at * WALK_CADENCE).fract() as f32);
        posed = drive(&mut motion.driver, avatar, face, cycle, None).or(posed);
        if name == "talk" {
            jaw = Some(motion.talk.advance(STEP));
        }
    }
    let mut pose = posed
        .map(|(pose, _)| pose)
        .or_else(|| world.get::<AvatarPose>(entity).map(|pose| pose.0.clone()))
        .unwrap_or_else(|| Pose::rest(&avatar.rig));
    if let Some(jaw) = jaw
        && let Some(pivot) = jaw_pivot(&avatar.rig)
    {
        pose.rotations[pivot] = Quat::from_rotation_x(jaw);
    }
    face.apply(&avatar.rig, &mut pose);
    if !MOTIONS.contains(&name)
        && let Some(clip) = gesture::for_body(&avatar.rig, name)
    {
        let length = f64::from(
            emote::seconds(&avatar.rig, name)
                .unwrap_or(GESTURE_SECS)
                .max(STEP),
        );
        clip.apply(&avatar.rig, &mut pose, (seconds / length).fract() as f32);
    }
    world.entity_mut(entity).insert((AvatarPose(pose), motion));
}

/// The jaw's pivot of a body of `rig`, as the engine's own viewer finds it: the parent of the tip of the chain of the
/// two marker joints. None for a body without one, as a beast's, whose pose a talk leaves.
fn jaw_pivot(rig: &Rig) -> Option<usize> {
    (0..rig.len()).find_map(|tip| {
        let pivot = rig.joints[tip].parent?;
        (rig.joints[tip].marker && rig.joints[pivot].marker).then_some(pivot)
    })
}
