## desktop
- Apple TV now matches negotiated stream dimensions and fractional frame rates (such as 23.976, 50, and 59.94 Hz) for both SDR and HDR10 streams independently via `AVDisplayCriteria`, avoiding duplicate HDMI mode switches and restoring the TV mode cleanly on stream exit.
- iPhone and iPad streams now recover microphone capture and audio sessions reliably across route switches, interruptions, and media-services resets, refresh video safe-area placement on 180° rotations without a resize, and guard background transfer tasks per task ID.
- macOS raw mouse motion now updates physical-input preemption accounting directly and cleans up `GCMouse` observers and swipe-tap teardown safely.
