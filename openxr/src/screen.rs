//! Quad and cylinder composition layer geometry and ray-screen intersection.
//!
//! Coordinates follow OpenXR's right-handed reference space: `+X` right, `+Y` up, `-Z` forward.

use crate::abi::{
    XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT, XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND,
    XR_ENVIRONMENT_BLEND_MODE_OPAQUE, XR_EYE_VISIBILITY_BOTH, XR_REFERENCE_SPACE_TYPE_LOCAL,
    XR_REFERENCE_SPACE_TYPE_VIEW, XR_TYPE_COMPOSITION_LAYER_CYLINDER_KHR,
    XR_TYPE_COMPOSITION_LAYER_QUAD, XrCompositionLayerBaseHeader, XrCompositionLayerCylinderKHR,
    XrCompositionLayerQuad, XrExtent2Df, XrExtent2Di, XrOffset2Di, XrPosef, XrQuaternionf,
    XrRect2Di, XrSpace, XrSwapchain, XrSwapchainSubImage, XrVector3f,
};
use std::f32::consts::PI;

/// Minimum and maximum physical screen width in meters.
pub const MIN_WIDTH_METERS: f32 = 0.6;
pub const MAX_WIDTH_METERS: f32 = 12.0;

/// Minimum and maximum viewing distance in meters.
pub const MIN_DISTANCE_METERS: f32 = 0.6;
pub const MAX_DISTANCE_METERS: f32 = 12.0;

/// Maximum vertical offset in meters.
pub const MAX_VERTICAL_OFFSET_METERS: f32 = 2.5;

/// Cap the cylinder's central angle at 160 degrees so the screen never wraps behind the viewer.
pub const MAX_CYLINDER_ANGLE_RAD: f32 = 160.0 * PI / 180.0;

/// Curves smaller than this threshold are submitted as a flat quad layer.
pub const FLAT_CURVE_EPSILON: f32 = 1e-4;

/// 3D vector helper for geometry and pointer ray math.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn normalized(self) -> Option<Self> {
        let len = self.length();
        if len > 1e-6 && len.is_finite() {
            Some(self.scale(1.0 / len))
        } else {
            None
        }
    }
}

impl std::ops::Add for Vec3 {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl From<Vec3> for XrVector3f {
    fn from(v: Vec3) -> Self {
        Self {
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

impl From<XrVector3f> for Vec3 {
    fn from(v: XrVector3f) -> Self {
        Self::new(v.x, v.y, v.z)
    }
}

/// Reference space that anchors the virtual screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LockMode {
    /// Fixed in the player's room (`XR_REFERENCE_SPACE_TYPE_LOCAL`).
    #[default]
    RoomLocal,
    /// Follows head rotation (`XR_REFERENCE_SPACE_TYPE_VIEW`).
    HeadFollow,
}

impl LockMode {
    pub const fn xr_reference_space_type(self) -> i32 {
        match self {
            Self::RoomLocal => XR_REFERENCE_SPACE_TYPE_LOCAL,
            Self::HeadFollow => XR_REFERENCE_SPACE_TYPE_VIEW,
        }
    }
}

/// Environment blend mode submitted with each frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    /// Dark void environment (`XR_ENVIRONMENT_BLEND_MODE_OPAQUE`).
    #[default]
    Opaque,
    /// Room passthrough behind the screen (`XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND`).
    PassthroughAlpha,
}

impl BlendMode {
    pub const fn xr_environment_blend_mode(self) -> i32 {
        match self {
            Self::Opaque => XR_ENVIRONMENT_BLEND_MODE_OPAQUE,
            Self::PassthroughAlpha => XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND,
        }
    }
}

/// Player-configurable virtual screen layout and stream dimensions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenConfig {
    /// Physical arc width of the screen in meters.
    pub width_meters: f32,
    /// Distance from the reference origin to the screen center in meters.
    pub distance_meters: f32,
    /// Curvature in `[0.0, 1.0]`: `0.0` is flat (quad), `1.0` curves concentrically around the
    /// viewer (`radius == distance_meters`), intermediate values use `radius = distance / curve`.
    pub curve: f32,
    /// Vertical offset of the screen center in meters.
    pub vertical_offset_meters: f32,
    /// Horizontal recenter yaw in radians (positive turns left around `+Y`).
    pub yaw_radians: f32,
    /// Vertical tilt pitch in radians (positive tilts upward around `+X`).
    pub pitch_radians: f32,
    /// Decoded video surface width in pixels.
    pub video_width: u32,
    /// Decoded video surface height in pixels.
    pub video_height: u32,
    /// Room-locked or head-locked reference space.
    pub lock_mode: LockMode,
    /// Opaque room or passthrough alpha blend.
    pub blend_mode: BlendMode,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        Self {
            width_meters: 2.6,
            distance_meters: 2.5,
            curve: 0.35,
            vertical_offset_meters: 0.0,
            yaw_radians: 0.0,
            pitch_radians: 0.0,
            video_width: 1920,
            video_height: 1080,
            lock_mode: LockMode::RoomLocal,
            blend_mode: BlendMode::Opaque,
        }
    }
}

