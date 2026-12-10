## en
- Stopping a stream no longer hangs forever when the decoder or audio output is stuck; the stream is left behind with a clear log entry instead.
- If a crash happens in the native code, the log now says where and why before the app closes.

## desktop
- Starting a new stream right after closing one now waits for the old stream to finish ending instead of running both at once.
