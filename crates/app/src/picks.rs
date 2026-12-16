//! Points on a model (canvas #23): what a click on a 3D view hits, and where a note at a point of a scene shows.
//!
//! - Each stage keeps a [`Picking`] of what its scene shows ([`crate::views`]): every mesh entity of the stage, its
//!   surface in the scene's space, with the innermost node with an id round it, and the ground, a surface without a
//!   node. Bevy's own mesh picking finds no triangles in a model, whose meshes live in the render world alone, so the
//!   picking holds copies of the meshes' positions and indices ([`PickMesh`]), taken in the main world before the
//!   render world takes their data, and casts against them with a ray test of its own, each mesh tried first against
//!   its bounds. A copy of [`HIERARCHY_TRIANGLES`] triangles or more builds a bounding volume hierarchy over them
//!   ([`hierarchy`]) on a thread of Bevy's async compute pool, as a model of millions of triangles takes long to
//!   build it, and is tried triangle by triangle until it is there; a smaller one always is. A model is picked as it
//!   stands at rest: a skinned or morphed mesh in its bind pose.
//! - Each surface is hit from the sides the view draws ([`Sides`]): the canvas's own solids and its ground from the
//!   front, as their back faces are culled; a model's meshes as their glTF materials say, from the front for a
//!   single-sided one, glTF's default, and from both sides for a double-sided one.
//! - A click on a view casts a ray from the stage's camera through the spot clicked, within the view's image as it is
//!   drawn ([`View::ray_at`]); the nearest surface hit is the click's point, with its normal, its node and the point in
//!   the node's own space, and the glTF mesh's name when a model's mesh was hit and has one ([`Hit`]). The ground is
//!   hit where it is drawn, a hair under its height, so that a click hits what shows there, a plane lying on it among
//!   them, and a hit on it gives the point where the ray crosses its height ([`Picking::ground`], canvas #66). The pass
//!   picks with the stage's picking as the stage published it, so that a click is taken in the pass it falls in, the
//!   window's and the stand-in's alike.
//! - A note at a point of a scene is a pin over the view, where the point lands through the camera ([`View::pins`]):
//!   hidden while the point is off the view or behind the camera, and while a ray from the camera to it hits something
//!   nearer by more than a small share of its distance ([`PIN_TOLERANCE`]). Pins wait, hidden, until every hierarchy
//!   of the picking is there ([`Picking::ready`]), so that a view's pins never cost a frame more than a few
//!   microseconds each, and never show through what a hierarchy still to come would hide them behind.

pub mod hierarchy;

use std::sync::{Arc, OnceLock};

use bevy::log::debug;
use bevy::math::{Affine3A, Dir3, Vec3, Vec3A};
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
use bevy::prelude::Transform;
use bevy::shape::{Aabb3d, Ray3d};
use bevy::tasks::{AsyncComputeTaskPool, TaskPool};
use bevy_egui::egui;
use symbios_canvas_protocol::scene::Pose;
use symbios_canvas_protocol::{Id, Point};

use hierarchy::{Bounds, Hierarchy, Triangles};

/// How much nearer than a pin's point something a ray from the camera hits may be, as a share of the point's distance
/// from the camera, before it hides the pin: a point on a surface hits that surface itself, within what 32-bit floats
/// tell apart.
pub const PIN_TOLERANCE: f32 = 0.005;

/// The fewest triangles of a mesh's copy that build a hierarchy over them ([`PickMesh::shared`]): a ray tries fewer
/// one by one in about as long as it takes to pass through the boxes, a microsecond or two in a release build.
pub const HIERARCHY_TRIANGLES: usize = 512;

/// The sides of a surface's faces that a ray hits, by the winding of each face's corners in its mesh's own space: its
/// front is the side they run counter-clockwise from, as glTF and Bevy have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sides {
    /// Its faces' fronts only, as the renderer draws a surface whose back faces it culls.
    Front,
    /// Its faces' backs only, as the renderer draws a surface whose front faces it culls, or a mesh mirrored by its
    /// transform whose back faces it culls.
    Back,
    /// Both, as the renderer draws a surface it culls nothing of.
    Both,
}

impl Sides {
    /// The sides the renderer draws of a mesh placed by `to_scene` with a material that culls `cull`, faces as they
    /// wind on the screen: a transform that mirrors, its determinant below 0, turns the faces' winding there, and the
    /// renderer culls by that.
    pub fn drawn(cull: Option<bevy::render::render_resource::Face>, to_scene: &Affine3A) -> Self {
        use bevy::render::render_resource::Face;
        let shown = match cull {
            None => Self::Both,
            Some(Face::Back) => Self::Front,
            Some(Face::Front) => Self::Back,
        };
        match (shown, to_scene.matrix3.determinant() < 0.0) {
            (Self::Front, true) => Self::Back,
            (Self::Back, true) => Self::Front,
            (shown, _) => shown,
        }
    }
}

/// The positions and indices of a mesh, copied for picking: a triangle list, its bounds in its own space, and the
/// hierarchy over its triangles once it is built, for a copy that builds one.
#[derive(Debug, PartialEq)]
pub struct PickMesh {
    positions: Vec<[f32; 3]>,
    indices: Option<Vec<u32>>,
    bounds: Aabb3d,
    hierarchy: OnceLock<Hierarchy>,
}

