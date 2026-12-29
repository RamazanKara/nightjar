//! Portable timed shortcuts. A late tick shifts the rest of the sequence to preserve each hold and wait.

use super::{ShortcutError, normalize_keys};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_STEPS: usize = 16;
pub const DEFAULT_HOLD_MS: u32 = 40;

fn default_hold() -> u32 {
    DEFAULT_HOLD_MS
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MacroStep {
    pub keys: Vec<String>,
    #[serde(default = "default_hold")]
    pub hold_ms: u32,
    #[serde(default)]
    pub delay_ms: u32,
}

impl MacroStep {
    pub fn from_chord(chord: &str, hold_ms: u32, delay_ms: u32) -> Result<Self, ShortcutError> {
        if chord.len() > super::MAX_CHORD {
            return Err(ShortcutError::ChordTooLong);
        }
        Ok(Self {
            keys: chord
                .split('+')
                .map(|key| key.trim().to_uppercase())
                .collect(),
            hold_ms,
            delay_ms,
        })
    }

    pub fn is_classic(&self) -> bool {
        u64::from(self.hold_ms) == super::HOLD_MS && self.delay_ms == 0
    }
}

pub fn validate(steps: &mut [MacroStep]) -> Result<(), ShortcutError> {
    if !(1..=MAX_STEPS).contains(&steps.len()) {
        return Err(ShortcutError::Timing);
    }
    let mut total = 0;
    for step in steps {
        if !(10..=5000).contains(&step.hold_ms) || step.delay_ms > 10_000 {
            return Err(ShortcutError::Timing);
        }
        total += step.hold_ms + step.delay_ms;
        if total > 30_000 {
            return Err(ShortcutError::Timing);
        }
        step.keys = normalize_keys(&step.keys)?;
    }
    Ok(())
}

/// A compact, non-key identity for existing device-local combo and wheel bindings. Includes every
/// normalized chord and duration so reusing an ID or changing a later step cannot redirect a combo.
pub fn binding(steps: &[MacroStep]) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(steps).expect("step JSON"))
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub at_ms: u64,
    pub step: usize,
    pub down: bool,
}

/// The held chord is exactly the current step between its down and up edges. The input adapter
/// records which keys it actually pressed (excluding physically held keys) for the matching up.
#[derive(Debug)]
pub struct Runner {
    steps: Vec<MacroStep>,
    step: usize,
    held: bool,
    due: u64,
}

impl Runner {
    pub fn new(mut steps: Vec<MacroStep>) -> Result<Self, ShortcutError> {
        validate(&mut steps)?;
        Ok(Self {
            steps,
            step: 0,
            held: false,
            due: 0,
        })
    }

    pub fn steps(&self) -> &[MacroStep] {
        &self.steps
    }

    pub fn deadline(&self) -> Option<u64> {
        (self.step < self.steps.len()).then_some(self.due)
    }

    pub fn poll(&mut self, elapsed_ms: u64) -> Option<Edge> {
        self.deadline().filter(|due| *due <= elapsed_ms)?;
        let at_ms = elapsed_ms;
        let step = self.step;
        self.held = !self.held;
        if self.held {
            self.due = at_ms.saturating_add(u64::from(self.steps[step].hold_ms));
        } else {
            self.due = at_ms.saturating_add(u64::from(self.steps[step].delay_ms));
            self.step += 1;
        }
        Some(Edge {
            at_ms,
            step,
            down: self.held,
        })
    }

