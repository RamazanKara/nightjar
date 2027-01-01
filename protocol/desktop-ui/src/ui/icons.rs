//! The launcher's icons: one line set with round ends on a 24-unit grid, solid only where the shape is
//! the message (Play, Stop, a favourite's star). Each is a vector path, flattened once, so it stays
//! sharp at every scale and takes any role's colour, high contrast included.

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use egui::{Color32, Mesh, Painter, Rect, Shape, Stroke, Vec2, vec2};

#[allow(
    dead_code,
    reason = "full launcher icon set; kept available across sections"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    Down,
    Up,
    Right,
    Gamepad,
    Controller,
    Keyboard,
    StarOn,
    Play,
    Grid,
    Stop,
    Link,
    Unlink,
    Key,
    Power,
    Moon,
    Folder,
    Sliders,
    Info,
    Help,
    Pencil,
    Refresh,
    Trash,
    Star,
    StarOff,
    Eye,
    EyeOff,
    Monitor,
    /// Split screen: a screen cut in two.
    Split,
    Work,
    Gear,
    Plus,
    Dots,
    Back,
    Mic,
    Lock,
    Video,
    Speaker,
    Network,
    Terminal,
    App,
    Close,
    Check,
    Backspace,
    Bolt,
    Stats,
    Mouse,
    Touch,
    Exit,
    Download,
    Camera,
    Guests,
    SpeakerOff,
    Usb,
    Picture,
    Wheel,
    Stick,
    Undo,
    Redo,
    Brush,
    Eraser,
    Hand,
    Dropper,
    Minus,
    Fold,
    Unfold,
    StraightLine,
    Grip,
    FlashDrive,
}

/// How many icons there are: one place in [`flat`]'s cache for each.
const COUNT: usize = Icon::FlashDrive as usize + 1;

/// The line's weight on the grid, a chevron's, and the thinnest a line gets on screen.
const LINE: f32 = 1.75;
const CHEVRON: f32 = 2.0;
const THINNEST: f32 = 1.2;

/// An icon on the grid: what is stroked, what is solid, and its dots.
struct Drawing {
    /// SVG path data.
    lines: &'static str,
    /// SVG path data of one solid outline that every point of its middle sees whole.
    solid: &'static str,
    /// Centre and radius.
    dots: &'static [(f32, f32, f32)],
    weight: f32,
}

const fn lines(lines: &'static str) -> Drawing {
    with_dots(lines, &[])
}

const fn with_dots(lines: &'static str, dots: &'static [(f32, f32, f32)]) -> Drawing {
    Drawing {
        lines,
        solid: "",
        dots,
        weight: LINE,
    }
}

const fn chevron(lines: &'static str) -> Drawing {
    Drawing {
        weight: CHEVRON,
        ..with_dots(lines, &[])
    }
}

const fn solid(solid: &'static str) -> Drawing {
    Drawing {
        solid,
        ..with_dots("", &[])
    }
}

const STAR: &str = "m12 3.8 2.5 5.1 5.7.8-4.1 4 1 5.6-5.1-2.6-5.1 2.6 1-5.6-4.1-4 5.7-.8Z";