impl PickMesh {
    /// The copy of `mesh`, while it holds its data in the main world: its positions and its indices, when it is a list
    /// of triangles with positions; none otherwise, as a mesh of lines or points has no surface to hit.
    pub fn of(mesh: &Mesh) -> Option<Self> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
            return None;
        }
        let positions = mesh
            .try_attribute(Mesh::ATTRIBUTE_POSITION)
            .ok()?
            .as_float3()?
            .to_vec();
        let indices = match mesh.try_indices() {
            Ok(Indices::U16(indices)) => Some(indices.iter().copied().map(u32::from).collect()),
            Ok(Indices::U32(indices)) => Some(indices.clone()),
            Err(_) => None,
        };
        let (min, max) = positions.iter().fold(
            (Vec3A::splat(f32::INFINITY), Vec3A::splat(f32::NEG_INFINITY)),
            |(min, max), position| {
                let position = Vec3A::from(*position);
                (min.min(position), max.max(position))
            },
        );
        (min.cmple(max).all()).then_some(Self {
            positions,
            indices,
            bounds: Aabb3d { min, max },
            hierarchy: OnceLock::new(),
        })
    }

    /// The copy of `mesh` ([`PickMesh::of`]), to be shared by every stage that shows it: one of
    /// [`HIERARCHY_TRIANGLES`] or more starts to build its hierarchy on a thread of Bevy's async compute pool, as
    /// building it for millions of triangles in the frame would stall the window, and is tried triangle by triangle
    /// until it is there. The thread lets go of the copy as it is done, and builds nothing for a copy dropped before
    /// it starts.
    pub fn shared(mesh: &Mesh) -> Option<Arc<Self>> {
        let copy = Arc::new(Self::of(mesh)?);
        if copy.builds_hierarchy() {
            let building = Arc::downgrade(&copy);
            AsyncComputeTaskPool::get_or_init(TaskPool::default)
                .spawn(async move {
                    if let Some(copy) = building.upgrade() {
                        let started = std::time::Instant::now();
                        let built = copy.hierarchy().bytes();
                        debug!(
                            "the pick copy of a mesh of {} triangles built its hierarchy, {built} bytes, in {:?}; \
                             the copy holds {} bytes with it",
                            copy.triangles().count(),
                            started.elapsed(),
                            copy.bytes()
                        );
                    }
                })
                .detach();
        }
        Some(copy)
    }

    /// Its triangles.
    fn triangles(&self) -> Triangles<'_> {
        Triangles {
            positions: &self.positions,
            indices: self.indices.as_deref(),
        }
    }

    /// Whether it builds a hierarchy over its triangles: when it has [`HIERARCHY_TRIANGLES`] or more.
    fn builds_hierarchy(&self) -> bool {
        self.triangles().count() >= HIERARCHY_TRIANGLES
    }

    /// Its hierarchy, built now, in the caller's thread, when it is not there yet.
    pub fn hierarchy(&self) -> &Hierarchy {
        self.hierarchy
            .get_or_init(|| Hierarchy::build(self.triangles()))
    }

    /// Whether a ray tries it as it will for good: a copy that builds no hierarchy at once, one that builds one once
    /// it is there.
    pub fn ready(&self) -> bool {
        !self.builds_hierarchy() || self.hierarchy.get().is_some()
    }

    /// The bytes it holds: its positions, its indices and its hierarchy, once there.
    pub fn bytes(&self) -> usize {
        self.positions.len() * 12
            + self.indices.as_ref().map_or(0, |indices| indices.len() * 4)
            + self.hierarchy.get().map_or(0, Hierarchy::bytes)
    }

    /// The nearest of its triangles that a ray from `origin` along `toward`, in its own space, hits from `sides`,
    /// nearer than `nearest`, with its distance in units of `toward`'s length: through its hierarchy once it is
    /// there, triangle by triangle before, and only when the ray enters its bounds nearer than `nearest`.
    fn cast(
        &self,
        origin: Vec3A,
        toward: Vec3A,
        sides: Sides,
        nearest: f32,
    ) -> Option<(f32, usize)> {
        let bounds = Bounds {
            min: self.bounds.min,
            max: self.bounds.max,
        };
        bounds.enters(origin, toward, toward.recip(), nearest)?;
        match self.hierarchy.get() {
            Some(hierarchy) => hierarchy.cast(self.triangles(), origin, toward, sides, nearest),
            None => hierarchy::cast_each(self.triangles(), origin, toward, sides, nearest),
        }
    }
}

/// One surface a ray can hit: a mesh's copy, where it stands in the scene, the innermost node with an id round it by
/// its place among the picking's nodes, the glTF mesh's name, and the sides of its faces the view draws.
#[derive(Debug)]
pub struct Surface {
    /// The mesh's copy.
    pub mesh: Arc<PickMesh>,
    /// From the mesh's space to the scene's.
    pub to_scene: Affine3A,
    /// The innermost node with an id round it, by its place in [`Picking::nodes`]; none for the ground, and for a
    /// surface no node with an id holds.
    pub node: Option<usize>,
    /// The glTF mesh's name, for a model's mesh whose file names it.
    pub mesh_name: Option<String>,
    /// The sides of its faces a ray hits, as the view draws them; a ray goes through the other.
    pub sides: Sides,
}

