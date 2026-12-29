//! The "Picture check" of the Stream & device diagnostics report, in the same words on Android and
//! the desktop: how the picture's size compares from the request to the screen, what a packed 4:4:4
//! stream really carries, and which manual choice to try first for text and for games. It says
//! nothing about a value the client does not know, and leaves out what the report lists elsewhere.

use std::fmt::Write;

use rubylight_protocol::packed444::Geometry;

use crate::video_codec::picture::Picture;
use crate::video_codec::{VIDEO_FORMAT_MASK_PYROWAVE, VIDEO_FORMAT_MASK_YUV444};

/// Width and height in pixels, never 0.
pub type Size = (u32, u32);

/// A rate this far below the requested one is worth a line.
const NOTABLY_LOWER: f32 = 0.9;

/// What a client knows about its stream now; `None` where it does not.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts<'a> {
    /// `hdr` is not used here.
    pub picture: Picture<'a>,
    /// The size last asked of the PC.
    pub requested: Option<Size>,
    /// The decoded picture's own size: unpacked, without an encoder's padding.
    pub received: Option<Size>,
    /// The whole picture as it is laid out in output pixels, zoom included.
    pub drawn: Option<Size>,
    pub requested_fps: Option<f32>,
    /// New frames of the game or desktop, as the PC counts them.
    pub source_fps: Option<f32>,
    pub received_fps: Option<f32>,
    /// The bitrate the session asks for.
    pub session_kbps: Option<u32>,
    /// The encoder's target in the PC's last link notice; no measurement.
    pub encoder_kbps: Option<u32>,
    /// Video payload received.
    pub received_mbps: Option<f32>,
}

/// The section with its heading and indented lines; empty before a picture came.
pub fn section(facts: &Facts) -> String {
    if facts.received.is_none() && facts.received_fps.is_none() {
        return String::new();
    }
    let scale = facts.received.zip(facts.drawn).map(scale);
    let rows = [
        ("Size", size(facts)),
        ("Scaling", scale.map(scaling)),
        ("Transport", transport(facts)),
        ("Frame rate", frame_rate(facts)),
        ("Bitrate", bitrate(facts)),
        ("Try first", size_advice(facts, scale).map(str::to_owned)),
        ("For text", text_advice(&facts.picture, scale)),
        ("For games", Some(games_advice(&facts.picture).to_owned())),
    ];
    let mut out = String::from("\nPicture check\n");
    for (label, value) in rows {
        if let Some(value) = value {
            let _ = writeln!(out, "  {label}: {value}");
        }
    }
    out
}

fn size(facts: &Facts) -> Option<String> {
    let pixels = |size: Option<Size>| size.map(|(w, h)| format!("{w} × {h}"));
    listed([
        ("requested", pixels(facts.requested)),
        ("received", pixels(facts.received)),
        ("drawn at", pixels(facts.drawn)),
    ])
}

/// The known values, each after its name.
fn listed(values: [(&str, Option<String>); 3]) -> Option<String> {
    let known: Vec<_> = values
        .into_iter()
        .filter_map(|(what, value)| Some(format!("{what} {}", value?)))
        .collect();
    (!known.is_empty()).then(|| known.join(", "))
}

/// Output pixels for each picture pixel, across and down.
fn scale((received, drawn): (Size, Size)) -> (f64, f64) {
    (
        f64::from(drawn.0) / f64::from(received.0),
        f64::from(drawn.1) / f64::from(received.1),
    )
}

/// Fit rounds a side to whole pixels, which is no stretching.
fn stretched((across, down): (f64, f64)) -> bool {
    (across / down - 1.0).abs() > 0.01
}

fn scaling(scale: (f64, f64)) -> String {
    let (across, down) = scale;
    if scale == (1.0, 1.0) {
        "none, 1:1".to_owned()
    } else if stretched(scale) {
        format!("{across:.2}× across, {down:.2}× down")
    } else {
        format!("{across:.2}×")
    }
}

/// The coded picture of packed 4:4:4 is taller and padded, which reads like another resolution.
fn transport(facts: &Facts) -> Option<String> {
    if !facts.picture.packed {
        return None;
    }
    let (width, height) = facts.received?;
    let (coded_width, coded_height) = Geometry::new(width, height)?.coded_size();
    Some(format!(
        "packed 4:4:4 travels as {coded_width} × {coded_height}. The extra pixels hold color; this is not scaling"
    ))
}

