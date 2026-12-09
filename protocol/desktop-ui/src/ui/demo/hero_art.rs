//! Crisp native 1280x720 procedural widescreen hero illustrations for flagship demo games so
//! Home and Game Detail captures showcase sharp full-bleed concept art rather than upscaled cover crops.

use std::sync::OnceLock;

use egui::{Color32, ColorImage};

const W: usize = 1280;
const H: usize = 720;

/// Returns a cached native 1280x720 hero illustration for flagship demo indices, or `None` for
/// other entries that fall back to cover-band resampling.
pub(super) fn flagship_hero(index: usize) -> Option<&'static ColorImage> {
    match index {
        1 => {
            static IMG: OnceLock<ColorImage> = OnceLock::new();
            Some(IMG.get_or_init(render_racing_alpine_dusk))
        }
        2 => {
            static IMG: OnceLock<ColorImage> = OnceLock::new();
            Some(IMG.get_or_init(render_open_world_archipelago))
        }
        3 => {
            static IMG: OnceLock<ColorImage> = OnceLock::new();
            Some(IMG.get_or_init(render_space_sim_nebula))
        }
        8 => {
            static IMG: OnceLock<ColorImage> = OnceLock::new();
            Some(IMG.get_or_init(render_ocean_pelagic_canyon))
        }
        _ => None,
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash2(x: u32, y: u32) -> f32 {
    let mut n = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) & 0x00ff_ffff) as f32 / 16_777_215.0
}