const fn drawing(icon: Icon) -> Drawing {
    match icon {
        Icon::Search => {
            lines("M17.3 11a6.3 6.3 0 1 1-12.6 0a6.3 6.3 0 1 1 12.6 0ZM15.8 15.8l4.4 4.4")
        }
        Icon::Down => chevron("m6.5 9.5 5.5 5.5 5.5-5.5"),
        Icon::Up => chevron("m6.5 14.5 5.5-5.5 5.5 5.5"),
        Icon::Right => chevron("m9.5 6.5 5.5 5.5-5.5 5.5"),
        Icon::Back => chevron("M14.5 6.5 9 12l5.5 5.5"),
        Icon::Gamepad | Icon::Controller => with_dots(
            "M7 7.2h10a4.7 4.7 0 0 1 4.6 3.8l.8 4.1a2.7 2.7 0 0 1-4.7 2.3l-1.6-1.8H7.9l-1.6 1.8a2.7 \
             2.7 0 0 1-4.7-2.3l.8-4.1A4.7 4.7 0 0 1 7 7.2ZM8.3 10v3M6.8 11.5h3",
            &[(15.2, 12.8, 1.15), (17.3, 10.6, 1.15)],
        ),
        Icon::Keyboard => with_dots(
            "M5.2 6h13.6a2.4 2.4 0 0 1 2.4 2.4v7.2a2.4 2.4 0 0 1-2.4 2.4H5.2a2.4 2.4 0 0 1-2.4-2.4V8.4\
             A2.4 2.4 0 0 1 5.2 6ZM8.4 14.2h7.2",
            &[
                (6.6, 10.0, 1.0),
                (10.2, 10.0, 1.0),
                (13.8, 10.0, 1.0),
                (17.4, 10.0, 1.0),
            ],
        ),
        Icon::Star => lines(STAR),
        Icon::StarOn => solid(STAR),
        Icon::StarOff => {
            lines("m12 3.8 2.5 5.1 5.7.8-4.1 4 1 5.6-5.1-2.6-5.1 2.6 1-5.6-4.1-4 5.7-.8ZM4 4l16 16")
        }
        Icon::Play => solid(
            "M7.5 5.6c0-1 1.1-1.6 1.9-1.1l10 6.4a1.3 1.3 0 0 1 0 2.2l-10 6.4c-.8.5-1.9-.1-1.9-1.1Z",
        ),
        Icon::Stop => solid(
            "M9.2 7.2h5.6a2 2 0 0 1 2 2v5.6a2 2 0 0 1-2 2H9.2a2 2 0 0 1-2-2V9.2a2 2 0 0 1 2-2Z",
        ),
        Icon::Grid => lines(
            "M5.8 4h3a1.8 1.8 0 0 1 1.8 1.8v3a1.8 1.8 0 0 1-1.8 1.8h-3A1.8 1.8 0 0 1 4 8.8v-3A1.8 1.8 0 0 1 \
             5.8 4ZM15.2 4h3A1.8 1.8 0 0 1 20 5.8v3a1.8 1.8 0 0 1-1.8 1.8h-3a1.8 1.8 0 0 1-1.8-1.8v-3A1.8 \
             1.8 0 0 1 15.2 4ZM5.8 13.4h3a1.8 1.8 0 0 1 1.8 1.8v3A1.8 1.8 0 0 1 8.8 20h-3A1.8 1.8 0 0 1 4 \
             18.2v-3a1.8 1.8 0 0 1 1.8-1.8ZM15.2 13.4h3a1.8 1.8 0 0 1 1.8 1.8v3a1.8 1.8 0 0 1-1.8 1.8h-3a1.8 \
             1.8 0 0 1-1.8-1.8v-3a1.8 1.8 0 0 1 1.8-1.8Z",
        ),
        Icon::Link => lines(
            "m11 8.3 2-2a3.33 3.33 0 0 1 4.7 4.7l-2 2M13 15.7l-2 2A3.33 3.33 0 0 1 6.3 13l2-2M9.7 14.3l4.6-4.6",
        ),
        Icon::Unlink => lines(
            "m11 8.3 2-2a3.33 3.33 0 0 1 4.7 4.7l-2 2M13 15.7l-2 2A3.33 3.33 0 0 1 6.3 13l2-2M5 5l14 14",
        ),
        Icon::Key => lines(
            "M11.9 15.5a3.9 3.9 0 1 1-7.8 0a3.9 3.9 0 1 1 7.8 0ZM10.8 12.7 19.5 4M16.3 7.2l2.7 2.7M13.4 \
             10.1l2 2",
        ),
        Icon::Power => lines("M12 3.6v7.6M7 6.6a7.8 7.8 0 1 0 10 0"),
        Icon::Moon => lines("M19.8 14.2A8.1 8.1 0 0 1 9.8 4.2a8.1 8.1 0 1 0 10 10Z"),
        Icon::Folder => lines(
            "M3.5 7.6a2.1 2.1 0 0 1 2.1-2.1h3.6a2 2 0 0 1 1.5.7l1 1.2a2 2 0 0 0 1.5.7h5.2a2.1 2.1 0 0 1 \
             2.1 2.1v6.2a2.1 2.1 0 0 1-2.1 2.1H5.6a2.1 2.1 0 0 1-2.1-2.1Z",
        ),
        Icon::Sliders => lines(
            "M4 7.5h9.3M18.1 7.5H20M4 16.5h1.9M10.7 16.5H20M18.1 7.5a2.4 2.4 0 1 1-4.8 0a2.4 2.4 0 1 1 4.8 \
             0ZM10.7 16.5a2.4 2.4 0 1 1-4.8 0a2.4 2.4 0 1 1 4.8 0Z",
        ),
        Icon::Info => with_dots(
            "M20.7 12a8.7 8.7 0 1 1-17.4 0a8.7 8.7 0 1 1 17.4 0ZM12 11.3v5.1",
            &[(12.0, 7.9, 1.15)],
        ),
        Icon::Help => with_dots(
            "M20.7 12a8.7 8.7 0 1 1-17.4 0a8.7 8.7 0 1 1 17.4 0ZM9.6 9.6a2.5 2.5 0 1 1 3.6 2.3c-.8.4-1.2.9\
             -1.2 1.7",
            &[(12.0, 16.6, 1.15)],
        ),
        Icon::Pencil => lines("m4.5 19.5.9-3.9L15.9 5.1a2.1 2.1 0 0 1 3 3L8.4 18.6ZM14.1 6.9l3 3"),
        Icon::Refresh => lines("M19.6 12a7.6 7.6 0 1 1-2.3-5.4L20 9M20 4.4V9h-4.6"),
        Icon::Trash => lines(
            "M4.5 6.8h15M9.2 6.6V5.4a1.6 1.6 0 0 1 1.6-1.6h2.4a1.6 1.6 0 0 1 1.6 1.6v1.2M6.4 6.9l.8 11.3a2 2 \
             0 0 0 2 1.9h5.6a2 2 0 0 0 2-1.9l.8-11.3M10.2 10.8V16M13.8 10.8V16",
        ),
        Icon::Eye => lines(
            "M2.8 12C5 8.2 8.2 6.2 12 6.2c3.8 0 7 2 9.2 5.8-2.2 3.8-5.4 5.8-9.2 5.8-3.8 0-7-2-9.2-5.8ZM14.9 \
             12a2.9 2.9 0 1 1-5.8 0a2.9 2.9 0 1 1 5.8 0Z",
        ),
        Icon::EyeOff => lines(
            "M2.8 12C5 8.2 8.2 6.2 12 6.2c3.8 0 7 2 9.2 5.8-2.2 3.8-5.4 5.8-9.2 5.8-3.8 0-7-2-9.2-5.8ZM14.9 \
             12a2.9 2.9 0 1 1-5.8 0a2.9 2.9 0 1 1 5.8 0ZM4.5 4.5l15 15",
        ),
        Icon::Monitor => lines(
            "M5.4 4h13.2A2.4 2.4 0 0 1 21 6.4V14a2.4 2.4 0 0 1-2.4 2.4H5.4A2.4 2.4 0 0 1 3 14V6.4A2.4 2.4 0 0 \
             1 5.4 4ZM12 16.4V20M8.4 20h7.2",
        ),
        Icon::Split => lines(
            "M5.4 4.8h13.2A2.4 2.4 0 0 1 21 7.2v9.6a2.4 2.4 0 0 1-2.4 2.4H5.4A2.4 2.4 0 0 1 3 16.8V7.2A2.4 \
             2.4 0 0 1 5.4 4.8ZM12 4.8v14.4",
        ),
        Icon::Work => lines(
            "M5.4 4h8.2A2.4 2.4 0 0 1 16 6.4v5.7a2.4 2.4 0 0 1-2.4 2.4H5.4A2.4 2.4 0 0 1 3 12.1V6.4A2.4 2.4 0 \
             0 1 5.4 4ZM19 9.2a2.2 2.2 0 0 1 2 2.2V17a3 3 0 0 1-3 3h-7.6a2.2 2.2 0 0 1-2.2-2",
        ),
        // Drawn by `gear`.
        Icon::Gear => lines(""),
        Icon::Plus => lines("M12 5.5v13M5.5 12h13"),
        Icon::Dots => with_dots(
            "",
            &[(5.4, 12.0, 1.7), (12.0, 12.0, 1.7), (18.6, 12.0, 1.7)],
        ),
        Icon::Mic => lines(
            "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3ZM5.6 11.4a6.4 6.4 0 0 0 12.8 0M12 17.8V21",
        ),
        Icon::Lock => lines(
            "M7.6 10.6h8.8a2.6 2.6 0 0 1 2.6 2.6v4.6a2.6 2.6 0 0 1-2.6 2.6H7.6A2.6 2.6 0 0 1 5 17.8v-4.6a2.6 \
             2.6 0 0 1 2.6-2.6ZM8.2 10.6V8.2a3.8 3.8 0 0 1 7.6 0v2.4",
        ),
        Icon::Video => lines(
            "M5.4 6.4h7.8a2.4 2.4 0 0 1 2.4 2.4v6.4a2.4 2.4 0 0 1-2.4 2.4H5.4A2.4 2.4 0 0 1 3 15.2V8.8A2.4 2.4 \
             0 0 1 5.4 6.4ZM15.6 10.7l4.1-2.6a.9.9 0 0 1 1.4.8v6.2a.9.9 0 0 1-1.4.8l-4.1-2.6",
        ),
        Icon::Speaker => lines(
            "M4 9.7v4.6h3.1l4.9 3.9V5.8L7.1 9.7ZM15.7 9.1a4.1 4.1 0 0 1 0 5.8M18.3 6.6a7.7 7.7 0 0 1 0 10.8",
        ),
        Icon::Network => with_dots(
            "M2.8 9.2a13.4 13.4 0 0 1 18.4 0M6 12.8a8.8 8.8 0 0 1 12 0M9.2 16.2a4 4 0 0 1 5.6 0",
            &[(12.0, 19.2, 1.3)],
        ),
        Icon::Terminal => lines(
            "M5.8 4.5h12.4A2.8 2.8 0 0 1 21 7.3v9.4a2.8 2.8 0 0 1-2.8 2.8H5.8A2.8 2.8 0 0 1 3 16.7V7.3a2.8 \
             2.8 0 0 1 2.8-2.8ZM7 9.2l3 2.8-3 2.8M12.8 15H17",
        ),
        Icon::App => {
            lines("M8 4h8a4 4 0 0 1 4 4v8a4 4 0 0 1-4 4H8a4 4 0 0 1-4-4V8a4 4 0 0 1 4-4ZM9 12h6")
        }
        Icon::Close => lines("m6.8 6.8 10.4 10.4M17.2 6.8 6.8 17.2"),
        Icon::Check => chevron("m5.5 12.6 4.2 4.2 8.8-9.2"),
        Icon::Backspace => lines(
            "M9 5.8h9.4A2.2 2.2 0 0 1 20.6 8v8a2.2 2.2 0 0 1-2.2 2.2H9a2.2 2.2 0 0 1-1.7-.8L3.2 12l4.1-5.4A2.2 \
             2.2 0 0 1 9 5.8ZM11.8 9.6l4.8 4.8M16.6 9.6l-4.8 4.8",
        ),
        Icon::Bolt => lines("M13 3.4 5.4 13.6h5.4l-.4 7L18.2 10.2h-5.5Z"),
        Icon::Stats => lines("M5 19.5v-6M12 19.5v-15M19 19.5v-10"),
        Icon::Mouse => lines(
            "M12 3a5.4 5.4 0 0 1 5.4 5.4v7.2a5.4 5.4 0 0 1-10.8 0V8.4A5.4 5.4 0 0 1 12 3ZM12 6.8v3.2",
        ),
        Icon::Touch => lines(
            "M9.2 13.6V5.9a1.6 1.6 0 0 1 3.2 0v5.2M12.4 11.2a1.5 1.5 0 0 1 3 0v.9a1.5 1.5 0 0 1 3 0v3.3a5.1 \
             5.1 0 0 1-5.1 5.1h-.7a5.1 5.1 0 0 1-4.1-2.1L5.6 14.6a1.5 1.5 0 0 1 2.3-1.9l1.3 1.5",
        ),
        Icon::Exit => lines("M10 4H7a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h3M15.5 8l4 4-4 4M19.2 12H10"),
        Icon::Download => lines(
            "M12 4v10.6M7.6 10.4l4.4 4.4 4.4-4.4M4.6 16.4v1.4a2 2 0 0 0 2 2h10.8a2 2 0 0 0 2-2v-1.4",
        ),
        Icon::Camera => lines(
            "M4 8.4A1.9 1.9 0 0 1 5.9 6.5h2l1.4-2.1h5.4l1.4 2.1h2A1.9 1.9 0 0 1 20 8.4v8.7a1.9 1.9 0 0 1-1.9 \
             1.9H5.9A1.9 1.9 0 0 1 4 17.1ZM15.2 12.6a3.2 3.2 0 1 1-6.4 0a3.2 3.2 0 1 1 6.4 0Z",
        ),
        Icon::Guests => lines(
            "M12.2 8a3.2 3.2 0 1 1-6.4 0a3.2 3.2 0 1 1 6.4 0ZM3 19.2c0-3 2.5-5 6-5c3.5 0 6 2 6 5M15.2 5.4a2.7 2.7 0 0 1 \
             0 5.3M17.4 14.5c2.2.6 3.6 2.3 3.6 4.7",
        ),
        Icon::SpeakerOff => {
            lines("M4 9.6h3.2L12 5.6v12.8l-4.8-4H4ZM15.4 9.6l4.8 4.8M20.2 9.6l-4.8 4.8")
        }
        // Android's ic_usb.
        Icon::Usb => lines(
            "M12 3v15M9.5 5.5 12 3l2.5 2.5M12 15 7 12v-1.5M12 13l5-3V8M15.5 5h3v3h-3ZM5.5 9a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0M10.5 19.5a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0",
        ),
        Icon::Wheel => lines(
            "M20.2 12a8.2 8.2 0 1 1-16.4 0a8.2 8.2 0 1 1 16.4 0ZM14.4 12a2.4 2.4 0 1 1-4.8 0a2.4 2.4 0 1 1 4.8 \
             0ZM3.9 11.1h5.8M14.3 11.1h5.8M12 14.4v5.8",
        ),
        Icon::Stick => lines(
            "M5 20h14M7 20v-2.4A1.6 1.6 0 0 1 8.6 16h6.8a1.6 1.6 0 0 1 1.6 1.6V20M12 16v-5M9.8 11V6a2.2 2.2 0 0 1 \
             4.4 0v5ZM14.2 6.8h1.8",
        ),
        Icon::Undo => lines("M9 4.5 3.5 10 9 15.5M4 10h10.5a6.1 6.1 0 0 1 6.1 6.1v2.5"),
        Icon::Redo => lines("m15 4.5 5.5 5.5-5.5 5.5M20 10H9.5a6.1 6.1 0 0 0-6.1 6.1v2.5"),
        Icon::Brush => lines(
            "M9 13c1-3.5 7.7-9.2 10.1-10.2 1.5-.6 2.8.6 2.1 2.1C20 7.4 14.4 14 11 15M9 13c-2.6-.4-4.1 1-4.7 3.5-.4 1.8-1.3 2.7-2 3.3 4.5 1.1 9.6.1 8.7-4.8Z",
        ),
        Icon::Eraser => lines(
            "m3.3 13.4 9.9-10a1.7 1.7 0 0 1 2.4 0l5 5a1.7 1.7 0 0 1 0 2.4L11 20.4H8l-4.7-4.6a1.7 1.7 0 0 1 0-2.4ZM7.9 9l7.2 7.3M10.8 20.4H21",
        ),
        // A separate stroke per finger avoids a 180° turn inside the outline.
        Icon::Hand => lines(
            "M7.1 12V5.8a1.7 1.7 0 0 1 3.4 0v5.3 M10.5 5.8V3.6a1.7 1.7 0 0 1 3.4 0v7.5 M13.9 5.1a1.7 1.7 0 0 1 3.4 0v7 M17.3 7.9a1.6 1.6 0 0 1 3.2 0v6.2c0 5.1-3.3 7.4-7.2 7.4-3 0-4.4-.8-6.2-3l-4.2-5.3c-1.5-2 .6-4 2.4-2.7l1.8 1.5",
        ),
        Icon::Dropper => {
            lines("m9 8 7 7M11 9.9l-7 7V20l-1 1 1-1h3l7-7m-2.5-3 6-6a2.2 2.2 0 0 1 3.1 3.1l-6 6")
        }
        Icon::Minus => lines("M5 12h14"),
        Icon::Fold => lines("M5 4v16M18 5l-7 7 7 7"),
        Icon::Unfold => lines("M19 4v16M6 5l7 7-7 7"),
        Icon::StraightLine => with_dots("M6 18 18 6", &[(5., 19., 2.), (19., 5., 2.)]),
        Icon::Grip => with_dots(
            "",
            &[
                (9., 6., 1.3),
                (15., 6., 1.3),
                (9., 12., 1.3),
                (15., 12., 1.3),
                (9., 18., 1.3),
                (15., 18., 1.3),
            ],
        ),
        Icon::FlashDrive => lines(
            "M8.9 9h6.2a1.9 1.9 0 0 1 1.9 1.9v7.2a1.9 1.9 0 0 1-1.9 1.9H8.9A1.9 1.9 0 0 1 7 18.1v-7.2A1.9 1.9 0 0 1 \
             8.9 9ZM9.2 9V4h5.6v5",
        ),
        Icon::Picture => with_dots(
            "M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM4.4 16.6l4.6-4.6 4 4 2.4-2.4 \
             4.2 4.2",
            &[(14.7, 8.5, 1.1)],
        ),
    }
}

