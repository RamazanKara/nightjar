//! Quad and cylinder composition layer geometry and ray-screen intersection.
//!
//! Coordinates follow OpenXR's right-handed reference space: `+X` right, `+Y` up, `-Z` forward.

use crate::abi::{
    XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT, XR_ENVIRONMENT_BLEND_MODE_ALPHA_BLEND,
    XR_ENVIRONMENT_BLEND_MODE_OPAQUE, XR_EYE_VISIBILITY_BOTH,
    XR_TYPE_COMPOSITION_LAYER_CYLINDER_KHR, XR_TYPE_COMPOSITION_LAYER_QUAD,
    XrCompositionLayerBaseHeader, XrCompositionLayerCylinderKHR, XrCompositionLayerQuad,
    XrExtent2Df, XrExtent2Di, XrOffset2Di, XrPosef, XrQuaternionf, XrRect2Di, XrSpace, XrSwapchain,
    XrSwapchainSubImage, XrVector3f,
};
use std::f32::consts::PI;

pub const MIN_WIDTH_METERS: f32 = 0.6;
pub const MAX_WIDTH_METERS: f32 = 12.0;
pub const MIN_DISTANCE_METERS: f32 = 0.6;
pub const MAX_DISTANCE_METERS: f32 = 12.0;
pub const MAX_VERTICAL_OFFSET_METERS: f32 = 2.5;
pub const MAX_CYLINDER_ANGLE_RAD: f32 = 160.0 * PI / 180.0;
pub const FLAT_CURVE_EPSILON: f32 = 1e-4;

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
        (len > 1e-6 && len.is_finite()).then(|| self.scale(1.0 / len))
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LockMode {
    #[default]
    RoomLocal,
    HeadFollow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendMode {
    #[default]
    Opaque,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenConfig {
    pub width_meters: f32,
    pub distance_meters: f32,
    pub curve: f32,
    pub vertical_offset_meters: f32,
    pub yaw_radians: f32,
    pub pitch_radians: f32,
    pub video_width: u32,
    pub video_height: u32,
    pub lock_mode: LockMode,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadParams {
    pub pose: XrPosef,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CylinderParams {
    pub pose: XrPosef,
    pub radius: f32,
    pub central_angle: f32,
    pub aspect_ratio: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenShape {
    Quad(QuadParams),
    Cylinder(CylinderParams),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenLayer {
    Quad(XrCompositionLayerQuad),
    Cylinder(XrCompositionLayerCylinderKHR),
}

impl ScreenLayer {
    pub fn as_base_header(&self) -> *const XrCompositionLayerBaseHeader {
        match self {
            Self::Quad(q) => (q as *const XrCompositionLayerQuad).cast(),
            Self::Cylinder(c) => (c as *const XrCompositionLayerCylinderKHR).cast(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub u: f32,
    pub v: f32,
    pub distance_meters: f32,
}

impl ScreenConfig {
    pub fn sanitized(self) -> Self {
        let cf =
            |v: f32, lo: f32, hi: f32, fb: f32| if v.is_finite() { v.clamp(lo, hi) } else { fb };
        let d = Self::default();
        Self {
            width_meters: cf(
                self.width_meters,
                MIN_WIDTH_METERS,
                MAX_WIDTH_METERS,
                d.width_meters,
            ),
            distance_meters: cf(
                self.distance_meters,
                MIN_DISTANCE_METERS,
                MAX_DISTANCE_METERS,
                d.distance_meters,
            ),
            curve: cf(self.curve, 0.0, 1.0, d.curve),
            vertical_offset_meters: cf(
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
            pitch_radians: cf(self.pitch_radians, -1.2, 1.2, 0.0),
            video_width: self.video_width.max(1),
            video_height: self.video_height.max(1),
            lock_mode: self.lock_mode,
            blend_mode: self.blend_mode,
        }
    }

    pub fn aspect_ratio(self) -> f32 {
        let s = self.sanitized();
        s.video_width as f32 / s.video_height as f32
    }

    pub fn height_meters(self) -> f32 {
        let s = self.sanitized();
        s.width_meters / s.aspect_ratio()
    }

    pub fn screen_center(self) -> Vec3 {
        let s = self.sanitized();
        let q = quat_from_yaw_pitch(s.yaw_radians, s.pitch_radians);
        let fwd = quat_rotate(q, Vec3::new(0.0, 0.0, -s.distance_meters));
        Vec3::new(fwd.x, fwd.y + s.vertical_offset_meters, fwd.z)
    }

    pub fn resolve_shape(self, cylinder_supported: bool) -> ScreenShape {
        let s = self.sanitized();
        let aspect = s.aspect_ratio();
        let orientation = quat_from_yaw_pitch(s.yaw_radians, s.pitch_radians);
        let center = s.screen_center();

        if !cylinder_supported || s.curve <= FLAT_CURVE_EPSILON {
            return ScreenShape::Quad(QuadParams {
                pose: XrPosef {
                    orientation,
                    position: center.into(),
                },
                width: s.width_meters,
                height: s.width_meters / aspect,
            });
        }

        let min_r = s.width_meters / MAX_CYLINDER_ANGLE_RAD;
        let radius = (s.distance_meters / s.curve).max(min_r);
        let central_angle = (s.width_meters / radius).clamp(1e-4, MAX_CYLINDER_ANGLE_RAD);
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

    /// Builds an OpenXR quad or cylinder composition layer (`alpha_premultiplied = true` for
    /// Android `Canvas` slim bar; `false` for opaque video streams — M1), using `swapchain_width`
    /// and `swapchain_height` for `sub_image.image_rect` while `self.video_width`/`video_height`
    /// control the layer's visible aspect ratio (16:9, 16:10, 21:9, 32:9, and mid-stream resize).
    pub fn build_layer_with_extent(
        self,
        space: XrSpace,
        swapchain: XrSwapchain,
        swapchain_width: u32,
        swapchain_height: u32,
        cylinder_supported: bool,
        alpha_premultiplied: bool,
    ) -> ScreenLayer {
        let s = self.sanitized();
        let sub_image = XrSwapchainSubImage {
            swapchain,
            image_rect: XrRect2Di {
                offset: XrOffset2Di { x: 0, y: 0 },
                extent: XrExtent2Di {
                    width: swapchain_width.max(1).min(i32::MAX as u32) as i32,
                    height: swapchain_height.max(1).min(i32::MAX as u32) as i32,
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

    /// Convenience wrapper when swapchain extent equals `self.video_width x self.video_height`.
    pub fn build_layer_with_alpha(
        self,
        space: XrSpace,
        swapchain: XrSwapchain,
        cylinder_supported: bool,
        alpha_premultiplied: bool,
    ) -> ScreenLayer {
        let s = self.sanitized();
        s.build_layer_with_extent(
            space,
            swapchain,
            s.video_width,
            s.video_height,
            cylinder_supported,
            alpha_premultiplied,
        )
    }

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
    ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some(RayHit {
        u,
        v,
        distance_meters: t,
    })
}

fn intersect_cylinder(cyl: CylinderParams, origin: Vec3, dir: Vec3) -> Option<RayHit> {
    let inv_q = quat_conjugate(cyl.pose.orientation);
    let local_o = quat_rotate(inv_q, origin - Vec3::from(cyl.pose.position));
    let local_d = quat_rotate(inv_q, dir);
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
    let mut best: Option<RayHit> = None;
    for t in [(-b - sqrt_disc) / (2.0 * a), (-b + sqrt_disc) / (2.0 * a)] {
        if t <= 0.0 || !t.is_finite() {
            continue;
        }
        let hit = local_o + local_d.scale(t);
        let angle = hit.x.atan2(-hit.z);
        if angle.abs() > half_angle {
            continue;
        }
        let u = angle / cyl.central_angle + 0.5;
        let v = 0.5 - hit.y / height;
        if (0.0..=1.0).contains(&u)
            && (0.0..=1.0).contains(&v)
            && best.is_none_or(|cur| t < cur.distance_meters)
        {
            best = Some(RayHit {
                u,
                v,
                distance_meters: t,
            });
        }
    }
    best
}

fn quat_from_yaw_pitch(yaw: f32, pitch: f32) -> XrQuaternionf {
    let (sy, cy) = (yaw * 0.5).sin_cos();
    let (sp, cp) = (pitch * 0.5).sin_cos();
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
    fn flat_and_curved_layers_place_midpoint_at_requested_distance() {
        let flat = ScreenConfig {
            width_meters: 3.2,
            distance_meters: 3.0,
            curve: 0.0,
            video_width: 3840,
            video_height: 2160,
            ..ScreenConfig::default()
        };
        let ScreenLayer::Quad(q) = flat.build_layer_with_alpha(11, 22, true, false) else {
            panic!("expected quad");
        };
        assert!((q.pose.position.z - (-3.0)).abs() < 1e-5);
        assert!((q.size.width - 3.2).abs() < 1e-5);
        assert!((q.size.height - 1.8).abs() < 1e-5);

        let gentle = ScreenConfig {
            width_meters: 2.4,
            distance_meters: 2.0,
            curve: 0.5,
            ..ScreenConfig::default()
        };
        let ScreenShape::Cylinder(c) = gentle.resolve_shape(true) else {
            panic!("expected cylinder");
        };
        assert!((c.radius - 4.0).abs() < 1e-5);
        assert!(((c.pose.position.z - c.radius) - (-2.0)).abs() < 1e-5);

        let concentric = ScreenConfig {
            width_meters: 2.5,
            distance_meters: 2.5,
            curve: 1.0,
            ..ScreenConfig::default()
        };
        let ScreenLayer::Cylinder(cc) = concentric.build_layer_with_alpha(7, 9, true, false) else {
            panic!("expected cylinder");
        };
        assert!(cc.pose.position.z.abs() < 1e-5);
        assert!(matches!(
            concentric.build_layer_with_alpha(1, 2, false, false),
            ScreenLayer::Quad(_)
        ));
    }

    #[test]
    fn ray_hits_quad_and_cylinder_centers_and_sanitizes_non_finite() {
        let quad = ScreenConfig {
            width_meters: 2.0,
            distance_meters: 2.0,
            curve: 0.0,
            video_width: 2000,
            video_height: 1000,
            ..ScreenConfig::default()
        };
        let hq = quad
            .intersect_ray(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), true)
            .unwrap();
        assert!((hq.u - 0.5).abs() < 1e-5 && (hq.v - 0.5).abs() < 1e-5);

        let cyl = ScreenConfig { curve: 1.0, ..quad };
        let hc = cyl
            .intersect_ray(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0), true)
            .unwrap();
        assert!((hc.u - 0.5).abs() < 1e-5 && (hc.distance_meters - 2.0).abs() < 1e-5);
        let hr = cyl
            .intersect_ray(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.3, 0.0, -1.0), true)
            .unwrap();
        assert!(hr.u > 0.5 && hr.u < 1.0);

        let bad = ScreenConfig {
            width_meters: f32::NAN,
            distance_meters: f32::INFINITY,
            curve: -5.0,
            video_width: 0,
            video_height: 0,
            ..ScreenConfig::default()
        }
        .sanitized();
        assert!(bad.width_meters.is_finite() && bad.curve == 0.0 && bad.video_width == 1);
    }

    #[test]
    fn layer_matches_exact_aspect_for_16_9_16_10_21_9_and_32_9_with_separate_swapchain_extent() {
        let cases: [(u32, u32, f32); 4] = [
            (1920, 1080, 16.0 / 9.0),
            (2560, 1600, 16.0 / 10.0),
            (2560, 1080, 2560.0 / 1080.0),
            (3840, 1080, 32.0 / 9.0),
        ];
        for (w, h, expected_aspect) in cases {
            let cfg = ScreenConfig {
                width_meters: 2.6,
                distance_meters: 2.5,
                curve: 0.35,
                video_width: w,
                video_height: h,
                ..ScreenConfig::default()
            };
            // Swapchain may still be 1920x1080 right after a mid-stream resize; sub_image stays
            // within the swapchain extent while the cylinder aspect matches the new picture shape.
            let ScreenLayer::Cylinder(c) =
                cfg.build_layer_with_extent(1, 2, 1920, 1080, true, false)
            else {
                panic!("expected cylinder");
            };
            assert!((c.aspect_ratio - expected_aspect).abs() < 1e-4, "{w}x{h}");
            assert_eq!(c.sub_image.image_rect.extent.width, 1920);
            assert_eq!(c.sub_image.image_rect.extent.height, 1080);

            let ScreenLayer::Quad(q) =
                cfg.build_layer_with_extent(1, 2, 1920, 1080, false, false)
            else {
                panic!("expected quad");
            };
            assert!(
                ((q.size.width / q.size.height) - expected_aspect).abs() < 1e-4,
                "{w}x{h}"
            );
        }
    }
}
