## en
- A decoder stuck restarting after a size or HDR change now reports the failure and lets you leave the stream. New HDR brightness information survives a pending decoder flush.
- A stalled audio output gets a chance to finish closing before the next connection opens it.
- Reconnecting keeps the previous picture until Vulkan presents a replacement, and a slow PyroWave submission no longer holds up the reconnect screen.
- Colour calibration changes show up even while the desktop is still.
- When two streams record latency, the export contains the last recording to finish.
- Automatic quality follows the frame rate the PC accepts and recognises a smaller picture after the PC caps a resize.