#[inline]
fn to_color(rgb: [f32; 3], grain: f32) -> Color32 {
    let c = |v: f32| ((v + grain).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(c(rgb[0]), c(rgb[1]), c(rgb[2]))
}

/// Multi-octave ridge profile (deterministic trigonometric fBm) for crisp mountain silhouettes.
#[inline]
fn ridge(x: f32, seed: f32) -> f32 {
    let a = (x * 4.3 + seed).sin() * 0.45;
    let b = (x * 9.7 + seed * 1.9).cos() * 0.26;
    let c = (x * 21.3 + seed * 3.1).sin().abs() * 0.16;
    let d = (x * 47.0 + seed * 5.7).cos().abs() * 0.07;
    let e = (x * 93.0 + seed * 8.3).sin().abs() * 0.03;
    a + b + c + d + e
}

/// Flagship Home Hero (#1 Racing Game): Alpine twilight coastal motorsport highway sweeping toward
/// a glowing coral-gold sunset with crisp snowy ridges and ruby light trails.
fn render_racing_alpine_dusk() -> ColorImage {
    let mut pixels = vec![Color32::BLACK; W * H];
    let sun_x = 0.69_f32;
    let sun_y = 0.41_f32;
    let horizon_y = 0.56_f32;

    // Precompute crisp mountain ridge y-profiles per column for fast inner loop.
    let mut far_mtn = vec![0.0_f32; W];
    let mut mid_mtn = vec![0.0_f32; W];
    let mut near_cliff = vec![0.0_f32; W];
    for x in 0..W {
        let u = x as f32 / W as f32;
        let valley = 1.0 - (-((u - 0.65) / 0.24).powi(2)).exp() * 0.62;
        far_mtn[x] = horizon_y - (0.11 + ridge(u * 1.35, 1.2).abs() * 0.19) * valley;
        mid_mtn[x] = horizon_y + 0.01 - (0.06 + ridge(u * 2.1, 4.7).abs() * 0.14) * (0.45 + 0.55 * valley);
        let side_wall = smoothstep(0.42, 0.0, u) * 0.26 + smoothstep(0.76, 1.0, u) * 0.16;
        near_cliff[x] = horizon_y + 0.04 - side_wall - ridge(u * 3.8, 9.2).abs() * 0.05 * (side_wall * 3.0 + 0.25);
    }

    for y in 0..H {
        let v = y as f32 / H as f32;
        // Multi-stop sunset twilight sky
        let sky_row = if v < 0.26 {
            lerp_rgb([0.05, 0.07, 0.16], [0.22, 0.14, 0.31], v / 0.26)
        } else if v < horizon_y {
            let t = (v - 0.26) / (horizon_y - 0.26);
            lerp_rgb([0.22, 0.14, 0.31], [0.94, 0.44, 0.26], t.powf(1.25))
        } else {
            [0.08, 0.08, 0.12]
        };

        for x in 0..W {
            let u = x as f32 / W as f32;
            let mut rgb = sky_row;

            // Solar disc & wide golden-coral atmospheric halo on right-of-center horizon
            let dx = (u - sun_x) * (W as f32 / H as f32);
            let dy = v - sun_y;
            let dist = (dx * dx + dy * dy).sqrt();
            if v <= horizon_y + 0.02 {
                let glow_wide = (-dist * 2.2).exp() * 0.62;
                let glow_core = (-dist * 9.5).exp() * 0.85;
                let disc = smoothstep(0.068, 0.052, dist);
                rgb[0] += glow_wide * 0.85 + glow_core * 0.55 + disc * 0.45;
                rgb[1] += glow_wide * 0.42 + glow_core * 0.48 + disc * 0.42;
                rgb[2] += glow_wide * 0.22 + glow_core * 0.25 + disc * 0.28;

                // Subtle high-altitude twilight clouds catching coral rim light
                let cloud_band = smoothstep(0.10, 0.26, v) * smoothstep(0.46, 0.28, v);
                if cloud_band > 0.01 {
                    let c = ((u * 8.5 + v * 4.0).sin() * (u * 19.0 - v * 11.0).cos() * 0.5 + 0.5).powf(2.2);
                    let lit = (-((u - sun_x).abs() * 2.4)).exp();
                    let cloud_col = lerp_rgb([0.28, 0.18, 0.34], [0.98, 0.62, 0.40], lit);
                    rgb = lerp_rgb(rgb, cloud_col, c * cloud_band * 0.42);
                }

                // Crisp zenith stars
                if v < 0.24 {
                    let h = hash2(x as u32, y as u32);
                    if h > 0.9985 {
                        let s = (1.0 - v / 0.24) * 0.85;
                        rgb = [rgb[0] + s, rgb[1] + s * 0.96, rgb[2] + s];
                    }
                }
            }

            // Layered crisp alpine peaks with atmospheric coral-violet rim haze
            if v >= far_mtn[x] && v < horizon_y + 0.06 {
                let depth = ((v - far_mtn[x]) / 0.14).clamp(0.0, 1.0);
                let rim = smoothstep(0.014, 0.0, v - far_mtn[x]) * (-((u - sun_x).abs() * 2.5)).exp();
                let base = lerp_rgb([0.21, 0.17, 0.30], [0.11, 0.10, 0.20], depth);
                let snow = smoothstep(0.45, 0.85, (u * 38.0 + v * 28.0).sin().abs()) * (1.0 - depth) * 0.24;
                rgb = [
                    base[0] + rim * 0.55 + snow * 0.65,
                    base[1] + rim * 0.28 + snow * 0.48,
                    base[2] + rim * 0.22 + snow * 0.52,
                ];
            }
            if v >= mid_mtn[x] && v < horizon_y + 0.08 {
                let depth = ((v - mid_mtn[x]) / 0.12).clamp(0.0, 1.0);
                let rim = smoothstep(0.008, 0.0, v - mid_mtn[x]) * (-((u - sun_x).abs() * 2.0)).exp();
                let base = lerp_rgb([0.13, 0.11, 0.20], [0.06, 0.06, 0.12], depth);
                rgb = [base[0] + rim * 0.42, base[1] + rim * 0.20, base[2] + rim * 0.18];
            }

            // Lower half: wet-asphalt coastal S-curve motorsport highway + ocean glimmer on right
            if v >= horizon_y {
                let p = ((v - horizon_y) / (1.0 - horizon_y)).clamp(0.001, 1.0);
                // S-curve center sweeping from horizon vanishing point (0.64) toward lower-right/center
                let road_cx = 0.64 - 0.16 * (p * 3.3).sin() * p.powf(0.75) - 0.08 * p;
                let road_half = 0.016 + 0.28 * p.powf(1.38);
                let off = u - road_cx;
                let abs_off = off.abs();

                if abs_off < road_half {
                    // Wet rain-slicked dark asphalt reflecting sunset sky & coral glow
                    let lane_u = off / road_half;
                    let wet_refl = (-((u - sun_x) * 3.0).powi(2)).exp() * (1.0 - p * 0.45);
                    let mut road = lerp_rgb([0.07, 0.07, 0.11], [0.11, 0.10, 0.14], p);
                    road[0] += wet_refl * 0.36;
                    road[1] += wet_refl * 0.16;
                    road[2] += wet_refl * 0.12;

                    // Crisp glowing ruby-crimson curb edges & dual speed-trail tail-light ribbons
                    let edge_dist = (1.0 - abs_off / road_half).clamp(0.0, 1.0);
                    let curb = smoothstep(0.055, 0.012, edge_dist);
                    let dash = if ((p.powf(-0.45) * 4.0) as i32) % 2 == 0 { 1.0 } else { 0.25 };
                    road = lerp_rgb(road, [0.95, 0.26, 0.38], curb * 0.72 * dash);

                    // Center dashed amber-white lane markings
                    let center_line = smoothstep(0.030, 0.008, lane_u.abs());
                    let c_dash = if ((p.powf(-0.42) * 3.2) as i32) % 2 == 0 { 1.0 } else { 0.0 };
                    road = lerp_rgb(road, [1.0, 0.86, 0.68], center_line * c_dash * 0.75);

                    // Luminous ruby twin taillight streaks sweeping along right lane
                    let trail1 = (-((lane_u - 0.26) / 0.045).powi(2)).exp();
                    let trail2 = (-((lane_u - 0.46) / 0.045).powi(2)).exp();
                    let trail_glow = (trail1 + trail2) * smoothstep(0.05, 0.35, p);
                    road[0] += trail_glow * 0.92;
                    road[1] += trail_glow * 0.10;
                    road[2] += trail_glow * 0.24;

                    // Warm golden headlight wash in oncoming left lane
                    let head = (-((lane_u + 0.34) / 0.06).powi(2)).exp() * smoothstep(0.08, 0.48, p);
                    road[0] += head * 0.58;
                    road[1] += head * 0.42;
                    road[2] += head * 0.22;

                    rgb = road;
                } else if u > road_cx + road_half {
                    // Calm dusk bay water with fine shimmering solar reflection (no banded stripes)
                    let rip_a = (u * 28.0 + p * 140.0).sin();
                    let rip_b = (u * 64.0 - p * 210.0).cos();
                    let wave = (rip_a * rip_b * 0.5 + 0.5).powf(1.6);
                    let sun_shimmer = (-((u - sun_x) / (0.075 + p * 0.16)).powi(2)).exp()
                        * (0.35 + 0.65 * wave)
                        * (1.0 - p * 0.35);
                    let water = lerp_rgb([0.07, 0.08, 0.15], [0.035, 0.04, 0.085], p);
                    rgb = [
                        water[0] + sun_shimmer * 0.78,
                        water[1] + sun_shimmer * 0.38,
                        water[2] + sun_shimmer * 0.20,
                    ];
                } else {
                    // Dark alpine terrain & illuminated shoulder wall on left
                    let terrain = lerp_rgb([0.08, 0.07, 0.12], [0.04, 0.04, 0.07], p);
                    rgb = terrain;
                }
            }

            // Dramatic dark foreground cliff framing edges
            if v >= near_cliff[x] && v < horizon_y + 0.09 && (u < 0.34 || u > 0.83) {
                let edge_fade = if u < 0.34 { smoothstep(0.34, 0.18, u) } else { smoothstep(0.83, 0.94, u) };
                let cliff = [0.045, 0.045, 0.075];
                rgb = lerp_rgb(rgb, cliff, edge_fade);
            }

            let grain = (hash2(x as u32 ^ 0x9e37, y as u32) - 0.5) * 0.012;
            pixels[y * W + x] = to_color(rgb, grain);
        }
    }
    ColorImage::new([W, H], pixels)
}

/// Flagship Game Detail Hero (#2 Open World): Golden-hour sunlit fantasy archipelago with soaring
/// misty peaks, a clifftop citadel spire, diagonal volumetric sunbeams, and mirror-calm emerald fjords.
fn render_open_world_archipelago() -> ColorImage {
    let mut pixels = vec![Color32::BLACK; W * H];
    let sun_x = 0.63_f32;
    let sun_y = 0.29_f32;
    let water_y = 0.62_f32;

    let mut far_peaks = vec![0.0_f32; W];
    let mut mid_isle = vec![0.0_f32; W];
    let mut spire_wall = vec![0.0_f32; W];
    for x in 0..W {
        let u = x as f32 / W as f32;
        far_peaks[x] = water_y - 0.10 - ridge(u * 1.6, 2.3).abs() * 0.26 - smoothstep(0.38, 0.12, u) * 0.14;
        // Dramatic mid-ground archipelago island + clifftop citadel silhouette around x = 0.34 & 0.78
        let left_isle = (-((u - 0.30) / 0.18).powi(2)).exp() * 0.24;
        let right_isle = (-((u - 0.82) / 0.15).powi(2)).exp() * 0.28;
        let citadel_spire = (-((u - 0.795) / 0.012).powi(2)).exp() * 0.11
            + (-((u - 0.822) / 0.009).powi(2)).exp() * 0.08
            + (-((u - 0.772) / 0.010).powi(2)).exp() * 0.06;
        mid_isle[x] = water_y - left_isle - right_isle - citadel_spire - ridge(u * 4.5, 6.1).abs() * 0.045;
        // Crisp foreground pine/cliff silhouette framing far left & far right edges
        let fg_l = smoothstep(0.24, 0.0, u) * 0.30;
        let fg_r = smoothstep(0.86, 1.0, u) * 0.22;
        spire_wall[x] = water_y + 0.04 - fg_l - fg_r - (u * 85.0).sin().abs() * 0.018 * (fg_l + fg_r) * 3.0;
    }

    for y in 0..H {
        let v = y as f32 / H as f32;
        // Luminous golden-turquoise sky matching sunlit open-world concept art
        let sky_row = if v < 0.28 {
            lerp_rgb([0.13, 0.24, 0.36], [0.32, 0.52, 0.58], v / 0.28)
        } else {
            let t = ((v - 0.28) / (water_y - 0.28)).clamp(0.0, 1.0);
            lerp_rgb([0.32, 0.52, 0.58], [0.95, 0.76, 0.50], t.powf(1.15))
        };

        for x in 0..W {
            let u = x as f32 / W as f32;
            let mut rgb = sky_row;

            // Radiant atmospheric golden sun glow (soft feathery halo, no hard geometric disc)
            let dx = (u - sun_x) * (W as f32 / H as f32);
            let dy = v - sun_y;
            let dist = (dx * dx + dy * dy).sqrt();
            if v < water_y {
                let halo = (-dist * 1.65).exp() * 0.56;
                let mid_glow = (-dist * 5.0).exp() * 0.52;
                let core = (-dist * 14.0).exp() * 0.58;
                rgb[0] += halo * 0.60 + mid_glow * 0.50 + core * 0.40;
                rgb[1] += halo * 0.46 + mid_glow * 0.42 + core * 0.36;
                rgb[2] += halo * 0.22 + mid_glow * 0.24 + core * 0.26;

                // Soft painted golden-lit cumulus bands
                let cloud_v = smoothstep(0.06, 0.24, v) * smoothstep(0.48, 0.28, v);
                if cloud_v > 0.01 {
                    let c = ((u * 7.2 + v * 3.5).sin() * (u * 15.5 - v * 9.0).cos() * 0.5 + 0.5).powf(2.0);
                    let warm = (-((u - sun_x).abs() * 2.2)).exp();
                    let cloud_col = lerp_rgb([0.52, 0.64, 0.70], [1.0, 0.88, 0.66], warm);
                    rgb = lerp_rgb(rgb, cloud_col, c * cloud_v * 0.46);
                }
            }

            // Distant sunlit misty fjord mountain range
            if v >= far_peaks[x] && v < water_y {
                let h_in = ((v - far_peaks[x]) / 0.28).clamp(0.0, 1.0);
                let mist = smoothstep(0.32, 0.62, v) * 0.42;
                let ridge_lit = smoothstep(0.018, 0.0, v - far_peaks[x]) * (-((u - sun_x).abs() * 2.0)).exp();
                let mtn = lerp_rgb([0.22, 0.34, 0.41], [0.14, 0.23, 0.30], h_in);
                let haze_col = [0.76, 0.68, 0.54];
                rgb = lerp_rgb(mtn, haze_col, mist);
                rgb[0] += ridge_lit * 0.42;
                rgb[1] += ridge_lit * 0.32;
                rgb[2] += ridge_lit * 0.16;
            }

            // Mid-ground islands, weathered cliffs & clifftop citadel spires
            if v >= mid_isle[x] && v < water_y + 0.03 {
                let h_in = ((v - mid_isle[x]) / 0.24).clamp(0.0, 1.0);
                let cliff_tex = ((u * 42.0 + v * 18.0).sin() * 0.5 + 0.5) * 0.12;
                let sun_rim = smoothstep(0.012, 0.0, v - mid_isle[x]) * (-((u - sun_x).abs() * 2.6)).exp();
                let rock = lerp_rgb([0.13, 0.19, 0.23], [0.08, 0.12, 0.16], h_in);
                let foliage = smoothstep(0.0, 0.08, v - mid_isle[x]) * smoothstep(0.16, 0.06, v - mid_isle[x]) * 0.18;
                rgb = [
                    rock[0] + cliff_tex * 0.55 + sun_rim * 0.62 + foliage * 0.12,
                    rock[1] + cliff_tex * 0.50 + sun_rim * 0.46 + foliage * 0.34,
                    rock[2] + cliff_tex * 0.42 + sun_rim * 0.22 + foliage * 0.18,
                ];
            }

            // Mirror-like turquoise archipelago water reflecting sky, peaks, and golden sun path
            if v >= water_y {
                let p = ((v - water_y) / (1.0 - water_y)).clamp(0.0, 1.0);
                let ripple = (u * 48.0 + p * 70.0).sin() * (u * 19.0 - p * 34.0).cos() * 0.5 + 0.5;
                let mut water = lerp_rgb([0.16, 0.34, 0.39], [0.05, 0.11, 0.16], p.powf(0.8));
                // Reflected island darkness
                if v < water_y + (water_y - mid_isle[x]).max(0.0) * 0.72 {
                    water = lerp_rgb(water, [0.06, 0.11, 0.15], 0.55);
                }
                // Shimmering golden solar reflection path across water
                let path = (-((u - sun_x) / (0.06 + p * 0.18)).powi(2)).exp() * (0.40 + 0.60 * ripple);
                water[0] += path * 0.85;
                water[1] += path * 0.62;
                water[2] += path * 0.30;
                rgb = water;
            }

            // Diagonal volumetric golden sunbeams streaming from sun toward lower-left
            let beam_coord = (u - sun_x) * 0.82 + (v - sun_y) * 0.57;
            let beam_along = ((v - sun_y) * 0.82 - (u - sun_x) * 0.57).clamp(0.0, 1.0);
            let rays = ((beam_coord * 28.0).sin() * 0.5 + 0.5).powf(3.0)
                * (-beam_coord * beam_coord * 9.0).exp()
                * smoothstep(0.0, 0.25, beam_along)
                * (1.0 - v * 0.55);
            rgb[0] += rays * 0.26;
            rgb[1] += rays * 0.20;
            rgb[2] += rays * 0.09;

            // Crisp dark pine/rock foreground silhouettes at far edges
            if v >= spire_wall[x] && (u < 0.24 || u > 0.85) {
                let edge = if u < 0.24 { smoothstep(0.24, 0.10, u) } else { smoothstep(0.85, 0.96, u) };
                rgb = lerp_rgb(rgb, [0.04, 0.06, 0.09], edge * 0.92);
            }

            let grain = (hash2(x as u32 ^ 0x517c, y as u32) - 0.5) * 0.012;
            pixels[y * W + x] = to_color(rgb, grain);
        }
    }
    ColorImage::new([W, H], pixels)
}

/// Space Sim Hero (#3): Deep indigo-crimson starfield nebula with a lit ringed gas giant.
fn render_space_sim_nebula() -> ColorImage {
    let mut pixels = vec![Color32::BLACK; W * H];
    let px = 0.70_f32;
    let py = 0.44_f32;
    let pr = 0.22_f32;
    let aspect = W as f32 / H as f32;

    for y in 0..H {
        let v = y as f32 / H as f32;
        for x in 0..W {
            let u = x as f32 / W as f32;
            let mut rgb = lerp_rgb([0.04, 0.05, 0.11], [0.09, 0.07, 0.16], v);
            let neb = ((u * 5.2 + v * 3.1).sin() * (u * 9.4 - v * 6.8).cos() * 0.5 + 0.5).powf(2.1);
            let band = (-((v - 0.42 - (u - 0.5) * 0.35) / 0.26).powi(2)).exp();
            rgb[0] += neb * band * 0.42;
            rgb[1] += neb * band * 0.14;
            rgb[2] += neb * band * 0.34;

            let h = hash2(x as u32, y as u32);
            if h > 0.9978 {
                let s = ((h - 0.9978) / 0.0022).powf(0.6) * 0.92;
                rgb = [rgb[0] + s, rgb[1] + s * 0.96, rgb[2] + s];
            }

            let dx = (u - px) * aspect;
            let dy = v - py;
            let d = (dx * dx + dy * dy).sqrt();
            // Orbital ring plane
            let rx = dx * 0.92 + dy * 0.39;
            let ry = (-dx * 0.39 + dy * 0.92) * 3.6;
            let rd = (rx * rx + ry * ry).sqrt();
            let on_ring = smoothstep(0.28, 0.31, rd) * smoothstep(0.54, 0.49, rd);
            if on_ring > 0.01 && (d > pr || ry > 0.0) {
                let r_band = 0.55 + 0.45 * (rd * 95.0).sin().abs();
                let ring_col = [0.76 * r_band, 0.62 * r_band, 0.54 * r_band];
                rgb = lerp_rgb(rgb, ring_col, on_ring * 0.65);
            }
            if d < pr {
                let nx = dx / pr;
                let ny = dy / pr;
                let nz = (1.0 - nx * nx - ny * ny).max(0.0).sqrt();
                let lit = (nx * -0.55 + ny * -0.35 + nz * 0.76).clamp(0.0, 1.0);
                let stripes = 0.8 + 0.2 * (ny * 22.0 + (nx * 4.0).sin()).sin();
                let planet = [
                    (0.14 + lit * 0.68) * stripes,
                    (0.16 + lit * 0.54) * stripes,
                    (0.26 + lit * 0.62) * stripes,
                ];
                let limb = smoothstep(0.68, 1.0, d / pr) * lit;
                rgb = [planet[0] + limb * 0.35, planet[1] + limb * 0.42, planet[2] + limb * 0.55];
            }
            let grain = (hash2(x as u32 ^ 0x3311, y as u32) - 0.5) * 0.01;
            pixels[y * W + x] = to_color(rgb, grain);
        }
    }
    ColorImage::new([W, H], pixels)
}

/// Ocean Explorer Hero (#8): Sunlit pelagic turquoise canyon with volumetric underwater light shafts.
fn render_ocean_pelagic_canyon() -> ColorImage {
    let mut pixels = vec![Color32::BLACK; W * H];
    for y in 0..H {
        let v = y as f32 / H as f32;
        let water_row = lerp_rgb([0.09, 0.46, 0.58], [0.02, 0.07, 0.14], v.powf(0.85));
        for x in 0..W {
            let u = x as f32 / W as f32;
            let mut rgb = water_row;
            let shaft = ((u * 14.0 - v * 5.2).sin() * 0.5 + 0.5).powf(3.0) * (1.0 - v).powf(1.3);
            rgb[0] += shaft * 0.12;
            rgb[1] += shaft * 0.38;
            rgb[2] += shaft * 0.36;

            let canyon_l = smoothstep(0.32 - v * 0.10, 0.08, u);
            let canyon_r = smoothstep(0.70 + v * 0.10, 0.94, u);
            let wall = (canyon_l + canyon_r).clamp(0.0, 1.0) * smoothstep(0.18, 0.55, v);
            if wall > 0.01 {
                let bio = smoothstep(0.72, 0.96, (u * 36.0 + v * 28.0).sin() * (u * 21.0 - v * 19.0).cos());
                let rock = [0.02 + bio * 0.05, 0.05 + bio * 0.45, 0.09 + bio * 0.52];
                rgb = lerp_rgb(rgb, rock, wall);
            }
            let grain = (hash2(x as u32 ^ 0x7719, y as u32) - 0.5) * 0.01;
            pixels[y * W + x] = to_color(rgb, grain);
        }
    }
    ColorImage::new([W, H], pixels)
}
