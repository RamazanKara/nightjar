//! A single scheduled shortcut on the stream's existing input queue and pump timer.

use super::{Held, InputError, InputQueue, press, release};
use nightjar_policy::shortcuts::{HOLD_MS, MacroStep, Shortcut, timed::Runner};
use std::collections::HashSet;
use std::time::{Duration, Instant};

pub(crate) struct Playback {
    start: Instant,
    runner: Runner,
    held: Option<Held>,
}

impl Playback {
    pub fn new(shortcut: &Shortcut, start: Instant) -> Result<Self, InputError> {
        let steps = if shortcut.steps.is_empty() {
            vec![MacroStep {
                keys: shortcut.keys.clone(),
                hold_ms: HOLD_MS as u32,
                delay_ms: 0,
            }]
        } else {
            shortcut.steps.clone()
        };
        let runner = Runner::new(steps).map_err(|_| InputError::Invalid)?;
        Ok(Self {
            start,
            runner,
            held: None,
        })
    }

    pub fn due_in(&self, now: Instant) -> Duration {
        let due = Duration::from_millis(self.runner.deadline().unwrap_or(0));
        due.saturating_sub(now.saturating_duration_since(self.start))
    }

    pub fn finished(&self) -> bool {
        self.held.is_none() && self.runner.deadline().is_none()
    }

    fn release(&mut self, queue: &mut InputQueue) -> Result<(), InputError> {
        if let Some(held) = self.held.as_mut() {
            release(held, queue)?;
            self.held = None;
        }
        Ok(())
    }

    pub fn advance(
        &mut self,
        now: Instant,
        cancel: bool,
        physical: &HashSet<u16>,
        queue: &mut InputQueue,
    ) -> Result<(), InputError> {
        let elapsed = now.saturating_duration_since(self.start).as_millis() as u64;
        if cancel || self.runner.deadline().is_none() {
            self.runner.cancel(elapsed);
            return self.release(queue);
        }
        while let Some(edge) = self.runner.poll(elapsed) {
            let result = if edge.down {
                press(&self.runner.steps()[edge.step].keys, physical, queue)
                    .map(|held| self.held = Some(held))
            } else {
                self.release(queue)
            };
            if let Err(error) = result {
                // A failed up retains exactly the unsent keys for retry. Never press a later step.
                self.runner.cancel(elapsed);
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::input::InputEvent;
    use nightjar_policy::shortcuts::Shortcuts;

    #[test]
    fn focus_loss_menu_or_disconnect_releases_every_owned_key_and_never_resumes() {
        let saved = Shortcuts::parse(r#"{"data":[{"id":"a","name":"A","steps":[{"keys":["CTRL","ALT","TAB"],"delay_ms":20},{"keys":["V"]}]}]}"#).unwrap();
        let caps = nightjar_core::control::HostCapabilities {
            app_version: [7, 1, 0, -1],
            ..Default::default()
        };
        let start = Instant::now();
        for cancel_ms in [1, 45, 65] {
            let mut queue = InputQueue::new(&caps);
            let mut packets = vec![];
            queue.drain(start, false, &mut packets);
            packets.clear();
            let physical = HashSet::from([0xA2]);
            let mut playback = Playback::new(&saved.data[0], start).unwrap();
            let now = start + Duration::from_millis(cancel_ms);
            playback
                .advance(start, false, &physical, &mut queue)
                .unwrap();
            assert_eq!(playback.due_in(start), Duration::from_millis(40));
            playback.advance(now, false, &physical, &mut queue).unwrap();
            playback.advance(now, true, &physical, &mut queue).unwrap();
            playback
                .advance(
                    start + Duration::from_secs(10),
                    false,
                    &physical,
                    &mut queue,
                )
                .unwrap();
            assert!(playback.finished());
            queue.drain(now, false, &mut packets);
            let mut expected = vec![
                (0xA4, true, 6),
                (9, true, 6),
                (9, false, 6),
                (0xA4, false, 2),
            ];
            if cancel_ms >= 60 {
                expected.extend([(0x56, true, 2), (0x56, false, 2)]);
            }
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(key, down, modifiers)| {
                    InputEvent::Keyboard {
                        key_code: 0x8000 | key,
                        down,
                        modifiers,
                        flags: 0,
                    }
                    .encode(true)
                })
                .collect();
            assert_eq!(
                packets.iter().map(|p| p.data.clone()).collect::<Vec<_>>(),
                expected
            );
        }
    }
}
