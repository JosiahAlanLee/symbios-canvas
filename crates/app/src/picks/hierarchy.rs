//! The triangles of a mesh's pick copy, and a bounding volume hierarchy over them (canvas #23): boxes in boxes, each
//! bounding the triangles under it, so that a ray tries the few triangles of the boxes it passes through rather than
//! every triangle of the mesh. A model of 1.6 million triangles cost 4.8 ms a ray in a release build tried triangle by
//! triangle, and a view's pins cast one ray each on every frame its camera moves; through the hierarchy a ray costs a
//! few microseconds.
//!
//! - The hierarchy is built once for a copy, from the triangles' boxes, each box split in two where the surface area
//!   heuristic over [`BINS`] bins along its longest axis says, until a box holds at most [`LEAF`] triangles. A node is
//!   32 bytes and each triangle has a place in the order of the leaves, 4 bytes: about 18 bytes a triangle in all.
//! - A ray is tried in the mesh's own space, its direction carried there unscaled, so that the distance along it is
//!   the scene's distance, whatever the scale of the mesh: each surface of a picking is tried with the nearest hit so
//!   far, and the boxes farther than it are passed by.
//! - The test of a ray against a triangle ([`hit`]) counts a ray as running along the triangle's plane by the angle
//!   between them, not by a fixed number, so that a tiny triangle of a mesh scaled up is hit as a large one is: Bevy's
//!   own test compares with `f32::EPSILON` and misses triangles of 0.3 mm a side, whatever their scale.
//!
//! The module uses only the vector type of its parent, so that a release bench builds it alone.

use super::{Sides, Vec3A};

/// The most triangles a leaf of the hierarchy holds: fewer would take more nodes, about 32 bytes for each 3
/// triangles, for a ray that is already cheap.
pub const LEAF: usize = 8;

/// How many bins along a box's longest axis the split of a box weighs, as the binned surface area heuristic does.
pub const BINS: usize = 12;

/// The least sine of the angle between a ray and a triangle's plane for the ray to hit the triangle: a ray nearer to
/// running along the plane passes it by, as its hit would be lost in 32-bit rounding. A share of the triangle's own
/// size, not a fixed number.
pub const GRAZING: f32 = 1e-6;

/// The triangles of a mesh: its positions, three at a time in the order `indices` gives, or in their own order
/// without them.
#[derive(Debug, Clone, Copy)]
pub struct Triangles<'a> {
    /// Each corner's place in the mesh's space.
    pub positions: &'a [[f32; 3]],
    /// The positions of each triangle's corners, three at a time.
    pub indices: Option<&'a [u32]>,
}

impl Triangles<'_> {
    /// How many triangles there are.
    pub fn count(&self) -> usize {
        self.indices.map_or(self.positions.len(), <[u32]>::len) / 3
    }

    /// The corners of the `n`th triangle; none for one that names a position the mesh has not.
    pub fn corners(&self, n: usize) -> Option<[Vec3A; 3]> {
        let corner = |k: usize| {
            let at = match self.indices {
                Some(indices) => *indices.get(3 * n + k)? as usize,
                None => 3 * n + k,
            };
            self.positions
                .get(at)
                .map(|position| Vec3A::from(*position))
        };
        Some([corner(0)?, corner(1)?, corner(2)?])
    }
}

/// Where a ray hits the triangle `corners`, as the distance along `toward` from `origin`, in units of `toward`'s
/// length, `length`: none when it misses it, passes behind its origin, runs along its plane ([`GRAZING`]), or meets a
/// side of it that `sides` lets through. The front of a triangle is the side its corners run counter-clockwise from,
/// as glTF and Bevy have it. Möller and Trumbore's test.
pub fn hit(
    [a, b, c]: [Vec3A; 3],
    origin: Vec3A,
    toward: Vec3A,
    length: f32,
    sides: Sides,
) -> Option<f32> {
    let one = b - a;
    let other = c - a;
    let across = toward.cross(other);
    // Positive from the front: the ray runs against the triangle's normal, `one` across `other`.
    let facing = one.dot(across);
    if facing.abs() <= GRAZING * length * one.cross(other).length() {
        return None;
    }
    let seen = match sides {
        Sides::Both => true,
        Sides::Front => facing > 0.0,
        Sides::Back => facing < 0.0,
    };
    if !seen {
        return None;
    }
    let inverse = 1.0 / facing;
    let from = origin - a;
    let u = from.dot(across) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let up = from.cross(one);
    let v = toward.dot(up) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = other.dot(up) * inverse;
    (distance >= 0.0).then_some(distance)
}

