//! Play gear and a few other devices known by their numbers, with the names people use for them.
//!
//! The wheels, flight sticks and throttles are the ones Simple DirectMedia Layer lists in
//! `src/joystick/SDL_joystick.c` (Copyright (C) 1997-2026 Sam Lantinga, zlib licence); the names and
//! further models were checked against the public USB ID list (usb.ids). A name is given only where
//! the number stands for one product people know; the rest keep their own.

use super::Kind::{self, *};

/// `(vendor, product, kind, name)`; an empty name keeps the device's own.
pub(super) const MODELS: &[(u16, u16, Kind, &str)] = &[
    // Racing wheels.
    (0x0079, 0x1864, Wheel, ""),
    (0x044f, 0xb65d, Wheel, "Thrustmaster Wheel"),
    (0x044f, 0xb65e, Wheel, "Thrustmaster T500 RS"),
    (0x044f, 0xb664, Wheel, "Thrustmaster TX"),
    (0x044f, 0xb669, Wheel, "Thrustmaster TX"),
    (0x044f, 0xb66d, Wheel, "Thrustmaster T300 RS"),
    (0x044f, 0xb66e, Wheel, "Thrustmaster T300 RS"),
    (0x044f, 0xb66f, Wheel, "Thrustmaster T300 RS"),
    (0x044f, 0xb677, Wheel, "Thrustmaster T150"),
    (0x044f, 0xb67f, Wheel, "Thrustmaster TMX"),
    (0x044f, 0xb691, Wheel, "Thrustmaster TS-XW"),
    (0x044f, 0xb692, Wheel, "Thrustmaster TS-XW"),
    (0x044f, 0xb696, Wheel, "Thrustmaster T248"),
    (0x046d, 0xc24f, Wheel, "Logitech G29"),
    (0x046d, 0xc260, Wheel, "Logitech G29"),
    (0x046d, 0xc261, Wheel, "Logitech G920"),
    (0x046d, 0xc262, Wheel, "Logitech G920"),
    (0x046d, 0xc266, Wheel, "Logitech G923"),
    (0x046d, 0xc267, Wheel, "Logitech G923"),
    (0x046d, 0xc268, Wheel, "Logitech PRO Racing Wheel"),
    (0x046d, 0xc269, Wheel, "Logitech PRO Racing Wheel"),
    (0x046d, 0xc26d, Wheel, "Logitech G923"),
    (0x046d, 0xc26e, Wheel, "Logitech G923"),
    (0x046d, 0xc272, Wheel, "Logitech PRO Racing Wheel"),
    (0x046d, 0xc294, Wheel, "Logitech Driving Force"),
    (0x046d, 0xc295, Wheel, "Logitech MOMO Force"),
    (0x046d, 0xc298, Wheel, "Logitech Driving Force Pro"),
    (0x046d, 0xc299, Wheel, "Logitech G25"),
    (0x046d, 0xc29a, Wheel, "Logitech Driving Force GT"),
    (0x046d, 0xc29b, Wheel, "Logitech G27"),
    (0x046d, 0xca03, Wheel, "Logitech MOMO Racing"),
    (0x0483, 0x0522, Wheel, "Simagic Wheelbase"),
    (0x0483, 0xa355, Wheel, "VRS DirectForce Pro"),
    (0x0583, 0xa132, Wheel, ""),
    (0x0583, 0xa133, Wheel, ""),
    (0x0583, 0xa202, Wheel, ""),
    (0x0583, 0xb002, Wheel, ""),
    (0x0583, 0xb005, Wheel, ""),
    (0x0583, 0xb008, Wheel, ""),
    (0x0583, 0xb009, Wheel, ""),
    (0x0583, 0xb018, Wheel, ""),
    (0x0eb7, 0x0001, Wheel, "Fanatec ClubSport V2"),
    (0x0eb7, 0x0004, Wheel, "Fanatec ClubSport V2.5"),
    (0x0eb7, 0x0005, Wheel, "Fanatec CSL Elite"),
    (0x0eb7, 0x0006, Wheel, "Fanatec Podium DD1"),
    (0x0eb7, 0x0007, Wheel, "Fanatec Podium DD2"),
    (0x0eb7, 0x0011, Wheel, "Fanatec CSR"),
    (0x0eb7, 0x0020, Wheel, ""),
    (0x0eb7, 0x0197, Wheel, "Fanatec Porsche Wheel"),
    (0x0eb7, 0x038e, Wheel, "Fanatec ClubSport V1"),
    (0x0eb7, 0x0e03, Wheel, "Fanatec CSL Elite"),
    (0x11ff, 0x0511, Wheel, ""),
    (0x1209, 0xffb0, Wheel, "OpenFFBoard"),
    (0x16d0, 0x0d5a, Wheel, "Simucube 1"),
    (0x16d0, 0x0d5f, Wheel, "Simucube 2 Ultimate"),
    (0x16d0, 0x0d60, Wheel, "Simucube 2 Pro"),
    (0x16d0, 0x0d61, Wheel, "Simucube 2 Sport"),
    (0x2433, 0xf300, Wheel, "Asetek Invicta"),
    (0x2433, 0xf301, Wheel, "Asetek Forte"),
    (0x2433, 0xf303, Wheel, "Asetek La Prima"),
    (0x2433, 0xf306, Wheel, "Asetek Tony Kanaan"),
    (0x3416, 0x0301, Wheel, "Cammus C5"),
    (0x3416, 0x0302, Wheel, "Cammus C12"),
    (0x346e, 0x0000, Wheel, "MOZA R16/R21"),
    (0x346e, 0x0002, Wheel, "MOZA R9"),
    (0x346e, 0x0004, Wheel, "MOZA R5"),
    (0x346e, 0x0005, Wheel, "MOZA R3"),
    (0x346e, 0x0006, Wheel, "MOZA R12"),
    (0x36e6, 0x400f, Wheel, "PXN VD6"),
    // Pedals.
    (0x044f, 0xb678, Pedals, "Thrustmaster TFRP"),
    (0x044f, 0xb679, Pedals, "Thrustmaster T-Rudder"),
    (0x068e, 0x00f2, Pedals, "CH Flight Sim Pedals"),
    (0x068e, 0x0501, Pedals, "CH Pro Pedals"),
    (0x06a3, 0x0763, Pedals, "Saitek Pro Flight Rudder Pedals"),
    (
        0x06a3,
        0x0764,
        Pedals,
        "Saitek Pro Flight Combat Rudder Pedals",
    ),
    // Flight sticks and yokes.
    (0x044f, 0x0402, Stick, "Thrustmaster Warthog"),
    (0x044f, 0xb108, Stick, "Thrustmaster T.Flight Hotas X"),
    (0x044f, 0xb10a, Stick, "Thrustmaster T.16000M"),
    (0x046d, 0xc214, Stick, "Logitech Attack 3"),
    (0x046d, 0xc215, Stick, "Logitech Extreme 3D Pro"),
    (0x0583, 0x6258, Stick, ""),
    (0x0583, 0x688f, Stick, ""),
    (0x0583, 0x7070, Stick, ""),
    (0x0583, 0xa019, Stick, ""),
    (0x0583, 0xa131, Stick, ""),
    (0x0583, 0xa209, Stick, ""),
    (0x0583, 0xb010, Stick, ""),
    (0x0583, 0xb012, Stick, ""),
    (0x0583, 0xb013, Stick, ""),
    (0x068e, 0x00ff, Stick, "CH Flight Sim Yoke"),
    (0x06a3, 0x0255, Stick, "Saitek X52"),
    (0x06a3, 0x075c, Stick, "Saitek X52"),
    (0x06a3, 0x0762, Stick, "Saitek X52 Pro"),
    (0x06a3, 0x0bac, Stick, "Saitek Pro Flight Yoke"),
    (0x0738, 0x2215, Stick, "Saitek X-55 Stick"),
    (0x0738, 0x2221, Stick, "Logitech X56 Stick"),
    (0x10f5, 0x7084, Stick, "Turtle Beach VelocityOne"),
    (0x231d, 0x0126, Stick, "VKB Gunfighter"),
    (0x231d, 0x0127, Stick, "VKB Gunfighter"),
    (0x231d, 0x0200, Stick, "VKB Gladiator NXT Evo"),
    (0x3344, 0x4391, Stick, "VIRPIL MT-50CM3"),
    (0x3344, 0x8390, Stick, "VIRPIL MT-50CM3"),
    (0x362c, 0x0001, Stick, "Yawman Arrow"),
    // Throttles.
    (0x044f, 0x0404, Throttle, "Thrustmaster Warthog Throttle"),
    (0x044f, 0xb687, Throttle, "Thrustmaster TWCS"),
    (0x068e, 0x00f1, Throttle, "CH Pro Throttle"),
    (0x0738, 0xa215, Throttle, "Saitek X-55 Throttle"),
    (0x0738, 0xa221, Throttle, "Logitech X56 Throttle"),
    (
        0x10f5,
        0x7085,
        Throttle,
        "Turtle Beach VelocityOne Throttle",
    ),
    (0x3344, 0x0196, Throttle, "VIRPIL VMAX Prime Throttle"),
    // Controllers that also carry sound, which would make them look like a headset.
    (0x054c, 0x05c4, Controller, "DualShock 4"),
    (0x054c, 0x09cc, Controller, "DualShock 4"),
    (0x054c, 0x0ba0, Controller, "DualShock 4"),
    (0x054c, 0x0ce6, Controller, "DualSense"),
    (0x054c, 0x0df2, Controller, "DualSense Edge"),
    // The Xbox Wireless Adapter, whose one interface says nothing.
    (0x045e, 0x02e6, Receiver, "Xbox Wireless Adapter"),
    (0x045e, 0x02fe, Receiver, "Xbox Wireless Adapter"),
    // Webcams people know by a shorter name than they report.
    (0x046d, 0x082d, Camera, "Logitech C920"),
    (0x046d, 0x0892, Camera, "Logitech C920"),
    (0x046d, 0x08e5, Camera, "Logitech C920"),
];

/// Makers whose every USB device is of one kind, unless its name says otherwise ([`super::by_words`]).
pub(super) const MAKERS: &[(u16, Kind)] = &[
    (0x056a, Tablet),      // Wacom
    (0x068e, Stick),       // CH Products
    (0x0eb7, Wheel),       // Fanatec
    (0x1050, SecurityKey), // Yubico
    (0x231d, Stick),       // VKB
    (0x256c, Tablet),      // Huion, Gaomon
    (0x28bd, Tablet),      // XP-Pen
    (0x3344, Stick),       // VIRPIL Controls
    (0x3416, Wheel),       // Cammus
    (0x346e, Wheel),       // MOZA Racing
    (0x5543, Tablet),      // UC-Logic, UGEE
];
