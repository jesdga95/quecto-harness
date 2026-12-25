//! Effects that apply to a whole subtree, and gradients beyond the two stops a quad has.

use crate::{
    Bounds, Corners, Edges, Hsla, Pixels, Point, Radians, ScaledPixels, Size, TransformationMatrix,
    point, px, size,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{rc::Rc, sync::Arc, time::Duration};

/// The most stops a [`Gradient`] can hold.
pub const MAX_GRADIENT_STOPS: usize = 8;

/// The shape a [`Gradient`] runs along. Points and sizes are fractions of the bounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum GradientKind {
    /// As CSS `linear-gradient`: 0 degrees runs upward, 90 to the right.
    Linear {
        /// The CSS angle in degrees.
        angle: f32,
    },
    /// An ellipse around `center` that reaches the last stop at `radius`.
    Radial {
        /// The center.
        center: [f32; 2],
        /// Half the width and height of the ellipse.
        radius: [f32; 2],
    },
    /// As CSS `conic-gradient`: clockwise around `center`, starting `from` degrees past up.
    Conic {
        /// The center.
        center: [f32; 2],
        /// The start angle in degrees.
        from: f32,
    },
}

/// A gradient over premultiplied sRGB, which is how a browser blends between stops.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Gradient {
    /// The shape.
    pub kind: GradientKind,
    /// Positions from 0 to 1 in ascending order with their colors. Two stops at one
    /// position make a hard edge.
    pub stops: Vec<(f32, Hsla)>,
    /// When set, only a band this wide inside the border is painted.
    pub ring: Option<Pixels>,
}

impl Gradient {
    fn new(kind: GradientKind, stops: impl IntoIterator<Item = (f32, Hsla)>) -> Self {
        let stops: Vec<(f32, Hsla)> = stops.into_iter().collect();
        debug_assert!(
            (1..=MAX_GRADIENT_STOPS).contains(&stops.len()),
            "a gradient takes 1 to {MAX_GRADIENT_STOPS} stops"
        );
        Self {
            kind,
            stops,
            ring: None,
        }
    }

    /// A linear gradient at a CSS angle in degrees.
    pub fn linear(angle: f32, stops: impl IntoIterator<Item = (f32, Hsla)>) -> Self {
        Self::new(GradientKind::Linear { angle }, stops)
    }

    /// A radial gradient. For CSS `closest-side` at the middle, pass a center and radius
    /// of one half.
    pub fn radial(
        center: Point<f32>,
        radius: Size<f32>,
        stops: impl IntoIterator<Item = (f32, Hsla)>,
    ) -> Self {
        let kind = GradientKind::Radial {
            center: [center.x, center.y],
            radius: [radius.width, radius.height],
        };
        Self::new(kind, stops)
    }

    /// A conic gradient starting `from` degrees clockwise from up.
    pub fn conic(
        center: Point<f32>,
        from: f32,
        stops: impl IntoIterator<Item = (f32, Hsla)>,
    ) -> Self {
        let kind = GradientKind::Conic {
            center: [center.x, center.y],
            from,
        };
        Self::new(kind, stops)
    }

    /// Paints only a band this wide inside the border.
    pub fn ring(mut self, width: impl Into<Pixels>) -> Self {
        self.ring = Some(width.into());
        self
    }
}

/// What applies to a subtree as one picture, the way CSS composites a layer.
#[derive(Clone)]
pub struct GroupEffects {
    /// Opacity of the whole group, so overlapping children don't show through each other.
    pub opacity: f32,
    /// Moves the group.
    pub translate: Point<Pixels>,
    /// Scales the group about [`Self::origin`].
    pub scale: Size<f32>,
    /// Turns the group clockwise about [`Self::origin`].
    pub rotate: Radians,
    /// The fixed point of scale and rotation, as a fraction of the bounds.
    pub origin: Point<f32>,
    /// Clips what is inside to the bounds with these corner radii.
    pub clip: Option<Corners<Pixels>>,
    /// Fades the group out toward each edge of the bounds over these widths.
    pub fade: Edges<Pixels>,
    /// Gaussian blur of the group, as the standard deviation.
    pub blur: Pixels,
    /// Gaussian blur of what is behind the bounds, as the standard deviation.
    pub backdrop_blur: Pixels,
    /// Saturation of what is behind the bounds. 1 leaves it as it is.
    pub backdrop_saturate: f32,
    /// Corner radii of the backdrop.
    pub backdrop_radii: Corners<Pixels>,
    /// Keeps the rendered group and draws it again while this stays the same. It has to
    /// change whenever anything inside looks different.
    pub cache_key: Option<u64>,
    /// The content has no detail finer than a few pixels, so it may be kept at a quarter
    /// of the resolution, which takes a sixteenth of the memory.
    pub smooth: bool,
    /// Poses the group over time without the window being painted again.
    pub animation: Option<GroupAnimation>,
}

impl Default for GroupEffects {
    fn default() -> Self {
        Self {
            opacity: 1.,
            translate: Point::default(),
            scale: size(1., 1.),
            rotate: Radians(0.),
            origin: point(0.5, 0.5),
            clip: None,
            fade: Edges::default(),
            blur: px(0.),
            backdrop_blur: px(0.),
            backdrop_saturate: 1.,
            backdrop_radii: Corners::default(),
            cache_key: None,
            smooth: false,
            animation: None,
        }
    }
}

impl GroupEffects {
    /// Whether these move what is inside away from where it was laid out.
    pub(crate) fn is_transformed(&self) -> bool {
        self.translate != Point::default()
            || self.scale != size(1., 1.)
            || self.rotate.0 != 0.
            || self.animation.is_some()
    }
}