/// One line of an icon, flattened: its points on the grid, and whether it returns to its start.
struct Line {
    points: Vec<Vec2>,
    closed: bool,
}

/// A drawing with its curves flattened.
struct Flat {
    lines: Vec<Line>,
    solid: Vec<Vec2>,
}

fn flat(icon: Icon) -> &'static Flat {
    static CACHE: [OnceLock<Flat>; COUNT] = [const { OnceLock::new() }; COUNT];
    CACHE[icon as usize].get_or_init(|| {
        let art = drawing(icon);
        Flat {
            lines: if icon == Icon::Gear {
                gear()
            } else {
                flatten(art.lines)
            },
            solid: flatten(art.solid)
                .into_iter()
                .next()
                .map_or(Vec::new(), |line| line.points),
        }
    })
}

/// Draws `icon` into the square `rect` in `color`.
pub fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    painter.extend(shapes(icon, rect, color));
}

/// The shapes of `icon` in the square `rect`.
pub fn shapes(icon: Icon, rect: Rect, color: Color32) -> Vec<Shape> {
    shapes_at(icon, rect, color, drawing(icon).weight)
}

/// [`shapes`] with its lines `weight` wide on the 24-unit grid: a big drawing takes a thinner one.
pub fn shapes_at(icon: Icon, rect: Rect, color: Color32, weight: f32) -> Vec<Shape> {
    let (art, flat) = (drawing(icon), flat(icon));
    let s = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - Vec2::splat(12.0 * s);
    let at = |p: &Vec2| origin + *p * s;
    let width = (weight * s).max(THINNEST);
    let stroke = Stroke::new(width, color);
    let mut out = Vec::new();
    if !flat.solid.is_empty() {
        // A fan from the middle under an outline of its own colour, which rounds the corners and
        // softens the edge.
        let middle =
            flat.solid.iter().fold(Vec2::ZERO, |sum, p| sum + *p) / flat.solid.len() as f32;
        let mut mesh = Mesh::default();
        mesh.colored_vertex(at(&middle), color);
        for p in &flat.solid {
            mesh.colored_vertex(at(p), color);
        }
        let count = flat.solid.len() as u32;
        for i in 0..count {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
        }
        out.push(Shape::mesh(mesh));
        out.push(Shape::closed_line(
            flat.solid.iter().map(at).collect(),
            Stroke::new((1.4 * s).max(1.0), color),
        ));
    }
    for line in &flat.lines {
        let points: Vec<_> = line.points.iter().map(at).collect();
        if line.closed {
            out.push(Shape::closed_line(points, stroke));
            continue;
        }
        // Round ends, as the design's lines have.
        for end in [points.first(), points.last()].into_iter().flatten() {
            out.push(Shape::circle_filled(*end, width / 2.0, color));
        }
        out.push(Shape::line(points, stroke));
    }
    for (x, y, r) in art.dots {
        out.push(Shape::circle_filled(
            at(&vec2(*x, *y)),
            (r * s).max(THINNEST / 2.0),
            color,
        ));
    }
    out
}

