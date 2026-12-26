//! The player's choice for frame generation on a running stream: which search it asks for, a change
//! without a reconnect, and the pacings it rests with.

use nightjar_core::frame_gen::Method;

use super::platform::Platform;
use super::presenting::Presenting;
use super::{Off, platform};
use crate::config::FrameGeneration;
use crate::stream::present::PacingMode;
use crate::stream::render::refresh_period_us;
use crate::stream::{AppRole, Streaming};
use crate::strings::{tr, trf};

/// How the motion is to be found with `choice`; None for Off.
pub(in crate::stream) fn method(choice: FrameGeneration) -> Option<Method> {
    match choice {
        FrameGeneration::Off => None,
        FrameGeneration::Automatic => Some(Method::Automatic),
        FrameGeneration::Own => Some(Method::Own),
        FrameGeneration::Chip => Some(Method::Chip),
    }
}

/// What the stream menu says under the choice, and the step it offers there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Says {
    pub text: String,
    pub step: Option<Step>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Balanced pacing, which begins with a stream.
    SwitchPacing,
    /// A renderer that can do it is picked at a stream's start.
    Reconnect,
}

impl Streaming {
    /// Whether the display shows each picture as it is presented, with no pacing in charge.
    pub(super) fn frame_gen_follows(&self) -> bool {
        self.plan.vrr && self.vrr.display_vrr() && self.pacer.mode != PacingMode::Vsync
    }

    /// The lowest-delay pacing in charge, which frame generation is not used with.
    fn frame_gen_rests(&self) -> Option<&'static str> {
        let pacing = self.settings.frame_pacing;
        (!pacing.forces_vsync() && !self.frame_gen_follows()).then(|| pacing.label())
    }

    /// Makes what runs what is chosen. The searches are tried again for another choice.
    pub(super) fn frame_gen_follow_setting(&mut self) {
        let wanted =
            method(self.settings.frame_generation).filter(|_| self.facts.role == AppRole::Stream);
        let has = self.frame_gen.as_ref().map(|own| own.shared.method());
        if wanted != has && !self.busy(wanted.is_none()) {
            if let Some(own) = self.frame_gen.take() {
                eprintln!("nightjar: frame generation: {}", own.summary());
            }
            let refresh_us = refresh_period_us(self.active_refresh_hz());
            self.frame_gen = wanted
                .map(|method| Presenting::new(platform::Generator::default(), refresh_us, method));
            self.needs_redraw = true;
        }
        if self.frame_gen.is_none() {
            return;
        }
        let (rests, planes) = (self.frame_gen_rests(), self.kms_overlay_engaged());
        if let Some(own) = self.frame_gen.as_mut() {
            own.shared.rest(rests);
            // Chosen on a stream whose pictures go to the display without a renderer.
            if planes && own.wanted() {
                own.turn_off(Off::Renderer);
            }
        }
    }

    /// Another choice in the stream menu; the next pass of the loop takes it over.
    pub fn set_frame_generation(&mut self, choice: FrameGeneration) {
        self.settings.frame_generation = choice;
        self.needs_redraw = true;
    }

    /// What there is to say about it now; None while it is off.
    pub fn frame_generation_says(&self) -> Option<Says> {
        let shared = &self.frame_gen.as_ref()?.shared;
        let began_with = self.plan.settings.frame_generation.on();
        Some(match shared.state() {
            Err(Off::Pacing) => Says {
                text: trf(
                    "Frame generation is not used with {}. Balanced turns V-Sync on and shows the newest frame at each refresh.",
                    &[&tr(self.settings.frame_pacing.label())],
                ),
                step: Some(Step::SwitchPacing),
            },
            Err(off) => Says {
                text: off.notice(),
                step: ((off == Off::Renderer && !began_with) || shared.needs_reconnect())
                    .then_some(Step::Reconnect),
            },
            Ok(_) => Says {
                text: shared.search_shown(),
                step: shared.needs_reconnect().then_some(Step::Reconnect),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_but_off_asks_for_the_search_of_its_name() {
        for choice in FrameGeneration::ALL {
            let stored = serde_json::to_value(choice).unwrap();
            let method = method(choice);
            assert_eq!(method, Method::from_name(stored.as_str().unwrap()));
            assert_eq!(method.is_some(), choice.on());
        }
    }
}