/// Only where frames are missing: otherwise the rates explain nothing about the picture.
fn frame_rate(facts: &Facts) -> Option<String> {
    let requested = facts.requested_fps?;
    let lower = |fps: Option<f32>| fps.is_some_and(|fps| fps < requested * NOTABLY_LOWER);
    if !lower(facts.source_fps) && !lower(facts.received_fps) {
        return None;
    }
    let fps = |fps: Option<f32>| fps.map(|fps| format!("{fps:.1}"));
    let rates = listed([
        ("requested", fps(facts.requested_fps)),
        ("new from the game or desktop", fps(facts.source_fps)),
        ("received", fps(facts.received_fps)),
    ])?;
    Some(format!(
        "{rates}. Not a fault by itself: a slow game or a still screen has fewer new frames"
    ))
}

fn bitrate(facts: &Facts) -> Option<String> {
    let mbps = |mbps: f32| format!("{mbps:.1} Mbps");
    let kbps = |kbps: u32| mbps(kbps as f32 / 1000.0);
    listed([
        ("session target", facts.session_kbps.map(kbps)),
        (
            "encoder target in the PC's last network notice",
            facts.encoder_kbps.map(kbps),
        ),
        ("video received", facts.received_mbps.map(mbps)),
    ])
}

fn size_advice(facts: &Facts, scale: Option<(f64, f64)>) -> Option<&'static str> {
    if let (Some(requested), Some(received)) = (facts.requested, facts.received)
        && requested != received
    {
        return Some(
            "the PC sends another size than requested. If this lasts, check its resolution limit",
        );
    }
    let scale = scale?;
    if stretched(scale) {
        Some("set Video scaling to Fit, which keeps the picture's shape")
    } else if scale.0 > 1.0 {
        Some(
            "unless you zoomed in, set Resolution to Native. Enlarging softens text at any bitrate",
        )
    } else if scale.0 < 1.0 {
        Some("use full screen or a smaller Resolution. Shrinking blurs fine text")
    } else {
        None
    }
}

fn text_advice(picture: &Picture, scale: Option<(f64, f64)>) -> Option<String> {
    if full_color(picture) {
        return None;
    }
    if let Some(why) = picture.why_not_444() {
        return Some(format!("4:4:4 was asked for but is not used: {why}"));
    }
    if pyrowave(picture) {
        return None;
    }
    let when = if scale == Some((1.0, 1.0)) {
        ""
    } else {
        "once the picture is 1:1, "
    };
    Some(format!(
        "{when}4:4:4 full color in Settings can help, for more decoding and bandwidth"
    ))
}

fn games_advice(picture: &Picture) -> &'static str {
    if full_color(picture) && !pyrowave(picture) {
        "if decode time or pacing suffers, turn 4:4:4 full color off"
    } else {
        "full color adds no smoothness. Compare frame rate and decode time in the Debug overlay"
    }
}

fn full_color(picture: &Picture) -> bool {
    picture.packed || picture.format & VIDEO_FORMAT_MASK_YUV444 != 0
}