/// Resolved quad geometry in reference space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadParams {
    pub pose: XrPosef,
    pub width: f32,
    pub height: f32,
}

/// Resolved cylinder geometry in reference space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CylinderParams {
    /// Center of the cylinder (NOT the screen midpoint; screen midpoint sits at `pose * (0,0,-radius)`).
    pub pose: XrPosef,
    pub radius: f32,
    pub central_angle: f32,
    pub aspect_ratio: f32,
}

/// Resolved screen geometry before wrapping into an OpenXR composition layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenShape {
    Quad(QuadParams),
    Cylinder(CylinderParams),
}

/// Concrete OpenXR composition layer ready for `xrEndFrame`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenLayer {
    Quad(XrCompositionLayerQuad),
    Cylinder(XrCompositionLayerCylinderKHR),
}

impl ScreenLayer {
    /// Returns a base-header pointer valid for the lifetime of `self`.
    pub fn as_base_header(&self) -> *const XrCompositionLayerBaseHeader {
        match self {
            Self::Quad(q) => (q as *const XrCompositionLayerQuad).cast(),
            Self::Cylinder(c) => (c as *const XrCompositionLayerCylinderKHR).cast(),
        }
    }
}

/// Result of intersecting a 3D pointer/hand ray with the virtual screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    /// Horizontal normalized coordinate in `[0.0, 1.0]` (`0.0` = left edge, `1.0` = right edge).
    pub u: f32,
    /// Vertical normalized coordinate in `[0.0, 1.0]` (`0.0` = top edge, `1.0` = bottom edge).
    pub v: f32,
    /// Ray parameter (distance in meters from `origin` along unit `direction`).
    pub distance_meters: f32,
}

