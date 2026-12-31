//! The table as one JSON call, for the Android app: `{"devices": [{…Facts, "answers": {…},
//! "stand": "…"}], "ask": true, "pc": "needs_setup", "playing": false}` in, one entry for each device out, in order.

use rubylight_native_api::usb::UsbHostState;
use serde::{Deserialize, Serialize};

use super::{Answers, Device, Facts, Row, Stand, asks, device, key, listed, row, takes};

#[derive(Deserialize)]
struct Asked {
    #[serde(flatten)]
    facts: Facts,
    #[serde(default)]
    answers: Answers,
    #[serde(default)]
    stand: Stand,
}

#[derive(Deserialize)]
struct Call {
    devices: Vec<Asked>,
    #[serde(default)]
    ask: bool,
    /// The PC's state as its capabilities name it; none from a PC that does not tell.
    #[serde(default)]
    pc: Option<UsbHostState>,
    /// During a stream.
    #[serde(default)]
    playing: bool,
}

#[derive(Serialize)]
struct Told {
    #[serde(flatten)]
    device: Device,
    key: String,
    /// Whether the list has it.
    listed: bool,
    #[serde(flatten)]
    row: Row,
    remembers: bool,
    may_come_along: bool,
    stops_here: bool,
    asks: bool,
}

/// Answers `request`; an empty list for one that cannot be read.
pub fn call(request: &str) -> String {
    let told: Vec<Told> = serde_json::from_str::<Call>(request)
        .map(|call| {
            let takes = takes(call.pc);
            call.devices
                .into_iter()
                .map(|asked| {
                    let known = device(&asked.facts);
                    Told {
                        key: key(asked.facts.vid, asked.facts.pid),
                        listed: listed(known.way, asked.answers, asked.stand),
                        row: row(known.way, asked.answers, asked.stand, call.playing),
                        remembers: known.kind.remembers(),
                        may_come_along: known.kind.may_come_along(),
                        stops_here: known.kind.stops_here(),
                        asks: asked.stand == Stand::Here
                            && asks(known.way, asked.answers, call.ask, takes),
                        device: known,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    serde_json::to_string(&told).unwrap_or_else(|_| "[]".to_owned())
}
