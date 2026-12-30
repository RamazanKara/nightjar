//! A trial belongs to the running launcher. The guard goes to disk before drawing a saved look.

use super::*;

impl State {
    pub fn active(&self) -> &Choice {
        self.trial.as_ref().map_or(&self.saved, |t| &t.choice)
    }

    fn arm(&mut self, now_ms: u64) {
        self.guard = Guard::default();
        if !self.saved.id.is_empty() {
            self.guard.id.clone_from(&self.saved.id);
            self.guard.started_ms = Some(now_ms);
        }
    }

    fn use_choice(&mut self, choice: Choice, now_ms: u64) {
        self.saved = choice;
        self.trial = None;
        self.arm(now_ms);
    }

    fn disable(&mut self, reason: Reason, now_ms: u64) -> Notice {
        let name = std::mem::take(&mut self.saved.name);
        self.use_choice(Choice::default(), now_ms);
        Notice { reason, name }
    }

    /// The caller clears the pending marker on clean exit or at the end of the
    /// startup minute. Comparing monotonic timestamps across reboots is invalid.
    fn start(&mut self, now_ms: u64) -> Option<Notice> {
        self.trial = None;
        if self.saved.id.is_empty() {
            self.guard = Guard::default();
            return None;
        }
        let failed = self.guard.id == self.saved.id && self.guard.started_ms.is_some();
        if failed && self.guard.failures >= 1 {
            return Some(self.disable(Reason::Crashes, now_ms));
        }
        match self.saved.checked() {
            Ok(choice) => self.saved = choice,
            Err(reason) => return Some(self.disable(reason, now_ms)),
        }
        self.arm(now_ms);
        self.guard.failures = u8::from(failed);
        None
    }

    pub fn apply(&mut self, event: Event, now_ms: u64, screen_reader: bool) -> Option<Notice> {
        if !screen_reader
            && self
                .trial
                .as_ref()
                .is_some_and(|t| now_ms.saturating_sub(t.last_input_ms) >= TRIAL_MS)
        {
            self.trial = None;
        }
        let trial = matches!(event, Event::Try { .. });
        match event {
            Event::Start => return self.start(now_ms),
            Event::Try { choice } | Event::Use { choice } => {
                let choice = match choice.checked() {
                    Ok(choice) => choice,
                    Err(reason) => {
                        return Some(Notice {
                            reason,
                            name: choice.name,
                        });
                    }
                };
                if trial {
                    self.trial = Some(Trial {
                        choice,
                        last_input_ms: now_ms,
                    });
                } else {
                    self.use_choice(choice, now_ms);
                }
            }
            Event::Keep => {
                if let Some(t) = self.trial.take() {
                    self.use_choice(t.choice, now_ms);
                }
            }
            Event::Input => {
                if let Some(t) = &mut self.trial {
                    t.last_input_ms = now_ms;
                }
            }
            Event::Back => self.trial = None,
            Event::Own => self.use_choice(Choice::default(), now_ms),
            Event::Exit => {
                self.guard = Guard::default();
            }
            Event::Healthy => {
                if self
                    .guard
                    .started_ms
                    .is_some_and(|start| now_ms.saturating_sub(start) >= START_MS)
                {
                    self.guard = Guard::default();
                }
            }
            Event::Tick => {}
        }
        None
    }
}

impl Choice {
    fn checked(&self) -> Result<Self, Reason> {
        if self.id.is_empty() {
            return Ok(Self::default());
        }
        let plugin = bundled(&self.id)?;
        plugin.selection(&self.palette)
    }
}
