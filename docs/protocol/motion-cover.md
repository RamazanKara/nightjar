# Motion cover

[Nightjar docs](../index.md) › Protocol

When pictures are lost, a client that knows how the game's camera moved can keep its last whole picture moving until the next one arrives. The host measures one move per picture and sends it; the client already has everything else. The wire format is `rubylight_protocol::motion_cover` in `client/protocol/core`.

## Asking for it

1. The host lists `MotionCoverVersion` in `/serverinfo`: `1` or higher.
2. A client that wants it adds `rlMotionCover=1` to `/launch` or `/resume`.
3. The `DESCRIBE` of that stream then lists `0x5559` in `a=x-rl-control`. A launch that did not ask never sees the id.
4. Once the stream runs, the client sends a request on the encrypted control stream.

## Messages

All fields are little-endian, and both messages start with version (`1`) and kind. Bytes past the ones listed are ignored, so a later version can add to them.

### Request, client to host (4 bytes, reliable)

| Offset | Field | Meaning |
| --- | --- | --- |
| 0 | version u8 | `1` |
| 1 | kind u8 | `1` |
| 2 | flags u8 | bit 0: on. Without it, the host stops |
| 3 | reserved u8 | 0 |

### Moves, host to client (8 + 17 × count bytes, unreliable)

The host sends one with each video frame, just before the frame's packets.

| Offset | Field | Meaning |
| --- | --- | --- |
| 0 | version u8 | `1` |
| 1 | kind u8 | `2` |
| 2 | count u8 | steps that follow, at most 6 |
| 3 | skip u8 | how many frames before `frame` the first step leads to, at most 8 |
| 4 | frame u32 | the video frame the message goes out with |
| 8 | steps | newest first: the first leads to `frame - skip` from the frame before it, each further one to the frame before that |

A step is a kind u8 and eight i16:

| Kind | Meaning |
| --- | --- |
| 0 | not measured, or not yet. An unknown kind reads as this |
| 1 | the same picture, or a change no camera move explains |
| 2 | moved by the eight numbers |
| 3 | another scene: nothing of the picture before belongs in it |

The numbers are `a b c d e f g h` in units of 1/65536, with 1 taken off `a` and `e`. The point `x, y` of a picture, in fractions of its width and height from its centre (-0.5 to 0.5), lay in the picture before at

```text
[a x + b y + c, d x + e y + f] / (1 + g x + h y)
```

A client refuses a message with a move whose divisor falls below 0.25 inside the picture.

## Client behaviour (Nightjar)

- A picture is missing when it is later after its message than nine in ten of the last 32 were, by 2 ms and, to begin with, half a frame. Without a message nothing moves: a game that stops drawing is not a loss.
- The held picture is drawn through the moves from it to the frame that is due, one after the other. A step not yet known is taken as the mean of its neighbours, or as the last one for at most 50 ms.
- It goes no farther than 250 ms, a scene cut, or a third of the picture's size, and stays there until the next picture.
- A picture that arrives late is moved on to the frame that is due as well.
- With Frame Warp on, the input's shift is the one of the frame that is due, joined with the moves.

## Presentation

An armed redraw is independent of input prediction. Only live input needs a late sample. Cover alone leaves the Vulkan present-ahead schedule and the OpenGL ES presentation timestamp intact. The held frame keeps its color space and metadata. The shader changes sample coordinates, with linear-light attenuation at exposed PQ borders. See [renderer limits](../video-and-latency.md#smooth-over-lost-frames).

## Host requirements

- Send nothing to a client that did not ask, and measure nothing for it.
- Number the frames as the video packets do. A frame that repeats the picture before it is a step of kind 1.
- Leave out what does not move with the camera, such as the HUD, when measuring.
