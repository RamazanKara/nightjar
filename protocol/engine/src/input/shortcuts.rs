//! A single scheduled shortcut on the stream's existing input queue and pump timer.

use super::{
    InputError,
    event::modifier,
    queue::{InputTransport, Queue},
};
use nightjar_policy::shortcuts::{HOLD_MS, MacroStep, Shortcut, key_code, timed::Runner};
use std::time::{Duration, Instant};

fn modifier(code: u16) -> u8 {
    match code {
        0xA0 | 0xA1 => modifier::SHIFT,
        0xA2 | 0xA3 => modifier::CTRL,
        0xA4 | 0xA5 => modifier::ALT,
        0x5B | 0x5C => modifier::META,
        _ => 0,
    }
}

/// A chord pressed on the PC, its keys down until [`release`] lets go of them.
#[derive(Debug, PartialEq, Eq)]
pub struct Held {
    /// The keys this chord pressed, in their order.
    keys: Vec<u16>,
    /// The modifiers the user held on the keyboard as it was pressed.
    held_modifiers: u8,
}

/// Presses a chord's keys, modifiers first, leaving out keys the user holds; [`release`] lets go of
/// them once it has been held for [`HOLD_MS`](nightjar_policy::shortcuts::HOLD_MS).
pub fn press<'a, T: InputTransport>(
    keys: &[String],
    held: impl IntoIterator<Item = &'a u16>,
    queue: &mut Queue<T>,
) -> Result<Held, InputError> {
    let mut keys: Vec<_> = keys
        .iter()
        .map(|name| key_code(name).ok_or(InputError::Invalid))
        .collect::<Result<_, _>>()?;
    let mut held_modifiers = 0;
    for code in held {
        held_modifiers |= modifier(*code);
        keys.retain(|key| key != code);
    }
    keys.sort_by_key(|code| modifier(*code) == 0);
    if queue.is_holding() {
        return Err(InputError::Stopped);
    }
    // Reserve releases too, so a chord is never pressed without room to let go of it.
    if queue.len() + keys.len() * 2 > super::queue::MAX_QUEUED {
        return Err(InputError::QueueFull);
    }
    let mut pressed = Held {
        keys: Vec::new(),
        held_modifiers,
    };
    for key in keys {
        let modifiers = pressed
            .keys
            .iter()
            .fold(held_modifiers | modifier(key), |mask, code| {
                mask | modifier(*code)
            });
        queue.send_keyboard(0x8000 | key, true, modifiers, 0)?;
        pressed.keys.push(key);
    }
    Ok(pressed)
}

/// Lets go of a held chord's keys in reverse. A key not taken stays in `chord` for another try.
pub fn release<T: InputTransport>(
    chord: &mut Held,
    queue: &mut Queue<T>,
) -> Result<(), InputError> {
    while let Some((&key, rest)) = chord.keys.split_last() {
        let modifiers = rest
            .iter()
            .fold(chord.held_modifiers, |mask, code| mask | modifier(*code));
        queue.send_keyboard(0x8000 | key, false, modifiers, 0)?;
        chord.keys.pop();
    }
    Ok(())
}

pub struct Playback {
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

    pub fn deadline(&self) -> Instant {
        self.start + Duration::from_millis(self.runner.deadline().unwrap_or(0))
    }

    pub fn due_in(&self, now: Instant) -> Duration {
        self.deadline().saturating_duration_since(now)
    }

    pub fn finished(&self) -> bool {
        self.held.is_none() && self.runner.deadline().is_none()
    }

    fn release<T: InputTransport>(&mut self, queue: &mut Queue<T>) -> Result<(), InputError> {
        if let Some(held) = self.held.as_mut() {
            release(held, queue)?;
            self.held = None;
        }
        Ok(())
    }

    pub fn advance<'a, T: InputTransport>(
        &mut self,
        now: Instant,
        cancel: bool,
        physical: impl IntoIterator<Item = &'a u16> + Copy,
        queue: &mut Queue<T>,
    ) -> Result<(), InputError> {
        let elapsed = now.saturating_duration_since(self.start).as_millis() as u64;
        if cancel || self.runner.deadline().is_none() {
            self.runner.cancel(elapsed);
            return self.release(queue);
        }
        while let Some(edge) = self.runner.poll(elapsed) {
            // Keep the sub-millisecond part of a late wakeup too.
            self.start = now - Duration::from_millis(elapsed);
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