/// A change to a group's effects at one moment of an animation.
#[derive(Clone, Copy, Debug)]
pub struct GroupPose {
    /// Added to the translation.
    pub translate: Point<Pixels>,
    /// Multiplied into the scale.
    pub scale: Size<f32>,
    /// Added to the rotation.
    pub rotate: Radians,
    /// Multiplied into the opacity.
    pub opacity: f32,
}

impl Default for GroupPose {
    fn default() -> Self {
        Self {
            translate: Point::default(),
            scale: size(1., 1.),
            rotate: Radians(0.),
            opacity: 1.,
        }
    }
}

/// A pose as a function of the time since the app started.
#[derive(Clone)]
pub struct GroupAnimation {
    pub(crate) interval: Duration,
    pub(crate) pose: Arc<dyn Fn(Duration) -> GroupPose + Send + Sync>,
}

impl GroupAnimation {
    /// Asks for a new pose at most every `interval`.
    pub fn new(
        interval: Duration,
        pose: impl Fn(Duration) -> GroupPose + Send + Sync + 'static,
    ) -> Self {
        Self {
            interval,
            pose: Arc::new(pose),
        }
    }
}

/// The matrix that carries a point of a group to where it is shown, in whatever unit the
/// translation and origin are given in.
pub(crate) fn group_matrix(
    origin: Point<f32>,
    translate: Point<f32>,
    scale: Size<f32>,
    rotate: f32,
) -> TransformationMatrix {
    let at = |p: Point<f32>| point(ScaledPixels(p.x), ScaledPixels(p.y));
    TransformationMatrix::unit()
        .translate(at(origin + translate))
        .rotate(Radians(rotate))
        .scale(scale)
        .translate(at(point(-origin.x, -origin.y)))
}

pub(crate) fn apply(matrix: &TransformationMatrix, p: Point<f32>) -> Point<f32> {
    let m = matrix.rotation_scale;
    point(
        m[0][0] * p.x + m[0][1] * p.y + matrix.translation[0],
        m[1][0] * p.x + m[1][1] * p.y + matrix.translation[1],
    )
}

pub(crate) fn invert(matrix: &TransformationMatrix) -> TransformationMatrix {
    let m = matrix.rotation_scale;
    let determinant = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    if determinant.abs() < 1e-9 {
        return TransformationMatrix {
            rotation_scale: [[0., 0.], [0., 0.]],
            translation: [f32::MIN, f32::MIN],
        };
    }
    let rotation_scale = [
        [m[1][1] / determinant, -m[0][1] / determinant],
        [-m[1][0] / determinant, m[0][0] / determinant],
    ];
    let mut inverse = TransformationMatrix {
        rotation_scale,
        translation: [0., 0.],
    };
    let back = apply(
        &inverse,
        point(matrix.translation[0], matrix.translation[1]),
    );
    inverse.translation = [-back.x, -back.y];
    inverse
}

/// The smallest upright rectangle around a transformed one.
pub(crate) fn transformed_bounds(
    matrix: &TransformationMatrix,
    bounds: Bounds<f32>,
) -> Bounds<f32> {
    let corners = [
        bounds.origin,
        bounds.top_right(),
        bounds.bottom_left(),
        bounds.bottom_right(),
    ]
    .map(|corner| apply(matrix, corner));
    let mut low = corners[0];
    let mut high = corners[0];
    for corner in &corners[1..] {
        low = point(low.x.min(corner.x), low.y.min(corner.y));
        high = point(high.x.max(corner.x), high.y.max(corner.y));
    }
    Bounds::from_corners(low, high)
}

fn inside_rounded(bounds: Bounds<Pixels>, radii: Corners<Pixels>, p: Point<Pixels>) -> bool {
    if !bounds.contains(&p) {
        return false;
    }
    let right = p.x > bounds.center().x;
    let bottom = p.y > bounds.center().y;
    let radius = match (right, bottom) {
        (false, false) => radii.top_left,
        (true, false) => radii.top_right,
        (false, true) => radii.bottom_left,
        (true, true) => radii.bottom_right,
    }
    .0;
    let edge_x = if right {
        (bounds.right() - p.x).0
    } else {
        (p.x - bounds.left()).0
    };
    let edge_y = if bottom {
        (bounds.bottom() - p.y).0
    } else {
        (p.y - bounds.top()).0
    };
    let (dx, dy) = ((radius - edge_x).max(0.), (radius - edge_y).max(0.));
    dx * dx + dy * dy <= radius * radius
}

/// What a hitbox inside a group has to pass before its own bounds are tested.
pub(crate) struct HitGroup {
    /// Carries a screen point into the group.
    pub inverse: TransformationMatrix,
    pub clip: Option<(Bounds<Pixels>, Corners<Pixels>)>,
    /// The clip around the group, in the space outside it.
    pub outer_mask: Bounds<Pixels>,
    pub parent: Option<Rc<HitGroup>>,
}

impl HitGroup {
    /// The point as the content of the group sees it, unless it falls outside.
    pub(crate) fn local(&self, screen: Point<Pixels>) -> Option<Point<Pixels>> {
        let outer = match &self.parent {
            Some(parent) => parent.local(screen)?,
            None => screen,
        };
        if !self.outer_mask.contains(&outer) {
            return None;
        }
        let local = apply(&self.inverse, point(outer.x.0, outer.y.0)).map(px);
        if let Some((bounds, radii)) = self.clip
            && !inside_rounded(bounds, radii, local)
        {
            return None;
        }
        Some(local)
    }

    /// The point as the content of the group sees it, whether or not it falls inside.
    pub(crate) fn map(&self, screen: Point<Pixels>) -> Point<Pixels> {
        let outer = self
            .parent
            .as_ref()
            .map_or(screen, |parent| parent.map(screen));
        apply(&self.inverse, point(outer.x.0, outer.y.0)).map(px)
    }
}
