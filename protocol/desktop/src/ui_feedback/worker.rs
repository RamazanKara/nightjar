//! Desktop audio belongs to one worker. A slow device open must not stall the launcher.
//! Stop and join before a stream takes the device or SDL shuts down.

use super::{Feedback, Sound, UiFeedbackPlayer, pulse_connected_gamepads};
use nightjar_policy::plugin::Sounds;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct Cue {
    bank: Sounds,
    sound: Sound,
    asked: Instant,
}

struct Worker {
    send: SyncSender<Cue>,
    thread: JoinHandle<usize>,
}

#[derive(Default)]
pub(crate) struct LauncherFeedback {
    worker: Option<Worker>,
    focus_turn: usize,
}

impl Drop for LauncherFeedback {
    fn drop(&mut self) {
        self.suspend_for_stream();
    }
}

impl LauncherFeedback {
    pub(crate) fn suspend_for_stream(&mut self) {
        if let Some(Worker { send, thread }) = self.worker.take() {
            drop(send);
            if let Ok(turn) = thread.join() {
                self.focus_turn = turn;
            }
        }
    }

    pub(crate) fn resume_after_stream(&mut self) {
        // A new worker has no device-open cooldown.
        self.suspend_for_stream();
    }

    pub(crate) fn play_batch(
        &mut self,
        items: &[Feedback],
        stream_active: bool,
        sounds_enabled: bool,
        gamepad_rumble_allowed: bool,
    ) {
        if stream_active || !sounds_enabled {
            self.suspend_for_stream();
        }
        if stream_active {
            return;
        }
        if sounds_enabled && let Some(sound) = items.iter().rev().find_map(|f| f.sound) {
            let cue = Cue {
                bank: crate::theme::sound_set(),
                sound,
                asked: Instant::now(),
            };
            if let Some(worker) = &self.worker {
                let _ = worker.send.try_send(cue);
            } else {
                // Carry the first press into the worker itself. No polling or second
                // frame is needed to play it once the device has opened.
                let (send, receive) = sync_channel::<Cue>(super::VOICES);
                let turn = self.focus_turn;
                let thread =
                    thread::Builder::new()
                        .name("interface-audio".into())
                        .spawn(move || {
                            let mut player = UiFeedbackPlayer::new();
                            player.focus_turn = turn;
                            player.play_sound(cue.sound, cue.bank);
                            while let Ok(next) = receive.recv() {
                                // Never replay a row of focus moves after a slow open.
                                if next.sound != Sound::Tick
                                    || next.asked.elapsed() < Duration::from_millis(45)
                                {
                                    player.play_sound(next.sound, next.bank);
                                }
                            }
                            player.focus_turn
                        });
                if let Ok(thread) = thread {
                    self.worker = Some(Worker { send, thread });
                }
            }
        }
        if gamepad_rumble_allowed && let Some(haptic) = items.iter().filter_map(|f| f.haptic).max()
        {
            pulse_connected_gamepads(haptic);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_feedback::tests::{batch, with_dummy_audio};

    #[test]
    fn opening_and_first_press_run_on_a_worker_after_each_restore() {
        with_dummy_audio(|| {
            let mut launcher = LauncherFeedback::default();
            for turn in 1..=2 {
                launcher.play_batch(&batch(Sound::Tick), false, true, false);
                let worker = launcher.worker.as_ref().unwrap();
                assert_ne!(worker.thread.thread().id(), thread::current().id());
                crate::ui_feedback::window_visibility(&mut launcher, false);
                assert!(launcher.worker.is_none());
                assert_eq!(launcher.focus_turn, turn);
            }
        });
    }
}