/// The numbers and letters of SVG path data: `4.1a2.7` and `1-4.7.5` are what they are there.
struct Tokens<'a>(&'a [u8]);

impl Tokens<'_> {
    fn skip(&mut self) {
        while let [b' ' | b',' | b'\n', rest @ ..] = self.0 {
            self.0 = rest;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        match self.0 {
            [c, rest @ ..] if c.is_ascii_alphabetic() => {
                self.0 = rest;
                Some(*c)
            }
            _ => None,
        }
    }

    fn done(&mut self) -> bool {
        self.skip();
        self.0.is_empty()
    }

    fn number(&mut self) -> f32 {
        self.skip();
        let (mut end, mut point) = (0, false);
        while let Some(c) = self.0.get(end) {
            match c {
                b'-' if end == 0 => {}
                b'.' if !point => point = true,
                b'0'..=b'9' => {}
                _ => break,
            }
            end += 1;
        }
        let (number, rest) = self.0.split_at(end);
        self.0 = rest;
        std::str::from_utf8(number)
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0.0)
    }

    /// An arc's flag is one digit, whatever follows it.
    fn flag(&mut self) -> bool {
        self.skip();
        match self.0 {
            [c, rest @ ..] => {
                self.0 = rest;
                *c == b'1'
            }
            [] => false,
        }
    }

    fn point(&mut self) -> Vec2 {
        let x = self.number();
        vec2(x, self.number())
    }
}

