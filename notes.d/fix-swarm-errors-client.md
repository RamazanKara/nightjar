## en
- A stream that ends because the connection was lost now says so, instead of a generic error with a code.
- Stopping a stream whose native ending is stuck no longer blocks later streams from starting.
- Repeated warnings during a stream no longer pop up again and again: the same message stays quiet for a while after it was shown.
- Waking a PC no longer reports progress at every retry; only when it finally fails.
- Small confirmations that the screen already shows (saved, copied, sent) no longer toast.

## desktop
- A failed microphone is now told once per stream instead of on every retry.
- What a stream's color settings came to is now told once per PC per setting instead of on every stream from it.
- A PC's launch warning now stays in the Control Center only, instead of also popping up as a toast.
- Minor failures in the launcher (a network test, quitting or waking a PC) now toast instead of opening a dialog.
- Clipboard, command and bitrate confirmations no longer toast when they succeed.
- HDR tone mapping stops measuring the picture's peak after repeated read failures instead of logging every frame, and uses the PC's static HDR peak.
- When no font on the system can draw the chosen language, a notice at startup now says so and what to install, instead of only boxes in the text.
- The Renderer setting now says it applies on next launch.