/// The nearest of `triangles` that a ray from `origin` along `toward` hits nearer than `nearest`, each tried in turn,
/// with its distance ([`hit`]): what a copy without a hierarchy, small or still waiting for its own, is tried with.
pub fn cast_each(
    triangles: Triangles<'_>,
    origin: Vec3A,
    toward: Vec3A,
    sides: Sides,
    mut nearest: f32,
) -> Option<(f32, usize)> {
    let length = toward.length();
    let mut found = None;
    for n in 0..triangles.count() {
        if let Some(corners) = triangles.corners(n)
            && let Some(distance) = hit(corners, origin, toward, length, sides)
            && distance < nearest
        {
            nearest = distance;
            found = Some(n);
        }
    }
    found.map(|n| (nearest, n))
}

/// A box, from its least corner to its greatest; empty while its least is above its greatest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// Its least corner.
    pub min: Vec3A,
    /// Its greatest corner.
    pub max: Vec3A,
}

impl Bounds {
    /// The box that holds nothing, which grows to what it is given.
    pub const EMPTY: Self = Self {
        min: Vec3A::INFINITY,
        max: Vec3A::NEG_INFINITY,
    };

    /// The box of the corners of a triangle.
    fn of([a, b, c]: &[Vec3A; 3]) -> Self {
        Self {
            min: a.min(*b).min(*c),
            max: a.max(*b).max(*c),
        }
    }

    /// Grown to hold `other` as well.
    fn grow(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }

    /// Its surface's area, 0 when it is empty: what the heuristic weighs the chance of a ray passing through it by.
    fn area(&self) -> f32 {
        let size = (self.max - self.min).max(Vec3A::ZERO);
        2.0 * (size.x * size.y + size.y * size.z + size.z * size.x)
    }

    /// How far along a ray from `origin` along `toward` it is entered, 0 for an origin within it, as long as that is
    /// no farther than `nearest`; none for a ray that passes it by, or enters it farther. `inverse` is 1 over each
    /// number of `toward`; an axis along which the ray does not move holds it only when its origin lies within the
    /// box on that axis, which the products would make a NaN of on its faces.
    pub fn enters(
        &self,
        origin: Vec3A,
        toward: Vec3A,
        inverse: Vec3A,
        nearest: f32,
    ) -> Option<f32> {
        let mut near = 0.0_f32;
        let mut far = nearest;
        for axis in 0..3 {
            if toward[axis] == 0.0 {
                if origin[axis] < self.min[axis] || origin[axis] > self.max[axis] {
                    return None;
                }
                continue;
            }
            let one = (self.min[axis] - origin[axis]) * inverse[axis];
            let other = (self.max[axis] - origin[axis]) * inverse[axis];
            near = near.max(one.min(other));
            far = far.min(one.max(other));
        }
        (near <= far).then_some(near)
    }
}

/// A box of the hierarchy: its corners, and either the two boxes it splits into, side by side in the hierarchy's list
/// from `first`, when `count` is 0, or a leaf of `count` triangles, in the hierarchy's order from `first`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],
    first: u32,
    count: u32,
}

impl Node {
    /// Its box.
    fn bounds(&self) -> Bounds {
        Bounds {
            min: Vec3A::from(self.min),
            max: Vec3A::from(self.max),
        }
    }
}

