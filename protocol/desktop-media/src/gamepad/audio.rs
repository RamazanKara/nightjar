//! DualSense USB controller audio routing, microphone selection, and haptics PCM forwarding.

use sdl3_sys::everything::SDL_AudioDeviceID;

use super::Gamepads;

impl Gamepads {
    pub fn prepare_audio(&mut self, enabled: bool) {
        for pad in &mut self.pads {
            if let Some(audio) = pad.audio.take() {
                audio.reset(pad.handle);
            }
            pad.bt_audio = None;
        }
        // A new stream tries the Bluetooth audio that stopped in the last one again.
        self.bt_audio_failed.clear();
        if !enabled {
            return;
        }
        self.auto_audio();
    }

    /// Whether controller `id`'s Bluetooth audio stopped this stream, so it stays off until the
    /// controller reconnects.
    pub fn bt_audio_failed(&self, id: sdl3_sys::everything::SDL_JoystickID) -> bool {
        self.bt_audio_failed.contains(&id)
    }

    pub(super) fn open_bt_audio_with(
        &mut self,
        mut open: impl FnMut(
            *mut sdl3_sys::everything::SDL_Gamepad,
        ) -> Result<crate::dualsense_bt_audio::BtAudio, String>,
    ) {
        let Self {
            pads,
            bt_audio_failed,
            ..
        } = self;
        for pad in pads.iter_mut() {
            if pad.bt_audio.is_some()
                || bt_audio_failed.contains(&pad.id)
                || !pad.supports_bt_audio()
            {
                continue;
            }
            match open(pad.handle) {
                Ok(audio) => {
                    pad.bt_audio = Some(audio);
                    pad.announced = false;
                }
                Err(error) => {
                    eprintln!("nightjar: controller speaker over Bluetooth: {error}");
                    bt_audio_failed.push(pad.id);
                }
            }
        }
    }

    pub fn auto_audio(&mut self) {
        self.open_bt_audio_with(crate::dualsense_bt_audio::BtAudio::open);
        let outputs = crate::controller_audio::outputs();
        let pads: Vec<_> = self
            .pads
            .iter()
            .filter(|p| p.supports_audio())
            .map(|p| p.index)
            .collect();
        if let ([index], [(device, _)]) = (pads.as_slice(), outputs.as_slice()) {
            if self
                .pads
                .iter()
                .any(|p| p.index == *index && p.audio.is_none())
                && let Err(error) = self.set_audio(*index, Some(*device))
            {
                eprintln!("nightjar: controller audio: {error}");
            }
            let inputs = crate::controller_audio::inputs();
            if let [(input, _)] = inputs.as_slice()
                && let Some(audio) = self
                    .pads
                    .iter_mut()
                    .find(|p| p.index == *index)
                    .and_then(|p| p.audio.as_mut())
                && audio.input.is_none()
            {
                audio.set_input(Some(*input));
            }
        }
    }

    /// Drops the Bluetooth audio whose reports stopped (the link failed for a second) and marks
    /// those controllers for a new arrival without it, so the PC stops sending them PCM.
    /// Whether any stopped. [`Self::auto_audio`] leaves them off until they reconnect, so the
    /// next controller or audio device event does not start it again only to fail once more.
    pub fn reap_bt_audio(&mut self) -> bool {
        let mut reaped = false;
        for pad in self
            .pads
            .iter_mut()
            .filter(|p| p.bt_audio.as_ref().is_some_and(|bt| !bt.alive()))
        {
            pad.bt_audio = None;
            pad.announced = false;
            self.bt_audio_failed.push(pad.id);
            reaped = true;
        }
        reaped
    }

    pub fn set_audio(
        &mut self,
        index: u8,
        device: Option<SDL_AudioDeviceID>,
    ) -> Result<(), String> {
        if device.is_some_and(|device| {
            self.pads
                .iter()
                .any(|p| p.index != index && p.audio.as_ref().is_some_and(|a| a.device == device))
        }) {
            return Err("That output already belongs to another controller.".into());
        }
        let Some(pad) = self
            .pads
            .iter_mut()
            .find(|p| p.index == index && p.supports_audio())
        else {
            return Err("Connect a DualSense controller over USB.".into());
        };
        if device.is_some_and(|id| {
            !crate::controller_audio::outputs()
                .iter()
                .any(|(candidate, _)| *candidate == id)
        }) {
            return Err("The controller's four-channel output is unavailable.".into());
        }
        if let Some(audio) = pad.audio.take() {
            audio.reset(pad.handle);
        }
        pad.announced = false;
        if let Some(device) = device {
            let audio = crate::controller_audio::Audio::open(device, pad.handle)?;
            audio.send(pad.handle);
            pad.audio = Some(audio);
        }
        Ok(())
    }

    pub fn set_audio_input(
        &mut self,
        index: u8,
        device: Option<SDL_AudioDeviceID>,
    ) -> Result<(), String> {
        if device.is_some_and(|device| {
            self.pads.iter().any(|p| {
                p.index != index && p.audio.as_ref().is_some_and(|a| a.input == Some(device))
            })
        }) {
            return Err("That microphone already belongs to another controller.".into());
        }
        if device.is_some_and(|id| {
            !crate::controller_audio::inputs()
                .iter()
                .any(|(candidate, _)| *candidate == id)
        }) {
            return Err("The controller microphone is unavailable.".into());
        }
        if let Some(audio) = self
            .pads
            .iter_mut()
            .find(|p| p.index == index)
            .and_then(|p| p.audio.as_mut())
        {
            audio.set_input(device);
        }
        Ok(())
    }

    pub fn removed_audio_device(&mut self, device: SDL_AudioDeviceID) {
        for pad in &mut self.pads {
            if pad
                .audio
                .as_mut()
                .is_some_and(|audio| audio.removed(device))
            {
                if let Some(audio) = pad.audio.take() {
                    audio.reset(pad.handle);
                }
                pad.announced = false;
            }
        }
    }

    pub fn update_audio(&mut self) {
        for pad in &mut self.pads {
            if let Some(audio) = &mut pad.audio {
                audio.update(pad.handle);
            }
        }
    }

    /// Haptics or speaker audio for gamepad `pcm.controller`: the controller sent as it that plays it.
    pub fn pcm(&mut self, pcm: nightjar_core::control::haptics::Pcm, speaker: bool) {
        if !speaker && (self.rumble_feel.is_off() || self.feedback_suppressed.get()) {
            return;
        }
        let Some(pad) = self
            .pads
            .iter_mut()
            .find(|p| u16::from(p.sent_as) == pcm.controller && p.plays_pcm())
        else {
            return;
        };
        if let Some(audio) = &mut pad.audio {
            audio.offer(pcm, speaker);
            audio.update(pad.handle);
        } else if let Some(bt) = &pad.bt_audio {
            let was_active = bt.active();
            bt.offer(&pcm, speaker);
            if !was_active && bt.active() {
                // SAFETY: an open gamepad; zero any active SDL motor rumble once BT waveform haptics take over.
                unsafe { sdl3_sys::everything::SDL_RumbleGamepad(pad.handle, 0, 0, 0) };
            }
        }
    }

    pub fn audio_control(&mut self, payload: &[u8]) {
        if !crate::controller_audio::valid_control(payload) {
            return;
        }
        let index = u16::from_le_bytes([payload[2], payload[3]]);
        if let Some(pad) = self
            .pads
            .iter_mut()
            .find(|p| u16::from(p.sent_as) == index && p.audio.is_some())
            && let Some(audio) = &mut pad.audio
        {
            audio.control(payload, pad.handle);
        }
    }
}

#[cfg(test)]
mod tests;
