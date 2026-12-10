## en
- Stream teardown no longer hangs when a GPU or decoder driver stalls: GL init/close, the renderer thread and the vsync thread now time out and log instead of blocking forever, and an abandoned decoder is never reused.
- A phone call during a stream now silences the stream's sound and mutes the microphone until the call ends, then restores both (a microphone you muted yourself stays muted).
- Picture-in-picture and split-screen now follow the same background-mute rule as app switching, and the second screen in dual-screen mode is only ever a built-in display, never an attached TV or monitor.
- Starting a stream when Android battery optimisation is still on now offers, once, the system screen to exempt Nightjar, and says plainly where a maker may also need autostart allowed.
- Full-chroma probing, the decoder benchmark and codec discovery are cheaper and more honest: probe results are kept for the session, only unmeasured codecs re-run, slower codecs are no longer dropped for streams outside the measured 1080p60 clip, and an external display plugged in mid-stream is used when it is the output you chose.
- If a stream falls back from Dolby Vision to its base layer, the status line says so; motion sensors now follow the stream's own display on foldables and second screens; and Microphone-only says why it ended in-app when its notifications are off.
