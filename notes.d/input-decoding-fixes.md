## en
- A mouse's Back side button no longer opens the stream menu: it is a host mouse button again, whether or not mouse navigation buttons are enabled (#343).
- Holding a digital ZL/ZR no longer drops for a frame or two whenever a stick moves, as it did on button-trigger pads since 6.4. Thanks to **sparky3387** (@sparky3387, #262).
- The GameSir G8+ MFi over USB no longer disconnects and reconnects several times a second in Controller test and at stream start (#326).
- Vulkan Balanced pacing no longer discards a frame when the stream rate matches the display, which showed as judder about once a second on mirrored external displays (#334).
- A trackpad finger lifting no longer flings the cursor: touchpad releases now carry the finger's last position instead of the release event's (#298).
- On Linux with `--kms`, ending a stream no longer aborts Nightjar on AMD systems, and an unchanged stream menu is not repainted in software every frame (#260, #261).
- The Decky plugin loads under Decky's own Python again and launches Nightjar so it actually appears in Game Mode (#340).
- On macOS, 10-bit SDR and HLG pictures are no longer shown with the PQ transfer, and the Steam Controller's Input Monitoring notice no longer repeats after the first prompt (#337, #336 follow-ups).
