//! Contact ownership, repeats, timed chords and releases. No wall clock or UI dependency.

use super::{Binding, Button, Press};
use crate::shortcuts::{HOLD_MS, key_code, normalize_keys, timed::Runner};
use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Input {
    Key(u16),
    Mouse(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Change(Input, bool),
    Scroll(i8),
}

#[derive(Debug)]
struct Active {
    id: String,
    contact: Option<u64>,
    press: Press,
    binding: Binding,
    held: Vec<Input>,
    release: Option<u64>,
    again: Option<u64>,
    sequence: Option<(u64, Runner)>,
}

impl Active {
    fn start(&mut self, now: u64, output: &mut Output) {
        self.again = None;
        match &self.binding {
            Binding::Keys(keys) => self.held = chord(keys),
            Binding::Mouse(button) => self.held = vec![Input::Mouse(*button)],
            Binding::Scroll(amount) => output.pending.push_back(Edge::Scroll(*amount)),
            Binding::Saved(s) if s.steps.is_empty() => self.held = chord(&s.keys),
            Binding::Saved(s) => {
                if let Ok(runner) = Runner::new(s.steps.clone()) {
                    self.sequence = Some((now, runner));
                    self.advance(now, output);
                }
                return;
            }
            Binding::Group { .. } => return,
        }
        output.down(&self.held);
        if matches!(self.press, Press::Tap | Press::Repeat) {
            self.release = Some(now.saturating_add(HOLD_MS));
        }
    }

    fn advance(&mut self, now: u64, output: &mut Output) {
        if let Some((start, runner)) = &mut self.sequence {
            while let Some(edge) = runner.poll(now.saturating_sub(*start)) {
                if edge.down {
                    self.held = chord(&runner.steps()[edge.step].keys);
                    output.down(&self.held);
                } else {
                    output.up(&mut self.held);
                }
            }
            if runner.deadline().is_none() {
                self.sequence = None;
                if self.press != Press::Tap {
                    self.again = Some(now.saturating_add(120));
                }
            }
        }
        if self.release.is_some_and(|due| now >= due) {
            self.release = None;
            output.up(&mut self.held);
        }
        if self.again.is_some_and(|due| now >= due) {
            self.start(now, output);
            if self.sequence.is_none() {
                self.again = Some(now.saturating_add(130));
            }
        }
    }

    fn finished(&self) -> bool {
        self.contact.is_none()
            && self.sequence.is_none()
            && self.again.is_none()
            && self.release.is_none()
            && self.held.is_empty()
    }
}

fn chord(keys: &[String]) -> Vec<Input> {
    normalize_keys(keys)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| key_code(s))
        .map(Input::Key)
        .collect()
}

#[derive(Debug, Default)]
struct Output {
    owners: BTreeMap<Input, usize>,
    pending: VecDeque<Edge>,
}

impl Output {
    fn down(&mut self, inputs: &[Input]) {
        for &input in inputs {
            let count = self.owners.entry(input).or_default();
            if *count == 0 {
                self.pending.push_back(Edge::Change(input, true));
            }
            *count += 1;
        }
    }

    fn up(&mut self, inputs: &mut Vec<Input>) {
        for input in inputs.drain(..).rev() {
            if let Some(count) = self.owners.get_mut(&input) {
                *count -= 1;
                if *count == 0 {
                    self.owners.remove(&input);
                    self.pending.push_back(Edge::Change(input, false));
                }
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Engine {
    active: Vec<Active>,
    output: Output,
    /// Edges accepted by the transport. Cancel can discard unsent presses and
    /// repeated scrolls without losing releases for a partially delivered chord.
    delivered: Vec<Input>,
}

impl Engine {
    pub fn down(&mut self, contact: u64, button: &Button, now: u64) {
        if matches!(button.binding, Binding::Group { .. })
            || self.output.pending.len() >= 128
            || !button.valid()
            || self.active.iter().any(|a| a.contact == Some(contact))
        {
            return;
        }
        if let Some(i) = self.active.iter().position(|a| a.id == button.id) {
            let old = &self.active[i];
            if old.contact.is_some() && old.press != Press::Hold {
                return;
            }
            if old.press == Press::Toggle || old.contact.is_none() {
                self.stop(i);
                if button.press == Press::Toggle {
                    return;
                }
            }
        }
        let mut a = Active {
            id: button.id.clone(),
            contact: Some(contact),
            press: button.press,
            binding: button.binding.clone(),
            held: vec![],
            release: None,
            again: None,
            sequence: None,
        };
        a.start(now, &mut self.output);
        if a.sequence.is_none()
            && (a.press == Press::Repeat
                || matches!(a.binding, Binding::Scroll(_)) && a.press != Press::Tap)
        {
            a.again = Some(now.saturating_add(380));
        }
        self.active.push(a);
    }

    pub fn up(&mut self, contact: u64) {
        if let Some(i) = self.active.iter().position(|a| a.contact == Some(contact)) {
            let a = &mut self.active[i];
            a.contact = None;
            if a.press == Press::Repeat {
                a.again = None;
                a.press = Press::Tap;
            }
            if a.press == Press::Hold || a.finished() {
                self.stop(i);
            }
        }
    }

    fn stop(&mut self, index: usize) {
        let mut entry = self.active.remove(index);
        self.output.up(&mut entry.held);
    }

    pub fn tick(&mut self, now: u64) {
        // Do not fill the queue with stale repeats while the transport is backed up.
        if self.output.pending.len() >= 128 {
            return;
        }
        for a in &mut self.active {
            a.advance(now, &mut self.output);
        }
        self.active.retain(|a| !a.finished());
    }

    pub fn reset(&mut self) {
        self.active.clear();
        self.output.owners.clear();
        self.output.pending.clear();
        self.output
            .pending
            .extend(self.delivered.iter().rev().map(|&i| Edge::Change(i, false)));
    }

    pub fn has_pending(&self) -> bool {
        !self.output.pending.is_empty()
    }

    pub fn holding(&self) -> bool {
        self.active.iter().any(|a| a.contact.is_some())
    }

    pub(super) fn playing_tap(&self) -> bool {
        self.active
            .iter()
            .any(|a| a.press == Press::Tap && (a.sequence.is_some() || a.release.is_some()))
    }

    pub(super) fn count(&self) -> usize {
        self.active.len()
    }

    pub fn pressed(&self, id: &str) -> bool {
        self.active.iter().any(|a| a.id == id)
    }

    /// Retain the first failed edge, particularly a release, until the transport accepts it.
    pub fn flush(&mut self, mut send: impl FnMut(Edge) -> bool) {
        while let Some(&edge) = self.output.pending.front() {
            if !send(edge) {
                break;
            }
            match edge {
                Edge::Change(input, true) => self.delivered.push(input),
                Edge::Change(input, false) => self.delivered.retain(|i| *i != input),
                Edge::Scroll(_) => {}
            }
            self.output.pending.pop_front();
        }
    }
}