/// A bounding volume hierarchy over the triangles of a mesh: its boxes, the first holding all the others, and the
/// triangles in the order of its leaves. A triangle that names a position the mesh has not, or a corner that is not
/// finite, is left out, as no ray could hit it.
#[derive(Debug, PartialEq)]
pub struct Hierarchy {
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl Hierarchy {
    /// The hierarchy of `triangles`. It reads every triangle once a level, and holds the centre of each, 12 bytes a
    /// triangle, while it builds.
    pub fn build(triangles: Triangles<'_>) -> Self {
        let count = triangles.count();
        let mut centres = vec![[0.0_f32; 3]; count];
        let mut order = Vec::with_capacity(count);
        let mut all = Bounds::EMPTY;
        for (n, centre) in centres.iter_mut().enumerate() {
            let Some(corners) = triangles.corners(n) else {
                continue;
            };
            if !corners.iter().all(|corner| corner.is_finite()) {
                continue;
            }
            all.grow(Bounds::of(&corners));
            *centre = ((corners[0] + corners[1] + corners[2]) / 3.0).into();
            // INTENTIONAL: a mesh's copy holds at most `MAX_BOARD_TRIANGLES`, far below u32's range.
            order.push(n as u32);
        }
        if order.is_empty() {
            return Self {
                nodes: Vec::new(),
                order,
            };
        }
        let mut nodes = Vec::with_capacity(order.len() / LEAF * 2 + 1);
        nodes.push(Node::default());
        let mut pending = vec![(0_usize, 0_usize, order.len(), all)];
        while let Some((index, start, end, bounds)) = pending.pop() {
            let node = &mut nodes[index];
            node.min = bounds.min.into();
            node.max = bounds.max.into();
            // INTENTIONAL: places in the order, below its length, which fits u32 as above.
            node.first = start as u32;
            if end - start <= LEAF {
                node.count = (end - start) as u32;
                continue;
            }
            let (middle, left, right) = split(triangles, &centres, &mut order[start..end]);
            let first = nodes.len();
            nodes[index].first = first as u32;
            nodes.push(Node::default());
            nodes.push(Node::default());
            pending.push((first, start, start + middle, left));
            pending.push((first + 1, start + middle, end, right));
        }
        Self { nodes, order }
    }

    /// The bytes it holds: its boxes and its order of the triangles.
    pub fn bytes(&self) -> usize {
        self.nodes.len() * std::mem::size_of::<Node>() + self.order.len() * 4
    }

    /// The nearest of `triangles`, the ones it was built of, that a ray from `origin` along `toward` hits nearer than
    /// `nearest`, with its distance ([`hit`]): each box the ray enters nearer than the nearest hit so far is tried, the
    /// nearer of two first.
    pub fn cast(
        &self,
        triangles: Triangles<'_>,
        origin: Vec3A,
        toward: Vec3A,
        sides: Sides,
        mut nearest: f32,
    ) -> Option<(f32, usize)> {
        let root = self.nodes.first()?;
        let length = toward.length();
        let inverse = toward.recip();
        let enters =
            |node: &Node, nearest: f32| node.bounds().enters(origin, toward, inverse, nearest);
        let mut found = None;
        let mut pending: Vec<(u32, f32)> = Vec::with_capacity(64);
        if let Some(distance) = enters(root, nearest) {
            pending.push((0, distance));
        }
        while let Some((index, entered)) = pending.pop() {
            if entered > nearest {
                continue;
            }
            let node = &self.nodes[index as usize];
            let first = node.first as usize;
            if node.count > 0 {
                for &n in &self.order[first..first + node.count as usize] {
                    if let Some(corners) = triangles.corners(n as usize)
                        && let Some(distance) = hit(corners, origin, toward, length, sides)
                        && distance < nearest
                    {
                        nearest = distance;
                        found = Some(n as usize);
                    }
                }
                continue;
            }
            let one = enters(&self.nodes[first], nearest).map(|distance| (first as u32, distance));
            let other = enters(&self.nodes[first + 1], nearest)
                .map(|distance| (first as u32 + 1, distance));
            // The nearer last, so that it is tried first.
            match (one, other) {
                (Some(one), Some(other)) if one.1 <= other.1 => pending.extend([other, one]),
                (Some(one), Some(other)) => pending.extend([one, other]),
                (one, other) => pending.extend(one.or(other)),
            }
        }
        found.map(|n| (nearest, n))
    }
}

/// Splits `order`, triangles of `triangles` whose centres are in `centres`, in two: where the surface area heuristic
/// over [`BINS`] bins along the longest axis of their centres' box finds the least cost, or in halves of the order
/// when their centres are all alike or the heuristic would leave a side empty. Gives back how many go first, and the
/// box of each side.
fn split(
    triangles: Triangles<'_>,
    centres: &[[f32; 3]],
    order: &mut [u32],
) -> (usize, Bounds, Bounds) {
    let centre = |n: u32| Vec3A::from(centres[n as usize]);
    let (low, high) = order
        .iter()
        .fold((Vec3A::INFINITY, Vec3A::NEG_INFINITY), |(low, high), &n| {
            (low.min(centre(n)), high.max(centre(n)))
        });
    let extent = high - low;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    if extent[axis] > 0.0 {
        let scale = BINS as f32 / extent[axis];
        // INTENTIONAL: a share of the extent times the bins, from 0 up, cut to the last bin.
        let bin_of = |n: u32| (((centre(n)[axis] - low[axis]) * scale) as usize).min(BINS - 1);
        let mut bins = [(Bounds::EMPTY, 0_usize); BINS];
        for &n in order.iter() {
            if let Some(corners) = triangles.corners(n as usize) {
                let bin = &mut bins[bin_of(n)];
                bin.0.grow(Bounds::of(&corners));
                bin.1 += 1;
            }
        }
        // The boxes and counts of the bins after each split, from the right; then from the left, weighing each.
        let mut rights = [(Bounds::EMPTY, 0_usize); BINS];
        let mut right = (Bounds::EMPTY, 0);
        for bin in (1..BINS).rev() {
            right.0.grow(bins[bin].0);
            right.1 += bins[bin].1;
            rights[bin] = right;
        }
        let mut left = (Bounds::EMPTY, 0);
        let mut best: Option<(f32, usize, Bounds, Bounds)> = None;
        for bin in 0..BINS - 1 {
            left.0.grow(bins[bin].0);
            left.1 += bins[bin].1;
            let right = rights[bin + 1];
            if left.1 == 0 || right.1 == 0 {
                continue;
            }
            let cost = left.0.area() * left.1 as f32 + right.0.area() * right.1 as f32;
            if best.is_none_or(|(least, ..)| cost < least) {
                best = Some((cost, bin, left.0, right.0));
            }
        }
        if let Some((_, last, left, right)) = best {
            let mut middle = 0;
            let mut end = order.len();
            while middle < end {
                if bin_of(order[middle]) <= last {
                    middle += 1;
                } else {
                    end -= 1;
                    order.swap(middle, end);
                }
            }
            if middle > 0 && middle < order.len() {
                return (middle, left, right);
            }
        }
    }
    let middle = order.len() / 2;
    let bounds = |part: &[u32]| {
        let mut bounds = Bounds::EMPTY;
        for &n in part {
            if let Some(corners) = triangles.corners(n as usize) {
                bounds.grow(Bounds::of(&corners));
            }
        }
        bounds
    };
    let (left, right) = order.split_at(middle);
    (middle, bounds(left), bounds(right))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of `side` by `side` squares, each two triangles, over x and z from 0 to `side`, its height a wave.
    fn terrain(side: usize) -> (Vec<[f32; 3]>, Vec<u32>) {
        let height = |x: usize, z: usize| ((x as f32) * 0.37).sin() + ((z as f32) * 0.23).cos();
        let mut positions = Vec::new();
        for z in 0..=side {
            for x in 0..=side {
                positions.push([x as f32, height(x, z), z as f32]);
            }
        }
        let at = |x: usize, z: usize| (z * (side + 1) + x) as u32;
        let mut indices = Vec::new();
        for z in 0..side {
            for x in 0..side {
                indices.extend([at(x, z), at(x, z + 1), at(x + 1, z)]);
                indices.extend([at(x + 1, z), at(x, z + 1), at(x + 1, z + 1)]);
            }
        }
        (positions, indices)
    }

    #[test]
    fn a_ray_through_the_hierarchy_hits_the_triangle_trying_each_would_at_the_same_distance() {
        let (positions, indices) = terrain(40);
        let triangles = Triangles {
            positions: &positions,
            indices: Some(&indices),
        };
        let hierarchy = Hierarchy::build(triangles);
        assert_eq!(hierarchy.order.len(), 3200);
        assert!(
            hierarchy
                .nodes
                .iter()
                .all(|node| node.count as usize <= LEAF),
            "every leaf holds at most LEAF triangles"
        );
        let mut hits = 0;
        for k in 0..2000 {
            let k = k as f32;
            let origin = Vec3A::new(
                20.0 + 30.0 * (k * 0.7).sin(),
                12.0,
                20.0 + 30.0 * (k * 0.3).cos(),
            );
            let target = Vec3A::new((k * 1.3) % 40.0, 0.0, (k * 2.9) % 40.0);
            // Unscaled, as a ray carried into a scaled mesh's space is.
            let toward = (target - origin) * 0.37;
            for sides in [Sides::Both, Sides::Front, Sides::Back] {
                let each = cast_each(triangles, origin, toward, sides, f32::INFINITY);
                let through = hierarchy.cast(triangles, origin, toward, sides, f32::INFINITY);
                // The same distance; the same triangle but where the ray meets two at an edge they share.
                match (each, through) {
                    (Some(each), Some(through)) => assert!(
                        each == through || (each.0 - through.0).abs() < 1e-5,
                        "ray {k}, {sides:?}: {each:?} {through:?}"
                    ),
                    (each, through) => assert_eq!(each, through, "ray {k}, {sides:?}"),
                }
                hits += usize::from(through.is_some());
            }
            // A nearer hit already found leaves nothing farther to find.
            if let Some((distance, _)) =
                cast_each(triangles, origin, toward, Sides::Both, f32::INFINITY)
            {
                assert_eq!(
                    hierarchy.cast(triangles, origin, toward, Sides::Both, distance * 0.5),
                    None
                );
            }
        }
        assert!(hits > 2000, "{hits}");
    }

    #[test]
    fn a_ray_along_an_axis_from_a_boxs_face_enters_it_and_one_beside_it_does_not() {
        let unit = Bounds {
            min: Vec3A::splat(-0.5),
            max: Vec3A::splat(0.5),
        };
        let toward = Vec3A::NEG_Z;
        let inverse = toward.recip();
        // On the plane of its right face, x = 0.5, running along it: inside, a NaN on that axis otherwise.
        let face = Vec3A::new(0.5, 0.25, 10.0);
        assert_eq!(unit.enters(face, toward, inverse, f32::INFINITY), Some(9.5));
        assert_eq!(
            unit.enters(face, toward, inverse, 9.0),
            None,
            "past the nearest"
        );
        let beside = Vec3A::new(0.5001, 0.25, 10.0);
        assert_eq!(unit.enters(beside, toward, inverse, f32::INFINITY), None);
        assert_eq!(
            unit.enters(Vec3A::ZERO, toward, inverse, f32::INFINITY),
            Some(0.0),
            "from inside"
        );
    }

    #[test]
    fn a_tiny_triangle_is_hit_as_a_large_one_and_a_ray_along_its_plane_is_not() {
        for side in [1.0_f32, 1e-3, 1e-4, 1e-6] {
            let corners = [
                Vec3A::ZERO,
                Vec3A::new(side, 0.0, 0.0),
                Vec3A::new(0.0, side, 0.0),
            ];
            // From in front, a ray carried into a mesh scaled up by 1 over `side`: its direction as short.
            let origin = Vec3A::new(side * 0.25, side * 0.25, side * 10.0);
            let toward = Vec3A::new(0.0, 0.0, -side);
            let length = toward.length();
            let distance =
                hit(corners, origin, toward, length, Sides::Front).expect("hit from the front");
            assert!((distance - 10.0).abs() < 1e-4, "{side}: {distance}");
            assert_eq!(
                hit(corners, origin, toward, length, Sides::Back),
                None,
                "{side}: its front"
            );
            // Along its plane: missed.
            let along = Vec3A::new(side, 0.0, 0.0);
            assert_eq!(
                hit(
                    corners,
                    Vec3A::new(-side, side * 0.25, 0.0),
                    along,
                    along.length(),
                    Sides::Both
                ),
                None
            );
        }
    }

    #[test]
    fn a_hierarchy_leaves_out_triangles_that_name_no_position_and_of_none_hits_nothing() {
        let positions = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let indices = [0, 1, 2, 0, 1, 7];
        let triangles = Triangles {
            positions: &positions,
            indices: Some(&indices),
        };
        let hierarchy = Hierarchy::build(triangles);
        assert_eq!(hierarchy.order, [0]);
        let origin = Vec3A::new(0.2, 0.2, 1.0);
        assert_eq!(
            hierarchy.cast(triangles, origin, Vec3A::NEG_Z, Sides::Both, f32::INFINITY),
            Some((1.0, 0))
        );
        let none = Triangles {
            positions: &positions,
            indices: Some(&[0, 9, 9]),
        };
        let empty = Hierarchy::build(none);
        assert_eq!(empty.bytes(), 0);
        assert_eq!(
            empty.cast(none, origin, Vec3A::NEG_Z, Sides::Both, f32::INFINITY),
            None
        );
    }
}