/// What a click on a stage's view can hit: its surfaces, and each node with an id, with where its own space stands in
/// the scene's, which a note at a point of the node is placed by.
#[derive(Debug, Default)]
pub struct Picking {
    /// Every surface of the stage, the ground's among them.
    pub surfaces: Vec<Surface>,
    /// Each node with an id, with the transform from its own space to the scene's.
    pub nodes: Vec<(Id, Affine3A)>,
    /// The ground's surface, by its place among them, and how far under its height it is drawn, in metres
    /// ([`crate::views`]): a ray hits it where it is drawn, as every other surface, so that a click hits what shows
    /// there, and the point of a hit on it is where the ray crosses its height (canvas #66).
    pub ground: Option<(usize, f32)>,
}

/// The nearest surface a ray hit.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// Where, in the scene's space.
    pub point: Vec3,
    /// How far from the ray's origin, in the scene's metres.
    pub distance: f32,
    /// The surface's normal there, of length 1, facing the ray's origin.
    pub normal: Vec3,
    /// The innermost node with an id round the surface, with the point in the node's own space.
    pub node: Option<(Id, Vec3)>,
    /// The glTF mesh's name, for a model's mesh whose file names it.
    pub mesh: Option<String>,
}

impl Picking {
    /// The nearest surface `ray` hits, in front of its origin, from a side of it the view draws; none when it hits
    /// nothing. The ray is carried into each mesh's own space, its direction unscaled, so that a distance along it
    /// there is one in the scene.
    pub fn cast(&self, ray: Ray3d) -> Option<Hit> {
        let mut nearest = f32::INFINITY;
        let mut found: Option<(usize, usize)> = None;
        for (index, surface) in self.surfaces.iter().enumerate() {
            let to_mesh = surface.to_scene.inverse();
            let origin = to_mesh.transform_point3a(Vec3A::from(ray.origin));
            let toward = to_mesh.transform_vector3a(Vec3A::from(*ray.direction));
            if let Some((distance, triangle)) =
                surface.mesh.cast(origin, toward, surface.sides, nearest)
            {
                nearest = distance;
                found = Some((index, triangle));
            }
        }
        let (place, triangle) = found?;
        let surface = &self.surfaces[place];
        let distance = match self.ground {
            // The ground, drawn a hair under its height, is hit where the ray crosses its height.
            Some((ground, sink)) if ground == place && ray.direction.y < 0.0 => {
                (nearest - sink / -ray.direction.y).max(0.0)
            }
            _ => nearest,
        };
        let [a, b, c] = surface
            .mesh
            .triangles()
            .corners(triangle)?
            .map(|corner| Vec3::from(surface.to_scene.transform_point3a(corner)));
        let point = ray.get_point(distance);
        // The normal of the triangle as it stands in the scene, from its corners there, so that a scale that is not
        // the same along each axis leaves it upright; turned to face the camera, as the face clicked is the one seen.
        let across = (b - a).cross(c - a);
        let normal = match across.try_normalize() {
            Some(normal) if normal.dot(*ray.direction) > 0.0 => -normal,
            Some(normal) => normal,
            None => -*ray.direction,
        };
        let node = surface.node.and_then(|index| {
            let (id, to_scene) = self.nodes.get(index)?;
            Some((id.clone(), to_scene.inverse().transform_point3(point)))
        });
        Some(Hit {
            point,
            distance,
            normal,
            node,
            mesh: surface.mesh_name.clone(),
        })
    }

    /// Whether a ray tries each of its surfaces as it will for good ([`PickMesh::ready`]): what a view's pins wait
    /// for.
    pub fn ready(&self) -> bool {
        self.surfaces.iter().all(|surface| surface.mesh.ready())
    }

    /// Where the point `at` of a note stands in the scene: in the space of the node `node`, or in the scene's own
    /// without one; none when the picking has no node of that id, or the point is not finite in the GPU's numbers.
    pub fn anchor(&self, at: [f64; 3], node: Option<&Id>) -> Option<Vec3> {
        let point = Vec3::new(at[0] as f32, at[1] as f32, at[2] as f32);
        let point = match node {
            Some(node) => {
                let (_, to_scene) = self.nodes.iter().find(|(id, _)| id == node)?;
                to_scene.transform_point3(point)
            }
            None => point,
        };
        point.is_finite().then_some(point)
    }
}

/// What a click on a scene hit besides where it fell, as the `send` event of the item's `do` carries it: the node and
/// the point in its space, the surface's normal and the glTF mesh's name, each number rounded to 0.001.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    /// The innermost node with an id round the surface hit.
    pub node: Option<Id>,
    /// With `node`, the point hit in the node's own space.
    pub at: Option<[f64; 3]>,
    /// The surface's normal, facing the camera, of length 1.
    pub normal: [f64; 3],
    /// The glTF mesh's name, for a model's mesh whose file names it.
    pub mesh: Option<String>,
}

