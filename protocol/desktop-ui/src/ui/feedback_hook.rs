//! The one place the desktop interface reports what it did that a hand may feel or hear
//! (`nightjar_policy::ui_feedback_contract`): focus moves, confirm, back, toggle, launch. It keeps
//! the contract's rate `Limiter` and its hard gate, so nothing answers while a stream is on screen.
//!
//! Emitted [`Feedback`] items are queued per frame and drained by the desktop host (`ui_feedback.rs`)
//! to play UI sounds (when `ui_sounds` is enabled) and subtle controller micro-rumble,
//! or a touch of the iPhone's own motor while a finger works the launcher, outside streams.

use egui::{Context, Id};
use nightjar_policy::ui_feedback_contract::{Event, Feedback, Gate, Haptic, Limiter};

/// One frame of feedback fits inline, including when drained on every arrow key.
pub type Batch = smallvec::SmallVec<[Feedback; 16]>;

#[derive(Clone, Debug)]
struct Hook {
    limiter: Limiter,
    stream_active: bool,
    sounds_enabled: bool,
    last: Option<(Event, Feedback)>,
    pending: Batch,
}

impl Default for Hook {
    fn default() -> Self {
        Self {
            limiter: Limiter::default(),
            stream_active: false,
            sounds_enabled: true,
            last: None,
            pending: Batch::new(),
        }
    }
}

fn id() -> Id {
    Id::unique("nightjar-feedback-hook")
}

fn with<R>(ctx: &Context, f: impl FnOnce(&mut Hook) -> R) -> R {
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<Hook>(id())))
}

/// Whether a stream is on screen: while it is, every event answers with nothing and any pending
/// launcher feedback is dropped immediately.
pub fn set_stream_active(ctx: &Context, active: bool) {
    with(ctx, |hook| {
        hook.stream_active = active;
        if active {
            hook.pending.clear();
        }
    });
}

/// Syncs the user's Interface sounds preference (`Settings::ui_sounds`).
pub fn set_sounds_enabled(ctx: &Context, enabled: bool) {
    with(ctx, |hook| {
        hook.sounds_enabled = enabled;
        if !enabled {
            for item in &mut hook.pending {
                item.sound = None;
            }
            hook.pending.retain(|item| !item.is_none());
        }
    });
}

/// Reports `event` and returns what it answers with: [`Feedback::NONE`] while a stream is on
/// screen, or when the same event was felt too recently.
pub fn report(ctx: &Context, event: Event) -> Feedback {
    queue(ctx, event, true, true)
}

/// Reports what a finger did that has no sound of its own: a phone answers it with a touch, and
/// nothing else changes. Nothing with a controller, a mouse or keys.
pub fn report_touch(ctx: &Context, event: Event) {
    if super::safe_area::mobile_context(ctx).finger {
        queue(ctx, event, false, true);
    }
}

/// Reports the control pressed in this pass, unless that already reported more than a focus
/// move. Every control tells screen readers of its press, so this knows of a cover, a tab and a
/// menu's row alike. A text field answers with its keyboard. Call it once all is drawn.
pub fn report_taps(ctx: &Context) {
    use egui::{Role, output::OutputEvent};
    let answered = with(ctx, |hook| {
        let felt = |item: &Feedback| item.haptic.is_some_and(|haptic| haptic > Haptic::Tick);
        hook.pending.iter().any(felt)
    });
    if answered {
        return;
    }
    let pressed = ctx.output(|o| {
        o.events.iter().find_map(|event| match event {
            OutputEvent::Clicked(info) => match info.role {
                Role::TextInput => None,
                Role::Switch | Role::CheckBox => Some(Event::Toggle),
                _ => Some(Event::Confirm),
            },
            _ => None,
        })
    });
    if let Some(event) = pressed {
        // Cards and tabs may only announce their click to accessibility. Give
        // those the same sound as a button, preserving finger-only haptics.
        queue(
            ctx,
            event,
            true,
            super::safe_area::mobile_context(ctx).finger,
        );
    }
}