impl ScreenConfig {
    /// Clamps all fields to safe, finite OpenXR ranges.
    pub fn sanitized(self) -> Self {
        let clamp_finite = |val: f32, lo: f32, hi: f32, fallback: f32| {
            if val.is_finite() {
                val.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let defaults = Self::default();
        Self {
            width_meters: clamp_finite(
                self.width_meters,
                MIN_WIDTH_METERS,
                MAX_WIDTH_METERS,
                defaults.width_meters,
            ),
            distance_meters: clamp_finite(
                self.distance_meters,
                MIN_DISTANCE_METERS,
                MAX_DISTANCE_METERS,
                defaults.distance_meters,
            ),
            curve: clamp_finite(self.curve, 0.0, 1.0, defaults.curve),
            vertical_offset_meters: clamp_finite(
                self.vertical_offset_meters,
                -MAX_VERTICAL_OFFSET_METERS,
                MAX_VERTICAL_OFFSET_METERS,
                0.0,
            ),
            yaw_radians: if self.yaw_radians.is_finite() {
                self.yaw_radians
            } else {
                0.0
            },
            pitch_radians: clamp_finite(self.pitch_radians, -1.2, 1.2, 0.0),
            video_width: self.video_width.max(1),
            video_height: self.video_height.max(1),
            lock_mode: self.lock_mode,
            blend_mode: self.blend_mode,
        }
    }

    /// Video aspect ratio (`width / height`), strictly positive.
    pub fn aspect_ratio(self) -> f32 {
        let s = self.sanitized();
        s.video_width as f32 / s.video_height as f32
    }

    /// Physical screen height in meters matching the video aspect ratio.
    pub fn height_meters(self) -> f32 {
        let s = self.sanitized();
        s.width_meters / s.aspect_ratio()
    }

    /// Orientation quaternion (`yaw` around `+Y`, then `pitch` around `+X`).
    pub fn orientation(self) -> XrQuaternionf {
        let s = self.sanitized();
        quat_from_yaw_pitch(s.yaw_radians, s.pitch_radians)
    }

    /// World/reference-space position of the screen midpoint.
    pub fn screen_center(self) -> Vec3 {
        let s = self.sanitized();
        let q = quat_from_yaw_pitch(s.yaw_radians, s.pitch_radians);
        let forward = quat_rotate(q, Vec3::new(0.0, 0.0, -s.distance_meters));
        Vec3::new(forward.x, forward.y + s.vertical_offset_meters, forward.z)
    }

    /// Resolves whether this config produces a flat quad or curved cylinder layer.
    pub fn resolve_shape(self, cylinder_supported: bool) -> ScreenShape {
        let s = self.sanitized();
        let aspect = s.aspect_ratio();
        let height = s.width_meters / aspect;
        let orientation = quat_from_yaw_pitch(s.yaw_radians, s.pitch_radians);
        let center = s.screen_center();

        if !cylinder_supported || s.curve <= FLAT_CURVE_EPSILON {
            return ScreenShape::Quad(QuadParams {
                pose: XrPosef {
                    orientation,
                    position: center.into(),
                },
                width: s.width_meters,
                height,
            });
        }

        // Curvature k = curve / distance => radius = distance / curve.
        // Clamp radius upward if needed so the arc never exceeds MAX_CYLINDER_ANGLE_RAD.
        let min_radius_for_angle = s.width_meters / MAX_CYLINDER_ANGLE_RAD;
        let radius = (s.distance_meters / s.curve).max(min_radius_for_angle);
        let central_angle = (s.width_meters / radius).clamp(1e-4, MAX_CYLINDER_ANGLE_RAD);
        // The cylinder midpoint lies at pose.position + q * (0, 0, -radius), so place
        // pose.position at screen_center + q * (0, 0, +radius).
        let cylinder_center = center + quat_rotate(orientation, Vec3::new(0.0, 0.0, radius));

        ScreenShape::Cylinder(CylinderParams {
            pose: XrPosef {
                orientation,
                position: cylinder_center.into(),
            },
            radius,
            central_angle,
            aspect_ratio: aspect,
        })
    }

    /// Builds an opaque OpenXR quad or cylinder composition layer (for the live video stream).
    pub fn build_layer(
        self,
        space: XrSpace,
        swapchain: XrSwapchain,
        cylinder_supported: bool,
    ) -> ScreenLayer {
        self.build_layer_with_alpha(space, swapchain, cylinder_supported, false)
    }

    /// Builds an OpenXR quad or cylinder composition layer with explicit premultiplied-alpha
    /// blending (`alpha_premultiplied = true` for Android `Canvas`/`VirtualDisplay` overlays and
    /// slim bar; `false` for opaque video streams, avoiding `UNPREMULTIPLIED_ALPHA_BIT` fringes — M1).
    pub fn build_layer_with_alpha(
        self,
        space: XrSpace,
        swapchain: XrSwapchain,
        cylinder_supported: bool,
        alpha_premultiplied: bool,
    ) -> ScreenLayer {
        let s = self.sanitized();
        let sub_image = XrSwapchainSubImage {
            swapchain,
            image_rect: XrRect2Di {
                offset: XrOffset2Di { x: 0, y: 0 },
                extent: XrExtent2Di {
                    width: s.video_width.min(i32::MAX as u32) as i32,
                    height: s.video_height.min(i32::MAX as u32) as i32,
                },
            },
            image_array_index: 0,
        };
        let layer_flags = if alpha_premultiplied {
            XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT
        } else {
            0
        };

        match s.resolve_shape(cylinder_supported) {
            ScreenShape::Quad(quad) => ScreenLayer::Quad(XrCompositionLayerQuad {
                ty: XR_TYPE_COMPOSITION_LAYER_QUAD,
                next: std::ptr::null(),
                layer_flags,
                space,
                eye_visibility: XR_EYE_VISIBILITY_BOTH,
                sub_image,
                pose: quad.pose,
                size: XrExtent2Df {
                    width: quad.width,
                    height: quad.height,
                },
            }),
            ScreenShape::Cylinder(cyl) => ScreenLayer::Cylinder(XrCompositionLayerCylinderKHR {
                ty: XR_TYPE_COMPOSITION_LAYER_CYLINDER_KHR,
                next: std::ptr::null(),
                layer_flags,
                space,
                eye_visibility: XR_EYE_VISIBILITY_BOTH,
                sub_image,
                pose: cyl.pose,
                radius: cyl.radius,
                central_angle: cyl.central_angle,
                aspect_ratio: cyl.aspect_ratio,
            }),
        }
    }

    /// Intersects a ray (`origin`, `direction`) in the same reference space as the screen and
    /// returns normalized screen coordinates `(u, v)` where `(0, 0)` is top-left.
    pub fn intersect_ray(
        self,
        origin: Vec3,
        direction: Vec3,
        cylinder_supported: bool,
    ) -> Option<RayHit> {
        let dir = direction.normalized()?;
        match self.resolve_shape(cylinder_supported) {
            ScreenShape::Quad(quad) => intersect_quad(quad, origin, dir),
            ScreenShape::Cylinder(cyl) => intersect_cylinder(cyl, origin, dir),
        }
    }
}

fn intersect_quad(quad: QuadParams, origin: Vec3, dir: Vec3) -> Option<RayHit> {
    let inv_q = quat_conjugate(quad.pose.orientation);
    let local_o = quat_rotate(inv_q, origin - Vec3::from(quad.pose.position));
    let local_d = quat_rotate(inv_q, dir);
    if local_d.z.abs() < 1e-6 {
        return None;
    }
    let t = -local_o.z / local_d.z;
    if t <= 0.0 || !t.is_finite() {
        return None;
    }
    let hit = local_o + local_d.scale(t);
    let u = hit.x / quad.width + 0.5;
    let v = 0.5 - hit.y / quad.height;
    if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
        Some(RayHit {
            u,
            v,
            distance_meters: t,
        })
    } else {
        None
    }
}

fn intersect_cylinder(cyl: CylinderParams, origin: Vec3, dir: Vec3) -> Option<RayHit> {
    let inv_q = quat_conjugate(cyl.pose.orientation);
    let local_o = quat_rotate(inv_q, origin - Vec3::from(cyl.pose.position));
    let local_d = quat_rotate(inv_q, dir);

    // Cylinder equation in local space: x^2 + z^2 = R^2.
    let a = local_d.x * local_d.x + local_d.z * local_d.z;
    if a < 1e-8 {
        return None;
    }
    let b = 2.0 * (local_o.x * local_d.x + local_o.z * local_d.z);
    let c = local_o.x * local_o.x + local_o.z * local_o.z - cyl.radius * cyl.radius;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return None;
    }
    let sqrt_disc = disc.sqrt();
    let height = cyl.radius * cyl.central_angle / cyl.aspect_ratio;
    let half_angle = cyl.central_angle * 0.5;