/// `number` rounded to 0.001, as a point of a scene is written; 0 for -0, so that a point reads alike every way.
pub fn thousandths(number: f32) -> f64 {
    let rounded = (f64::from(number) * 1000.0).round() / 1000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// `point`'s three numbers, each rounded to 0.001 ([`thousandths`]).
pub fn rounded(point: Vec3) -> [f64; 3] {
    [point.x, point.y, point.z].map(thousandths)
}

impl Hit {
    /// Where a note at this hit is, as the person's pick of the spot puts it, and the stand-in's `note` step: the point
    /// in the space of the innermost node with an id round the surface, with that node, or in the scene's own without
    /// one, rounded to 0.001.
    pub fn noted(&self) -> ([f64; 3], Option<Id>) {
        match &self.node {
            Some((node, at)) => (rounded(*at), Some(node.clone())),
            None => (rounded(self.point), None),
        }
    }

    /// The `send` event's `point` of a click that made this hit, and the rest of what it carries.
    pub fn sent(&self) -> (Point, Picked) {
        let (node, at) = match &self.node {
            Some((node, at)) => (Some(node.clone()), Some(rounded(*at))),
            None => (None, None),
        };
        (
            Point::Scene(rounded(self.point)),
            Picked {
                node,
                at,
                normal: rounded(self.normal),
                mesh: self.mesh.clone(),
            },
        )
    }
}

/// Where a stage's camera stands for `pose`, looking at its target, y up: as the stage places it, and as a click's ray
/// and a pin are reckoned from.
pub fn camera_transform(pose: &Pose) -> Transform {
    let eye = scene_point(pose.eye());
    let target = scene_point(pose.target);
    Transform::from_translation(eye).looking_at(target, Vec3::Y)
}

/// How far a stage's camera at `pose` draws, its far plane, in metres along the way it looks: 100 times its distance
/// from its target, and at least 1,000 m. Its near plane is a thousandth of the distance, and at least a millimetre
/// ([`near_plane`]).
pub fn far_plane(pose: &Pose) -> f32 {
    (pose.distance as f32 * 100.0).max(1000.0)
}

/// How near a stage's camera at `pose` draws, its near plane, in metres: a thousandth of its distance from its target,
/// and at least a millimetre.
pub fn near_plane(pose: &Pose) -> f32 {
    (pose.distance as f32 * 1e-3).max(1e-3)
}

/// A point of a scene, in the GPU's numbers.
pub fn scene_point([x, y, z]: [f64; 3]) -> Vec3 {
    Vec3::new(x as f32, y as f32, z as f32)
}

/// A 3D view as a pass drew it: its place, the pixels of its image, the camera's pose there and the stage's picking,
/// when its stage has one for the scene the pass drew.
#[derive(Debug, Clone)]
pub struct View {
    /// Where its image is drawn, in points.
    pub place: egui::Rect,
    /// Its image's width and height, in pixels, whose shape the camera's projection takes.
    pub pixels: [u32; 2],
    /// Where its camera is, as the pass has it.
    pub pose: Pose,
    /// What a click on it can hit; none while its stage has none for the scene drawn, as while its models load.
    pub picking: Option<Arc<Picking>>,
}

impl View {
    /// The camera's half height at a distance of 1, and the image's width over its height.
    fn lens(&self) -> (f32, f32) {
        let tan = (self.pose.fov.to_radians() as f32 / 2.0).tan();
        let aspect = self.pixels[0] as f32 / self.pixels[1].max(1) as f32;
        (tan, aspect)
    }

    /// The ray from the camera through the spot `at` of the view, as its image is drawn at its place; none for a spot
    /// beside it.
    pub fn ray_at(&self, at: egui::Pos2) -> Option<Ray3d> {
        if !self.place.contains(at) {
            return None;
        }
        self.ray_toward(at)
    }

    /// The ray from the camera toward the spot `at`, in the view or beside it, cast as the camera would cast it there
    /// were its image larger: what a drag that leaves the view follows (canvas #56). None for a view of no size.
    pub fn ray_toward(&self, at: egui::Pos2) -> Option<Ray3d> {
        if !self.place.is_positive() {
            return None;
        }
        let across = 2.0 * (at.x - self.place.min.x) / self.place.width() - 1.0;
        let up = 1.0 - 2.0 * (at.y - self.place.min.y) / self.place.height();
        let (tan, aspect) = self.lens();
        let camera = camera_transform(&self.pose);
        // The camera looks along its own -z, its x to the right and its y up, as Bevy's cameras do.
        let toward = camera.rotation * Vec3::new(across * tan * aspect, up * tan, -1.0);
        Some(Ray3d::new(camera.translation, Dir3::new(toward).ok()?))
    }

    /// What a click at the spot `at` of the view hits: none beside the view, while its stage has no picking, or on
    /// nothing.
    pub fn hit_at(&self, at: egui::Pos2) -> Option<Hit> {
        self.picking.as_ref()?.cast(self.ray_at(at)?)
    }

    /// Where the scene's point `point` shows on the view, in points; none behind the camera, or off the view.
    pub fn project(&self, point: Vec3) -> Option<egui::Pos2> {
        let camera = camera_transform(&self.pose);
        let seen = camera.compute_affine().inverse().transform_point3(point);
        // In front of the camera's near plane, as the stage's camera sets it.
        let near = (self.pose.distance as f32 * 1e-3).max(1e-3);
        if -seen.z < near {
            return None;
        }
        let (tan, aspect) = self.lens();
        let across = seen.x / (-seen.z * tan * aspect);
        let up = seen.y / (-seen.z * tan);
        if !(across.abs() <= 1.0 && up.abs() <= 1.0) {
            return None;
        }
        Some(egui::pos2(
            self.place.min.x + (across + 1.0) / 2.0 * self.place.width(),
            self.place.min.y + (1.0 - up) / 2.0 * self.place.height(),
        ))
    }

    /// Where a pin of the scene's point `point` shows on the view: where it lands ([`View::project`]), unless a ray
    /// from the camera to it hits something nearer by more than [`PIN_TOLERANCE`] of its distance; none while the
    /// stage has no picking.
    pub fn pin_at(&self, point: Vec3) -> Option<egui::Pos2> {
        let picking = self.picking.as_ref()?;
        let shown = self.project(point)?;
        let eye = camera_transform(&self.pose).translation;
        let away = point.distance(eye);
        let toward = Dir3::new(point - eye).ok()?;
        match picking.cast(Ray3d::new(eye, toward)) {
            Some(hit) if hit.distance < away * (1.0 - PIN_TOLERANCE) => None,
            _ => Some(shown),
        }
    }

    /// Where the pin of each of `anchors`, a point of a note and the node whose space it is in, shows on the view, in
    /// their order: none for one hidden ([`View::pin_at`]), and for one whose node the picking lacks; none for any
    /// while the picking is not ready ([`Picking::ready`]).
    pub fn pins(&self, anchors: &[([f64; 3], Option<Id>)]) -> Vec<Option<egui::Pos2>> {
        let ready = self.picking.as_ref().is_some_and(|picking| picking.ready());
        anchors
            .iter()
            .map(|(at, node)| {
                if !ready {
                    return None;
                }
                let point = self.picking.as_ref()?.anchor(*at, node.as_ref())?;
                self.pin_at(point)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// A cube of side 1 round its origin, as the canvas's solids make one.
    fn cube() -> Arc<PickMesh> {
        Arc::new(PickMesh::of(&Cuboid::new(1.0, 1.0, 1.0).into()).unwrap())
    }

    use bevy::prelude::Cuboid;

    #[test]
    fn a_mesh_of_triangles_is_copied_with_its_bounds_and_one_of_lines_is_not() {
        let copy = cube();
        assert_eq!(copy.bounds.min, Vec3A::splat(-0.5));
        assert_eq!(copy.bounds.max, Vec3A::splat(0.5));
        assert_eq!(copy.indices.as_ref().map(Vec::len), Some(36));
        let lines = Mesh::new(
            PrimitiveTopology::LineList,
            bevy::asset::RenderAssetUsages::default(),
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0.0_f32; 3], [1.0, 0.0, 0.0]],
        );
        assert_eq!(PickMesh::of(&lines), None);
    }

    #[test]
    fn a_ray_hits_the_nearest_surface_with_its_normal_facing_back_and_the_point_in_its_nodes_space()
    {
        // A box of 1 m standing 2 m along z, turned about y, its node scaled twice along x; another behind it.
        let near = Transform::from_xyz(0.0, 0.0, 2.0).with_scale(Vec3::new(2.0, 1.0, 1.0));
        let far = Transform::from_xyz(0.0, 0.0, -3.0);
        let picking = Picking {
            ground: None,
            surfaces: vec![
                Surface {
                    mesh: cube(),
                    to_scene: far.compute_affine(),
                    node: None,
                    mesh_name: Some("Far".into()),
                    sides: Sides::Front,
                },
                Surface {
                    mesh: cube(),
                    to_scene: near.compute_affine(),
                    node: Some(0),
                    mesh_name: None,
                    sides: Sides::Front,
                },
            ],
            nodes: vec![(id("near"), near.compute_affine())],
        };
        let ray = Ray3d::new(Vec3::new(0.5, 0.25, 10.0), Dir3::NEG_Z);
        let hit = picking.cast(ray).unwrap();
        assert!(
            (hit.point - Vec3::new(0.5, 0.25, 2.5)).length() < 1e-5,
            "{hit:?}"
        );
        assert!((hit.distance - 7.5).abs() < 1e-5);
        assert!((hit.normal - Vec3::Z).length() < 1e-5, "{hit:?}");
        let (node, at) = hit.node.clone().unwrap();
        assert_eq!(node, id("near"));
        assert!((at - Vec3::new(0.25, 0.25, 0.5)).length() < 1e-5, "{at}");
        let (point, picked) = hit.sent();
        assert_eq!(point, Point::Scene([0.5, 0.25, 2.5]));
        assert_eq!(picked.at, Some([0.25, 0.25, 0.5]));
        assert_eq!(picked.normal, [0.0, 0.0, 1.0]);
        // Beside the near box the far one is hit, with no node and its mesh's name.
        let beside = picking
            .cast(Ray3d::new(Vec3::new(0.0, 0.0, 10.0), Dir3::NEG_Z))
            .unwrap();
        assert_eq!(beside.node.as_ref().map(|(id, _)| id), Some(&id("near")));
        let past = picking
            .cast(Ray3d::new(Vec3::new(0.0, 0.0, -1.0), Dir3::NEG_Z))
            .unwrap();
        assert_eq!((past.node, past.mesh.as_deref()), (None, Some("Far")));
        // From inside a culled box its faces are seen from behind, and the ray goes through them.
        assert_eq!(
            picking.cast(Ray3d::new(Vec3::new(0.0, 0.0, -3.0), Dir3::Y)),
            None
        );
        assert_eq!(
            picking.cast(Ray3d::new(Vec3::new(0.0, 0.0, 10.0), Dir3::Z)),
            None
        );
    }

    #[test]
    fn a_ray_hits_the_ground_where_it_is_drawn_and_gives_the_point_where_it_crosses_its_height() {
        use bevy::prelude::{MeshBuilder, Meshable, Plane3d};
        let flat = |size: f32| {
            Arc::new(PickMesh::of(&Plane3d::default().mesh().size(size, size).build()).unwrap())
        };
        // The ground drawn a centimetre under its height, 0, first as a stage lists it; a rug at its height, x and z
        // within 1; and a tile half a centimetre under the drawn ground, x from 2 to 4.
        let sink = 0.01;
        let tile = Affine3A::from_translation(Vec3::new(3.0, -0.015, 0.0));
        let surface = |mesh, to_scene, node| Surface {
            mesh,
            to_scene,
            node,
            mesh_name: None,
            sides: Sides::Front,
        };
        let picking = Picking {
            ground: Some((0, sink)),
            surfaces: vec![
                surface(
                    flat(20.0),
                    Affine3A::from_translation(Vec3::new(0.0, -sink, 0.0)),
                    None,
                ),
                surface(flat(2.0), Affine3A::IDENTITY, Some(0)),
                surface(flat(2.0), tile, Some(1)),
            ],
            nodes: vec![(id("rug"), Affine3A::IDENTITY), (id("tile"), tile)],
        };
        // Down at a slant, as a camera looks, to the point (x, 0, 0).
        let slant = Dir3::new(Vec3::new(0.0, -1.0, -1.0)).unwrap();
        let cast = |x: f32| {
            picking
                .cast(Ray3d::new(Vec3::new(x, 5.0, 5.0), slant))
                .unwrap()
        };

        let rug = cast(0.5);
        assert_eq!(rug.node.map(|(node, _)| node), Some(id("rug")));
        // Past the rug, the ground: at the point where the ray crosses its height, not where it is drawn.
        let ground = cast(6.0);
        assert_eq!(ground.node, None);
        assert!(
            (ground.point - Vec3::new(6.0, 0.0, 0.0)).length() < 1e-5,
            "{ground:?}"
        );
        assert!(
            (ground.distance - 5.0 * 2_f32.sqrt()).abs() < 1e-5,
            "{ground:?}"
        );
        assert_eq!(ground.sent().1.normal, [0.0, 1.0, 0.0]);
        // The tile under the drawn ground is hidden, as the view draws it: the ground is hit there.
        let over_tile = cast(3.0);
        assert_eq!(over_tile.node, None, "{over_tile:?}");
        assert!(
            (over_tile.point - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-5,
            "{over_tile:?}"
        );
    }

    #[test]
    fn a_models_face_is_hit_from_behind_too_its_normal_turned_to_face_the_ray() {
        let picking = Picking {
            ground: None,
            surfaces: vec![Surface {
                mesh: cube(),
                to_scene: Affine3A::IDENTITY,
                node: None,
                mesh_name: None,
                sides: Sides::Both,
            }],
            nodes: Vec::new(),
        };
        // From inside, up: the top face, seen from below.
        let hit = picking
            .cast(Ray3d::new(Vec3::ZERO, Dir3::Y))
            .expect("a face of a model is hit from either side");
        assert!(
            (hit.point - Vec3::new(0.0, 0.5, 0.0)).length() < 1e-5,
            "{hit:?}"
        );
        assert!((hit.normal - Vec3::NEG_Y).length() < 1e-5, "{hit:?}");
    }

    #[test]
    fn numbers_are_rounded_to_thousandths_and_no_zero_is_negative() {
        assert_eq!(thousandths(0.123_456), 0.123);
        assert_eq!(thousandths(-0.000_2), 0.0);
        assert!(thousandths(-0.000_2).is_sign_positive());
        assert_eq!(rounded(Vec3::new(1.0, -2.5, 3.000_49)), [1.0, -2.5, 3.0]);
    }

    /// A ball of radius 1 round its origin, of 64 by 32 rows of squares: about 4,000 triangles, enough to build a
    /// hierarchy over.
    fn ball() -> PickMesh {
        let mesh = bevy::prelude::Meshable::mesh(&bevy::prelude::Sphere::new(1.0)).uv(64, 32);
        PickMesh::of(&mesh).unwrap()
    }

    /// A picking of `mesh` alone, as it stands, with no node, hit from `sides`.
    fn alone(mesh: Arc<PickMesh>, sides: Sides) -> Picking {
        Picking {
            ground: None,
            surfaces: vec![Surface {
                mesh,
                to_scene: Affine3A::IDENTITY,
                node: None,
                mesh_name: None,
                sides,
            }],
            nodes: Vec::new(),
        }
    }

    #[test]
    fn a_large_mesh_is_hit_through_its_hierarchy_where_it_was_hit_triangle_by_triangle_and_its_pins_wait_for_it()
     {
        let mesh = Arc::new(ball());
        assert!(mesh.builds_hierarchy() && !mesh.ready(), "not built yet");
        let picking = alone(Arc::clone(&mesh), Sides::Front);
        assert!(!picking.ready());
        let rays: Vec<Ray3d> = (0..300)
            .map(|k| {
                let k = k as f32;
                let origin = Vec3::new(3.0 * (k * 0.7).sin(), 2.0 * (k * 0.3).cos(), 3.0);
                let target = Vec3::new((k * 0.11).sin(), (k * 0.17).cos(), 0.0) * 1.2;
                Ray3d::new(origin, Dir3::new(target - origin).unwrap())
            })
            .collect();
        let each: Vec<Option<Hit>> = rays.iter().map(|ray| picking.cast(*ray)).collect();
        assert!(each.iter().filter(|hit| hit.is_some()).count() > 100);
        // A view of it places no pin while the hierarchy is still to come.
        let view = View {
            place: egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(64.0, 48.0)),
            pixels: [64, 48],
            pose: Pose {
                yaw: 0.0,
                pitch: 0.0,
                distance: 4.0,
                target: [0.0, 0.0, 0.0],
                fov: 45.0,
            },
            picking: Some(Arc::new(alone(Arc::clone(&mesh), Sides::Front))),
        };
        let front = [([0.0, 0.0, 1.0], None)];
        assert_eq!(view.pins(&front), [None], "it waits for the hierarchy");

        let bytes = mesh.bytes();
        mesh.hierarchy();
        assert!(mesh.ready() && picking.ready());
        assert!(mesh.bytes() > bytes, "the hierarchy counts with the copy");
        for (ray, each) in rays.iter().zip(&each) {
            let through = picking.cast(*ray);
            match (each, &through) {
                (Some(each), Some(through)) => {
                    assert!(
                        (each.distance - through.distance).abs() < 1e-5,
                        "{each:?} {through:?}"
                    );
                    assert!(
                        (each.point - through.point).length() < 1e-4,
                        "{each:?} {through:?}"
                    );
                }
                _ => assert_eq!(each, &through, "{ray:?}"),
            }
        }
        let pin = view.pins(&front)[0].expect("its front shows, now that the hierarchy is there");
        assert!((pin - view.place.center()).length() < 1e-3, "{pin:?}");
        assert_eq!(
            view.pins(&[([0.0, 0.0, -1.0], None)]),
            [None],
            "its back is hidden by its front"
        );
    }

    #[test]
    fn a_shared_copy_builds_its_hierarchy_on_another_thread_and_a_small_one_builds_none() {
        let mesh = bevy::prelude::Meshable::mesh(&bevy::prelude::Sphere::new(1.0)).uv(64, 32);
        let copy = PickMesh::shared(&mesh).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !copy.ready() {
            assert!(std::time::Instant::now() < until, "the hierarchy comes");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(copy.hierarchy.get().is_some());
        let small = PickMesh::shared(&Cuboid::new(1.0, 1.0, 1.0).into()).unwrap();
        assert!(small.ready() && !small.builds_hierarchy());
        assert!(small.hierarchy.get().is_none());
    }

    #[test]
    fn a_mesh_of_tiny_triangles_scaled_up_is_hit_as_one_of_metres() {
        for side in [1e-1_f32, 1e-2, 1e-3, 3e-4, 2e-4, 1e-4] {
            let mesh = Arc::new(PickMesh::of(&Cuboid::new(side, side, side).into()).unwrap());
            let to_scene = Transform::from_scale(Vec3::splat(2.0 / side)).compute_affine();
            let picking = Picking {
                ground: None,
                surfaces: vec![Surface {
                    mesh,
                    to_scene,
                    node: None,
                    mesh_name: None,
                    sides: Sides::Front,
                }],
                nodes: Vec::new(),
            };
            let hit = picking
                .cast(Ray3d::new(Vec3::new(0.3, 0.2, 10.0), Dir3::NEG_Z))
                .unwrap_or_else(|| panic!("a box of {side} m scaled to 2 m is hit"));
            assert!(
                (hit.point - Vec3::new(0.3, 0.2, 1.0)).length() < 1e-3,
                "{side}: {hit:?}"
            );
        }
    }

    #[test]
    fn a_surface_is_hit_from_the_sides_its_material_draws_turned_where_its_transform_mirrors() {
        use bevy::render::render_resource::Face;
        let plain = Affine3A::IDENTITY;
        let mirrored = Transform::from_scale(Vec3::new(-1.0, 1.0, 1.0)).compute_affine();
        // glTF's default, single-sided: the back culled, the front hit.
        assert_eq!(Sides::drawn(Some(Face::Back), &plain), Sides::Front);
        assert_eq!(Sides::drawn(None, &plain), Sides::Both, "double-sided");
        assert_eq!(Sides::drawn(Some(Face::Front), &plain), Sides::Back);
        // A mirroring transform turns the winding the renderer culls by: glTF's loader culls the front of a mesh its
        // own node mirrors, which keeps the mesh's own front drawn.
        assert_eq!(Sides::drawn(Some(Face::Front), &mirrored), Sides::Front);
        assert_eq!(Sides::drawn(Some(Face::Back), &mirrored), Sides::Back);
        assert_eq!(Sides::drawn(None, &mirrored), Sides::Both);
        // From inside a single-sided box every face is seen from behind: nothing is hit, as nothing is drawn.
        let inside = alone(cube(), Sides::drawn(Some(Face::Back), &plain));
        assert_eq!(inside.cast(Ray3d::new(Vec3::ZERO, Dir3::NEG_Z)), None);
        let double = alone(cube(), Sides::drawn(None, &plain));
        assert!(double.cast(Ray3d::new(Vec3::ZERO, Dir3::NEG_Z)).is_some());
    }

    /// The positions and indices of the first primitive of a GLB's first mesh, read by hand, as the critic of #23 read
    /// the joint test's terrain.
    fn glb_mesh(path: &str) -> (Vec<[f32; 3]>, Vec<u32>) {
        let file = std::fs::read(path).unwrap();
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let length = word(12);
        let json: serde_json::Value = serde_json::from_slice(&file[20..20 + length]).unwrap();
        let bin = &file[20 + length + 8..];
        let view = |accessor: &serde_json::Value| {
            let view = &json["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
                + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
            (start, accessor["count"].as_u64().unwrap() as usize)
        };
        let primitive = &json["meshes"][0]["primitives"][0];
        let accessor =
            |name: &serde_json::Value| &json["accessors"][name.as_u64().unwrap() as usize];
        let (start, count) = view(accessor(&primitive["attributes"]["POSITION"]));
        let positions = bin[start..start + count * 12]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|b| [0, 4, 8].map(|at| f32::from_le_bytes(b[at..at + 4].try_into().unwrap())))
            .collect();
        let indices = accessor(&primitive["indices"]);
        assert_eq!(indices["componentType"], 5125, "u32 indices");
        let (start, count) = view(indices);
        let indices = bin[start..start + count * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        (positions, indices)
    }

    /// Measures the hierarchy on a large model: the GLB at `CANVAS_PICK_GLB`, as the joint test's terrain. Its build,
    /// its bytes, one click's cast through the middle of a view of 640 by 400, and the 200 pins of a board's notes at
    /// points spread over it, placed again after a turn of a degree, as each frame of a drag places them. Run by name,
    /// with `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, on a model from outside the tree"]
    fn measure_the_hierarchy_on_a_large_model() {
        use std::time::Instant;
        let Ok(path) = std::env::var("CANVAS_PICK_GLB") else {
            panic!("set CANVAS_PICK_GLB to the GLB to measure");
        };
        let (positions, indices) = glb_mesh(&path);
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_indices(Indices::U32(indices));
        let started = Instant::now();
        let copy = Arc::new(PickMesh::of(&mesh).unwrap());
        let copied = started.elapsed();
        let before = copy.bytes();
        let started = Instant::now();
        copy.hierarchy();
        let built = started.elapsed();
        eprintln!(
            "copy: {} triangles, {:.1} MB, taken in {copied:?}; hierarchy: {:.1} MB, built in {built:?}",
            copy.triangles().count(),
            before as f64 / 1e6,
            (copy.bytes() - before) as f64 / 1e6,
        );
        let picking = Arc::new(Picking {
            ground: None,
            surfaces: vec![Surface {
                mesh: Arc::clone(&copy),
                to_scene: Affine3A::IDENTITY,
                node: Some(0),
                mesh_name: None,
                sides: Sides::Both,
            }],
            nodes: vec![(id("terrain"), Affine3A::IDENTITY)],
        });
        let pixels = [640, 400];
        let place = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(640.0, 400.0));
        let view = View {
            place,
            pixels,
            pose: Pose {
                yaw: 30.0,
                pitch: 35.0,
                distance: 30.0,
                target: [0.0, 2.0, 0.0],
                fov: 45.0,
            },
            picking: Some(picking),
        };
        let started = Instant::now();
        let hit = view.hit_at(place.center());
        eprintln!(
            "one click's cast: {:?}, hit {:?}",
            started.elapsed(),
            hit.map(|hit| hit.point)
        );
        // 200 points on the model, as a board's 200 notes may be, from spots spread over the view.
        let mut anchors = Vec::new();
        for row in 0..20 {
            for column in 0..32 {
                let at = egui::pos2(10.0 + 20.0 * column as f32, 10.0 + 20.0 * row as f32);
                if let Some(Hit {
                    node: Some((node, at)),
                    ..
                }) = view.hit_at(at)
                    && anchors.len() < 200
                {
                    anchors.push((rounded(at), Some(node)));
                }
            }
        }
        let started = Instant::now();
        let shown = view
            .pins(&anchors)
            .iter()
            .filter(|pin| pin.is_some())
            .count();
        eprintln!(
            "{} pins placed in {:?}, {shown} shown",
            anchors.len(),
            started.elapsed()
        );
        let mut turned = view.clone();
        turned.pose = turned.pose.orbited(1.0, 0.0);
        let started = Instant::now();
        let shown = turned
            .pins(&anchors)
            .iter()
            .filter(|pin| pin.is_some())
            .count();
        eprintln!(
            "placed again after a turn of a degree in {:?}, {shown} shown",
            started.elapsed()
        );
    }
}