    pub fn cancel(&mut self, elapsed_ms: u64) -> Option<Edge> {
        let step = std::mem::replace(&mut self.step, self.steps.len());
        std::mem::take(&mut self.held).then_some(Edge {
            at_ms: elapsed_ms,
            step,
            down: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::pad_shortcut::Combo;
    use crate::http::HostPlatform;
    use crate::radial_wheel::Place;
    use crate::shortcuts::{Shortcuts, pad::PadShortcuts};
    use crate::wheel_slots::{Seat, Slot, Wheel};

    fn sample() -> Vec<MacroStep> {
        vec![
            MacroStep::from_chord("C + VK_CONTROL", 40, 100).unwrap(),
            MacroStep::from_chord("Alt + Tab", 20, 0).unwrap(),
            MacroStep::from_chord("Ctrl + V", 50, 0).unwrap(),
        ]
    }

    #[test]
    fn exact_edges_preserve_holds_and_waits() {
        let mut run = Runner::new(sample()).unwrap();
        assert_eq!(run.steps()[0].keys, ["CTRL", "C"]);
        for (at_ms, step, down) in [
            (0, 0, true),
            (40, 0, false),
            (140, 1, true),
            (160, 1, false),
            (160, 2, true),
            (210, 2, false),
        ] {
            assert_eq!(run.deadline(), Some(at_ms));
            if at_ms > 0 {
                assert_eq!(run.poll(at_ms - 1), None);
            }
            assert_eq!(run.poll(at_ms), Some(Edge { at_ms, step, down }));
        }
        assert_eq!(run.deadline(), None);
        assert_eq!(run.poll(u64::MAX), None);
        assert_eq!(run.cancel(300), None);
    }

    #[test]
    fn stalls_preserve_every_remaining_hold_and_wait() {
        let mut run = Runner::new(sample()).unwrap();
        assert!(run.poll(0).unwrap().down);
        assert!(!run.poll(400).unwrap().down);
        assert_eq!(run.deadline(), Some(500));
        assert!(run.poll(900).unwrap().down);
        assert_eq!(run.poll(919), None);
        assert!(!run.poll(920).unwrap().down);
        assert!(run.poll(920).unwrap().down);
        assert_eq!(run.deadline(), Some(970));
    }

    #[test]
    fn cancel_during_hold_wait_and_retrigger() {
        for (when, held) in [(1, Some(0)), (100, None), (141, Some(1)), (161, Some(2))] {
            let mut run = Runner::new(sample()).unwrap();
            while let Some(at) = run.deadline().filter(|at| *at <= when) {
                run.poll(at).unwrap();
            }
            assert_eq!(
                run.cancel(when),
                held.map(|step| Edge {
                    at_ms: when,
                    step,
                    down: false
                })
            );
            assert_eq!(run.cancel(when), None);
            assert_eq!(run.poll(u64::MAX), None);
            let mut next = Runner::new(sample()).unwrap();
            assert_eq!(
                next.poll(0),
                Some(Edge {
                    at_ms: 0,
                    step: 0,
                    down: true
                })
            );
        }
    }

    #[test]
    fn bounds_reject_before_start_and_import_is_unambiguous() {
        let step = |hold, wait| MacroStep::from_chord("X", hold, wait).unwrap();
        for invalid in [
            vec![],
            vec![step(40, 0); 17],
            vec![step(9, 0)],
            vec![step(5001, 0)],
            vec![step(10, 10001)],
            vec![step(u32::MAX, u32::MAX)],
            vec![step(5000, 10000); 3],
            vec![MacroStep::from_chord("CTRL + CTRL_LEFT", 40, 0).unwrap()],
            vec![MacroStep::from_chord("UNKNOWN", 40, 0).unwrap()],
        ] {
            assert!(Runner::new(invalid).is_err());
        }
        assert!(Runner::new(vec![step(5000, 10000); 2]).is_ok());
        assert!(Runner::new(vec![step(10, 0); 16]).is_ok());
        for body in [
            r#""steps":[]"#,
            r#""steps":null"#,
            r#""keys":["X"],"steps":[{"keys":["A"]}]"#,
            r#""steps":[{"keys":["X"],"hold_ms":-1}]"#,
            r#""steps":[{"keys":["A"],"delay_ms":1.5}]"#,
        ] {
            assert!(
                Shortcuts::parse(&format!(r#"{{"data":[{{"id":"a","name":"A",{body}}}]}}"#))
                    .is_err()
            );
        }
    }

    #[test]
    fn saved_macros_round_trip_and_bind_the_whole_sequence() {
        let mut all = Shortcuts::default();
        all.save_steps(None, "Paste", sample(), "x").unwrap();
        let original = &all.data[0];
        let wire = all.encode();
        assert_eq!(Shortcuts::parse(&wire).unwrap(), all);
        assert!(!wire.contains(&original.keys[0]));
        let mut pads = PadShortcuts::default();
        assert!(pads.assign(original.into(), Some(Combo::X)));
        let place = Place::ALL[1];
        let mut wheel = Wheel::parse("");
        wheel
            .set(place, Slot::shortcut(&original.id, &original.keys).unwrap())
            .unwrap();
        assert_eq!(
            wheel.seat(place, &all.data, HostPlatform::Windows),
            Seat::Shortcut(original)
        );
        let mut changed = sample();
        changed[2].hold_ms += 1;
        all.save_steps(Some("x-1"), "Paste", changed, "x").unwrap();
        assert_eq!(pads.combo_of((&all.data[0]).into()), None);
        assert_eq!(
            wheel.seat(place, &all.data, HostPlatform::Windows),
            Seat::Empty
        );
    }
}