/// The settings hide 4:4:4 full color while PyroWave is chosen.
fn pyrowave(picture: &Picture) -> bool {
    picture.format & VIDEO_FORMAT_MASK_PYROWAVE != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_codec::{
        VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_REXT8_444, VIDEO_FORMAT_PYROWAVE,
    };

    fn facts(requested: Size, received: Size, drawn: Size) -> Facts<'static> {
        Facts {
            picture: Picture {
                format: VIDEO_FORMAT_H265,
                ..Picture::default()
            },
            requested: Some(requested),
            received: Some(received),
            drawn: Some(drawn),
            ..Facts::default()
        }
    }

    #[test]
    fn an_enlarged_picture_is_sent_to_its_native_size_before_full_color() {
        assert_eq!(
            section(&facts((1920, 1080), (1920, 1080), (2560, 1440))),
            "\nPicture check\n\
             \x20 Size: requested 1920 × 1080, received 1920 × 1080, drawn at 2560 × 1440\n\
             \x20 Scaling: 1.33×\n\
             \x20 Try first: unless you zoomed in, set Resolution to Native. Enlarging softens text at any bitrate\n\
             \x20 For text: once the picture is 1:1, 4:4:4 full color in Settings can help, for more decoding and bandwidth\n\
             \x20 For games: full color adds no smoothness. Compare frame rate and decode time in the Debug overlay\n"
        );
    }

    #[test]
    fn the_first_step_follows_the_sizes() {
        let native = (2560, 1440);
        for (requested, received, drawn, scaling, advice) in [
            (native, native, native, "none, 1:1", None),
            (native, native, (1280, 720), "0.50×", Some("full screen")),
            (native, (1920, 1080), native, "1.33×", Some("another size")),
            // Fit rounds the short side: still 1.41 both ways, not stretched.
            (
                (1366, 768),
                (1366, 768),
                (1920, 1079),
                "1.41×",
                Some("Native"),
            ),
            (
                (1920, 1080),
                (1920, 1080),
                (3440, 1440),
                "1.79× across, 1.33× down",
                Some("Fit"),
            ),
        ] {
            let said = section(&facts(requested, received, drawn));
            assert!(said.contains(&format!("Scaling: {scaling}\n")), "{said}");
            let first = said.lines().find(|line| line.contains("Try first"));
            assert_eq!(first.is_some(), advice.is_some(), "{said}");
            assert!(
                first
                    .unwrap_or_default()
                    .contains(advice.unwrap_or_default())
            );
        }
    }

    #[test]
    fn packed_transport_is_never_scaling_even_when_padding_makes_it_no_double_height() {
        for (size, coded) in [
            ((3840, 2160), "3840 × 4320"),
            ((3440, 1440), "3456 × 2880"),
            ((1366, 766), "1408 × 1536"),
        ] {
            let mut packed = facts(size, size, size);
            packed.picture.packed = true;
            let said = section(&packed);
            assert!(said.contains(&format!("travels as {coded}.")), "{said}");
            assert!(said.contains("Scaling: none, 1:1"), "{said}");
            assert!(!said.contains("For text"), "{said}");
        }
        let mut native = facts((1920, 1080), (1920, 1080), (1920, 1080));
        native.picture.format = VIDEO_FORMAT_H265_REXT8_444;
        let said = section(&native);
        assert!(
            !said.contains("Transport") && !said.contains("For text"),
            "{said}"
        );
    }

    #[test]
    fn a_full_color_fallback_says_why_instead_of_offering_it_again() {
        let mut refused = facts((1920, 1080), (1920, 1080), (1920, 1080));
        refused.picture.without_444 = Some("the PC offers no packed mode");
        let said = section(&refused);
        assert!(said.contains("not used: the PC offers no packed mode\n"));
        assert!(!said.contains("4:4:4 full color"), "{said}");
        let mut pyrowave = facts((1920, 1080), (1920, 1080), (1920, 1080));
        pyrowave.picture.format = VIDEO_FORMAT_PYROWAVE;
        let said = section(&pyrowave);
        assert!(
            !said.contains("4:4:4 full color"),
            "its row is hidden: {said}"
        );
    }

    #[test]
    fn rates_keep_their_names_and_a_slow_source_is_no_fault() {
        let rates = Facts {
            requested_fps: Some(120.0),
            source_fps: Some(48.0),
            received_fps: Some(119.5),
            session_kbps: Some(50_000),
            encoder_kbps: Some(20_000),
            received_mbps: Some(12.34),
            ..Facts::default()
        };
        let said = section(&rates);
        assert!(said.contains(
            "Frame rate: requested 120.0, new from the game or desktop 48.0, received 119.5. Not a fault"
        ));
        assert!(said.contains(
            "Bitrate: session target 50.0 Mbps, encoder target in the PC's last network notice 20.0 Mbps, video received 12.3 Mbps\n"
        ));
        let steady = Facts {
            source_fps: None,
            encoder_kbps: None,
            ..rates
        };
        let said = section(&steady);
        assert!(!said.contains("Frame rate:"), "{said}");
        assert!(said.contains("session target 50.0 Mbps, video received"));
        let unmeasured = section(&Facts {
            received_mbps: None,
            ..steady
        });
        assert!(unmeasured.contains("Bitrate: session target 50.0 Mbps\n"));
    }

    #[test]
    fn what_is_unknown_is_left_out() {
        assert_eq!(section(&Facts::default()), "");
        let said = section(&Facts {
            received_fps: Some(60.0),
            ..Facts::default()
        });
        for label in [
            "Size",
            "Scaling",
            "Transport",
            "Frame rate",
            "Bitrate",
            "Try first",
        ] {
            assert!(!said.contains(&format!("  {label}:")), "{said}");
        }
        let mut unplaced = facts((1920, 1080), (1920, 1080), (0, 0));
        unplaced.drawn = None;
        let said = section(&unplaced);
        assert!(said.contains("received 1920 × 1080\n") && !said.contains("Scaling"));
    }
}