    let candidates = [(-b - sqrt_disc) / (2.0 * a), (-b + sqrt_disc) / (2.0 * a)];
    let mut best: Option<RayHit> = None;
    for t in candidates {
        if t <= 0.0 || !t.is_finite() {
            continue;
        }
        let hit = local_o + local_d.scale(t);
        // Arc is centered along -Z: angle = atan2(x, -z) in [-half_angle, +half_angle].
        let angle = hit.x.atan2(-hit.z);
        if angle.abs() > half_angle {
            continue;
        }
        let u = angle / cyl.central_angle + 0.5;
        let v = 0.5 - hit.y / height;
        if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
            let candidate = RayHit {
                u,
                v,
                distance_meters: t,
            };
            if best.is_none_or(|cur| candidate.distance_meters < cur.distance_meters) {
                best = Some(candidate);
            }
        }
    }
    best
}

fn quat_from_yaw_pitch(yaw: f32, pitch: f32) -> XrQuaternionf {
    let (sy, cy) = (yaw * 0.5).sin_cos();
    let (sp, cp) = (pitch * 0.5).sin_cos();
    // q = q_yaw(Y) * q_pitch(X)
    XrQuaternionf {
        x: cy * sp,
        y: sy * cp,
        z: -sy * sp,
        w: cy * cp,
    }
}