/// SVG path data as lines on the grid: moves, lines, cubic curves and arcs of a circle, absolute and
/// relative, which is all the drawings use.
fn flatten(data: &str) -> Vec<Line> {
    let mut tokens = Tokens(data.as_bytes());
    let mut out: Vec<Line> = Vec::new();
    let (mut at, mut start, mut command) = (Vec2::ZERO, Vec2::ZERO, b'M');
    while !tokens.done() {
        if let Some(c) = tokens.command() {
            command = c;
        }
        let from = if command.is_ascii_lowercase() {
            at
        } else {
            Vec2::ZERO
        };
        let mut to = |points: &[Vec2]| {
            if let Some(line) = out.last_mut() {
                line.points.extend(points);
            }
        };
        match command.to_ascii_uppercase() {
            b'M' => {
                at = from + tokens.point();
                start = at;
                out.push(Line {
                    points: vec![at],
                    closed: false,
                });
                // What follows a move without a letter of its own is a line.
                command = if command == b'm' { b'l' } else { b'L' };
            }
            b'L' => {
                at = from + tokens.point();
                to(&[at]);
            }
            b'H' => {
                at.x = from.x + tokens.number();
                to(&[at]);
            }
            b'V' => {
                at.y = from.y + tokens.number();
                to(&[at]);
            }
            b'C' => {
                let (a, b, end) = (
                    from + tokens.point(),
                    from + tokens.point(),
                    from + tokens.point(),
                );
                let curve: Vec<Vec2> = (1..=16)
                    .map(|i| {
                        let t = i as f32 / 16.0;
                        let u = 1.0 - t;
                        at * (u * u * u)
                            + a * (3.0 * u * u * t)
                            + b * (3.0 * u * t * t)
                            + end * (t * t * t)
                    })
                    .collect();
                to(&curve);
                at = end;
            }
            b'A' => {
                let r = tokens.number();
                // The other radius and the turn: every arc here is a circle's.
                let _ = (tokens.number(), tokens.number());
                let (large, sweep) = (tokens.flag(), tokens.flag());
                let end = from + tokens.point();
                to(&arc(at, end, r, large, sweep));
                at = end;
            }
            letter => {
                debug_assert_eq!(
                    letter, b'Z',
                    "an icon's path has a letter this does not draw"
                );
                if let Some(line) = out.last_mut() {
                    line.closed = true;
                    // The outline is closed by its flag; its start is there already.
                    if line.points.len() > 1
                        && line
                            .points
                            .last()
                            .is_some_and(|p| (*p - start).length() < 0.02)
                    {
                        line.points.pop();
                    }
                }
                at = start;
            }
        }
    }
    out
}