fn queue(ctx: &Context, event: Event, heard: bool, haptics: bool) -> Feedback {
    let now_ms = (ctx.input(|i| i.time).max(0.0) * 1000.0) as u64;
    with(ctx, |hook| {
        let gate = Gate {
            stream_active: hook.stream_active,
            haptics,
            sounds: heard && hook.sounds_enabled,
        };
        let feedback = hook.limiter.feedback(event, gate, now_ms);
        if !feedback.is_none() {
            hook.last = Some((event, feedback));
            if hook.pending.len() < hook.pending.inline_size() {
                hook.pending.push(feedback);
            }
        }
        feedback
    })
}

/// Drains every feedback item emitted since the last call. Always empty while a stream is active.
pub fn drain(ctx: &Context) -> Batch {
    with(ctx, |hook| {
        if hook.stream_active {
            hook.pending.clear();
            Batch::new()
        } else {
            std::mem::take(&mut hook.pending)
        }
    })
}

/// The last event that answered with something, and its answer.
pub fn last(ctx: &Context) -> Option<(Event, Feedback)> {
    with(ctx, |hook| hook.last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::ui_feedback_contract::Sound;

    fn at(ctx: &Context, seconds: f64) {
        let input = egui::RawInput {
            time: Some(seconds),
            ..Default::default()
        };
        ctx.run_ui(input, |_| {}).textures_delta.clear();
    }

    #[test]
    fn events_answer_by_the_contract_and_are_kept() {
        let ctx = Context::default();
        at(&ctx, 1.0);
        let confirm = report(&ctx, Event::Confirm);
        assert_eq!(confirm.haptic, Some(Haptic::Press));
        assert_eq!(confirm.sound, Some(Sound::Select));
        let back = report(&ctx, Event::Back);
        assert_eq!(back.haptic, Some(Haptic::Click));
        assert_eq!(back.sound, Some(Sound::Back));
        assert_eq!(last(&ctx).map(|(event, _)| event), Some(Event::Back));
        assert_eq!(drain(&ctx).as_slice(), &[confirm, back]);
        assert!(drain(&ctx).is_empty(), "drain clears pending queue");

        set_sounds_enabled(&ctx, false);
        let toggle = report(&ctx, Event::Toggle);
        assert_eq!(toggle.haptic, Some(Haptic::Click));
        assert_eq!(
            toggle.sound, None,
            "sounds off when user disables ui_sounds"
        );
    }

    #[test]
    fn a_burst_of_feedback_stays_bounded_and_inline() {
        let ctx = Context::default();
        for _ in 0..50 {
            report(&ctx, Event::Confirm);
        }
        let batch = drain(&ctx);
        assert_eq!(batch.len(), 16);
        assert!(!batch.spilled());
    }

    #[test]
    fn a_held_d_pad_ticks_no_faster_than_the_limit() {
        let ctx = Context::default();
        at(&ctx, 1.0);
        assert!(!report(&ctx, Event::FocusTick).is_none());
        assert!(report(&ctx, Event::FocusTick).is_none(), "the same instant");
        at(&ctx, 1.1);
        assert!(!report(&ctx, Event::FocusTick).is_none());
    }

    #[test]
    fn nothing_answers_while_a_stream_is_on_screen() {
        let ctx = Context::default();
        at(&ctx, 1.0);
        assert!(!report(&ctx, Event::Confirm).is_none());
        set_stream_active(&ctx, true);
        assert!(
            drain(&ctx).is_empty(),
            "entering stream clears queued feedback"
        );
        for event in Event::ALL {
            assert!(report(&ctx, event).is_none(), "{event:?}");
        }
        assert!(drain(&ctx).is_empty());
        set_stream_active(&ctx, false);
        assert!(!report(&ctx, Event::Confirm).is_none());
    }
}