fn quat_conjugate(q: XrQuaternionf) -> XrQuaternionf {
    XrQuaternionf {
        x: -q.x,
        y: -q.y,
        z: -q.z,
        w: q.w,
    }
}

fn quat_rotate(q: XrQuaternionf, v: Vec3) -> Vec3 {
    // v' = v + 2 * q.xyz x (q.xyz x v + q.w * v)
    let tx = 2.0 * (q.y * v.z - q.z * v.y);
    let ty = 2.0 * (q.z * v.x - q.x * v.z);
    let tz = 2.0 * (q.x * v.y - q.y * v.x);
    Vec3::new(
        v.x + q.w * tx + (q.y * tz - q.z * ty),
        v.y + q.w * ty + (q.z * tx - q.x * tz),
        v.z + q.w * tz + (q.x * ty - q.y * tx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_config_builds_quad_layer_at_exact_distance() {
        let cfg = ScreenConfig {
            width_meters: 3.2,
            distance_meters: 3.0,
            curve: 0.0,
            video_width: 3840,
            video_height: 2160,
            ..ScreenConfig::default()
        };
        let layer = cfg.build_layer(11, 22, true);
        let ScreenLayer::Quad(q) = layer else {
            panic!("expected quad layer when curve == 0");
        };
        assert_eq!(q.ty, XR_TYPE_COMPOSITION_LAYER_QUAD);
        assert_eq!(q.space, 11);
        assert_eq!(q.sub_image.swapchain, 22);
        assert_eq!(q.sub_image.image_rect.extent.width, 3840);
        assert_eq!(q.sub_image.image_rect.extent.height, 2160);
        assert!((q.pose.position.z - (-3.0)).abs() < 1e-5);
        assert!((q.size.width - 3.2).abs() < 1e-5);
        assert!((q.size.height - 1.8).abs() < 1e-5);
    }

    #[test]
    fn concentric_cylinder_places_center_at_viewer_and_keeps_midpoint_at_distance() {
        let cfg = ScreenConfig {
            width_meters: 2.5,
            distance_meters: 2.5,
            curve: 1.0,
            video_width: 2560,
            video_height: 1440,
            ..ScreenConfig::default()
        };
        let layer = cfg.build_layer(7, 9, true);
        let ScreenLayer::Cylinder(c) = layer else {
            panic!("expected cylinder layer when curve > 0 and supported");
        };
        assert_eq!(c.ty, XR_TYPE_COMPOSITION_LAYER_CYLINDER_KHR);
        assert!((c.radius - 2.5).abs() < 1e-5);
        assert!((c.central_angle - 1.0).abs() < 1e-5);
        assert!((c.aspect_ratio - (16.0 / 9.0)).abs() < 1e-4);
        // Concentric around origin => cylinder pose sits at (0, 0, 0).
        assert!(c.pose.position.x.abs() < 1e-5);
        assert!(c.pose.position.y.abs() < 1e-5);
        assert!(c.pose.position.z.abs() < 1e-5);
    }

    #[test]
    fn gentle_curve_keeps_screen_midpoint_at_requested_distance() {
        let cfg = ScreenConfig {
            width_meters: 2.4,
            distance_meters: 2.0,
            curve: 0.5, // radius = 4.0m => cylinder center sits 2.0m behind viewer
            video_width: 1920,
            video_height: 1080,
            ..ScreenConfig::default()
        };
        let ScreenShape::Cylinder(c) = cfg.resolve_shape(true) else {
            panic!("expected cylinder");
        };
        assert!((c.radius - 4.0).abs() < 1e-5);
        assert!((c.pose.position.z - 2.0).abs() < 1e-5);
        // Midpoint = pose.z - radius = 2.0 - 4.0 = -2.0m.
        let midpoint_z = c.pose.position.z - c.radius;
        assert!((midpoint_z - (-2.0)).abs() < 1e-5);
    }

    #[test]
    fn falls_back_to_quad_when_cylinder_extension_is_absent() {
        let cfg = ScreenConfig {
            curve: 0.8,
            ..ScreenConfig::default()
        };
        assert!(matches!(cfg.build_layer(1, 2, false), ScreenLayer::Quad(_)));
    }

    #[test]
    fn ray_hits_quad_and_cylinder_centers_at_half_uv() {
        let quad_cfg = ScreenConfig {
            width_meters: 2.0,
            distance_meters: 2.0,
            curve: 0.0,
            video_width: 2000,
            video_height: 1000,
            ..ScreenConfig::default()
        };
        let hit = quad_cfg
            .intersect_ray(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), true)
            .expect("center ray should hit quad");
        assert!((hit.u - 0.5).abs() < 1e-5);
        assert!((hit.v - 0.5).abs() < 1e-5);
        assert!((hit.distance_meters - 2.0).abs() < 1e-5);

        let cyl_cfg = ScreenConfig {
            curve: 1.0,
            ..quad_cfg
        };
        let hit_cyl = cyl_cfg
            .intersect_ray(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), true)
            .expect("center ray should hit cylinder");
        assert!((hit_cyl.u - 0.5).abs() < 1e-5);
        assert!((hit_cyl.v - 0.5).abs() < 1e-5);
        assert!((hit_cyl.distance_meters - 2.0).abs() < 1e-5);

        // Ray angled right should hit u > 0.5.
        let hit_right = cyl_cfg
            .intersect_ray(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.3, 0.0, -1.0), true)
            .expect("angled ray should hit cylinder");
        assert!(hit_right.u > 0.5 && hit_right.u < 1.0);
        assert!((hit_right.v - 0.5).abs() < 1e-5);
    }

    #[test]
    fn non_finite_values_are_sanitized() {
        let cfg = ScreenConfig {
            width_meters: f32::NAN,
            distance_meters: f32::INFINITY,
            curve: -5.0,
            vertical_offset_meters: f32::NEG_INFINITY,
            yaw_radians: f32::NAN,
            pitch_radians: 99.0,
            video_width: 0,
            video_height: 0,
            ..ScreenConfig::default()
        }
        .sanitized();
        assert!(cfg.width_meters.is_finite() && cfg.width_meters >= MIN_WIDTH_METERS);
        assert!(cfg.distance_meters.is_finite() && cfg.distance_meters >= MIN_DISTANCE_METERS);
        assert_eq!(cfg.curve, 0.0);
        assert_eq!(cfg.video_width, 1);
        assert_eq!(cfg.video_height, 1);
    }
}