/// The points after `from` along the arc to `to` on a circle of radius `r`, SVG's two flags choosing
/// among the four there are.
fn arc(from: Vec2, to: Vec2, r: f32, large: bool, sweep: bool) -> Vec<Vec2> {
    let half = (to - from) / 2.0;
    let chord = half.length();
    if chord < 1e-4 {
        return Vec::new();
    }
    let r = r.max(chord);
    let rise = (r * r - chord * chord).max(0.0).sqrt() / chord;
    let side = if large == sweep { 1.0 } else { -1.0 };
    let center = from + half + vec2(half.y, -half.x) * rise * side;
    let (a, b) = ((from - center).angle(), (to - center).angle());
    let mut turn = b - a;
    if sweep && turn < 0.0 {
        turn += TAU;
    } else if !sweep && turn > 0.0 {
        turn -= TAU;
    }
    let steps = (turn.abs() / TAU * 44.0).ceil().max(3.0) as usize;
    (1..=steps)
        .map(|i| {
            let t = a + turn * i as f32 / steps as f32;
            center + vec2(t.cos(), t.sin()) * r
        })
        .collect()
}

/// A gear of eight soft teeth around its hub.
fn gear() -> Vec<Line> {
    let middle = Vec2::splat(12.0);
    let circle = |r: f32, steps: usize| -> Vec<Vec2> {
        (0..steps)
            .map(|i| {
                let a = i as f32 / steps as f32 * TAU;
                middle + vec2(a.cos(), a.sin()) * r
            })
            .collect()
    };
    let steps = 96;
    let rim = (0..steps)
        .map(|i| {
            let a = i as f32 / steps as f32 * TAU;
            // A wave with flat tops and feet.
            let tooth = ((a * 8.0).cos() * 2.2).clamp(-1.0, 1.0);
            let ease = (tooth * PI / 2.0).sin();
            middle + vec2(a.cos(), a.sin()) * (7.9 + 1.0 * ease)
        })
        .collect();
    vec![
        Line {
            points: rim,
            closed: true,
        },
        Line {
            points: circle(3.0, 32),
            closed: true,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;

    const ALL: [Icon; COUNT] = [
        Icon::Search,
        Icon::Down,
        Icon::Up,
        Icon::Right,
        Icon::Gamepad,
        Icon::Controller,
        Icon::Keyboard,
        Icon::StarOn,
        Icon::Play,
        Icon::Grid,
        Icon::Stop,
        Icon::Link,
        Icon::Unlink,
        Icon::Key,
        Icon::Power,
        Icon::Moon,
        Icon::Folder,
        Icon::Sliders,
        Icon::Info,
        Icon::Help,
        Icon::Pencil,
        Icon::Refresh,
        Icon::Trash,
        Icon::Star,
        Icon::StarOff,
        Icon::Eye,
        Icon::EyeOff,
        Icon::Monitor,
        Icon::Split,
        Icon::Work,
        Icon::Gear,
        Icon::Plus,
        Icon::Dots,
        Icon::Back,
        Icon::Mic,
        Icon::Lock,
        Icon::Video,
        Icon::Speaker,
        Icon::Network,
        Icon::Terminal,
        Icon::App,
        Icon::Close,
        Icon::Check,
        Icon::Backspace,
        Icon::Bolt,
        Icon::Stats,
        Icon::Mouse,
        Icon::Touch,
        Icon::Exit,
        Icon::Download,
        Icon::Camera,
        Icon::Guests,
        Icon::SpeakerOff,
        Icon::Usb,
        Icon::Picture,
        Icon::Wheel,
        Icon::Stick,
        Icon::Undo,
        Icon::Redo,
        Icon::Brush,
        Icon::Eraser,
        Icon::Hand,
        Icon::Dropper,
        Icon::Minus,
        Icon::Fold,
        Icon::Unfold,
        Icon::StraightLine,
        Icon::Grip,
        Icon::FlashDrive,
    ];

    #[test]
    fn every_icon_draws_inside_its_square() {
        for size in [16.0, 24.0, 40.0] {
            let rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(size));
            for icon in ALL {
                let shapes = shapes(icon, rect, Color32::WHITE);
                assert!(!shapes.is_empty(), "{icon:?} draws nothing");
                let bounds = shapes
                    .iter()
                    .fold(Rect::NOTHING, |b, s| b.union(s.visual_bounding_rect()));
                assert!(
                    rect.expand(1.0).contains_rect(bounds),
                    "{icon:?} at {size} spills out of its square: {bounds:?}"
                );
            }
        }
    }

    #[test]
    fn pan_fingers_stay_inside_the_key_after_tessellation() {
        let ctx = egui::Context::default();
        for size in [18., 21.] {
            let rect = Rect::from_min_size(Pos2::new(100., 100.), Vec2::splat(size));
            let mut out = ctx.run_ui(Default::default(), |ui| {
                paint(ui.painter(), Icon::Hand, rect, Color32::WHITE);
            });
            out.textures_delta.clear();
            let meshes = ctx.tessellate(out.shapes, 1.);
            assert!(!meshes.is_empty());
            for primitive in meshes {
                if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                    assert!(
                        mesh.vertices
                            .iter()
                            .all(|v| rect.expand(1.).contains(v.pos))
                    );
                }
            }
        }
    }

    #[test]
    fn path_data_reads_as_svg_does() {
        // A relative move starts lines, numbers run together, and an arc's flags are single digits.
        let mark = flatten("m2 3 4-1.5.5 2H4M12 6a6 6 0 0112 0Z");
        assert_eq!(mark.len(), 2);
        assert_eq!(
            mark[0].points,
            [
                vec2(2.0, 3.0),
                vec2(6.0, 1.5),
                vec2(6.5, 3.5),
                vec2(4.0, 3.5)
            ]
        );
        assert!(!mark[0].closed && mark[1].closed);
        // Half a turn over the top: every point is 6 from the middle and none below it.
        let middle = vec2(18.0, 6.0);
        assert!(
            mark[1]
                .points
                .iter()
                .all(|p| ((*p - middle).length() - 6.0).abs() < 0.01 && p.y < 6.01)
        );
        assert!(mark[1].points.len() > 12);
    }
}
