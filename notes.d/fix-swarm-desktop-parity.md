## desktop
- Echo cancellation now says so with a notice where it cannot run (a chosen microphone device, and macOS), instead of silently recording without it.
- 7.1.4 audio on Windows now uses the picked output device instead of always the default output.
- The automatic update check now runs at most once every 12 hours, like Android's, instead of on every launch; **Check for updates now** still asks whenever chosen.
- Stream-ending errors now show large error codes in hex and name a failed video renderer or decoder.
- The command line warns on stderr about moonlight-qt flags Nightjar ignores (`--mouse-buttons-swap`, `--touchscreen-trackpad`, `--reverse-scroll-direction`, `--keep-awake`, `--game-optimization`).
- Linux packages now recommend the Noto fonts (including CJK) the interface needs for other scripts.
