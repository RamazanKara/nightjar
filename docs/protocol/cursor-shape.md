# Host cursor shapes

[Nightjar docs](../index.md) › [Engineering notes](../index.md#engineering-notes) · [Host feature support](../PARITY-MATRIX.md) · [Controls](../controls.md#touch-modes)

Status: version 3. Nightjar implements the client side, and Rubylight 3.0 the host side; version 2's larger image edge and original extent came later, and version 3's cursor state (for automatic mouse mode) later still. Any host can implement it; a client checks the advertisement, never the host name.

In Local cursor touch mode Nightjar draws the pointer on the phone, so it moves with no round trip to the PC. Without help from the host that pointer is always an arrow, and the PC's own cursor can still show in the video a frame or more behind it. This extension lets a host send its cursor image (arrow, I-beam, resize arrows, hand, a game's custom cursor) and whether it is visible, and leave the cursor out of the video while the client draws it.

Any host can implement it. Nothing here depends on a particular host; a client checks the fields and messages below, never the host's name.

## Overview

1. The host advertises the extension in its serverinfo reply and in the RTSP DESCRIBE answer of each stream.
2. When the user is in a mode that draws the pointer locally, the client sends a **request** (`0x5540`) on the encrypted control stream.
3. The host answers with **shape messages** (`0x5541`) whenever the cursor's image or visibility changes, and stops drawing the cursor into the captured video.
4. When the client leaves that mode it sends the request again with `enabled = 0`; the host goes back to capturing the cursor in the video and stops sending shapes.

The client keeps sending absolute mouse positions as it does today; this extension only changes how the pointer looks.

## Advertising support

**serverinfo** (`/serverinfo`, HTTP and HTTPS):

```xml
<CursorShapeVersion>3</CursorShapeVersion>
```

The highest version of this document the host speaks, as a decimal integer. A host that sends any version also speaks version 1. A missing field, `0` or anything that is not a decimal number from 1 to 65535 means no support. Nightjar shows **Cursor shapes** among the host's features when the field is present and keeps it with the PC's other stored capabilities. Version 1 accepts a request max edge of at most 96; a client sends 96 to such a host. Version 2 accepts up to 127 and may send version 2 `IMAGE`s that carry the original extent of a cursor the host had to shrink. Version 3 answers a request with `flags` bit 1 with [cursor state](#0x5542-version-2-cursor-state-host-to-client-20-bytes); Nightjar shows **Automatic mouse mode** among the host's features.

**Per stream** (RTSP DESCRIBE answer, the same attribute hosts already use for client-to-host control messages):

```text
a=x-rl-control:0x5540
```

`0x5540` may share the line with other ids. The serverinfo field says the host build supports the extension; the DESCRIBE entry says this stream can use it (the host may leave it out, for example when it cannot hide the cursor from capture on the current display). The client sends a request only when both are present.

**Positions alone.** A host that cannot leave its cursor out of the video may still say where it is. It lists `0x5542` without `0x5540`, and sends no `CursorShapeVersion`:

```text
a=x-rl-control:0x5542
```

The client may then send the version 2 request with `flags` bit 0. The host answers with `0x5542` version 1 only: the cursor stays in the video, no `0x5541` follows, and the client draws nothing. As a lost position would not show, the last one goes again, each time under the next `seq`, about 50 and 250 ms after the cursor came to rest. Bit 1 has no effect there, and a request without bit 0 is invalid. `enabled = 0` stops the positions.

## Messages

The host sends shapes and clipboard transfers on ENet channel 6 when the peer has opened it. They share that channel in send order and leave up to 1 KiB of the reliable window for the other channels. Pointer mode changes and controller feedback can go ahead on channel zero. Peers that opened fewer channels keep the original channel zero for all three. No message format changes.

Both messages travel on the encrypted control stream (`SS_ENC_CONTROL_V2`) as reliable ENet packets, so they arrive once and in order. All multi-byte fields are little-endian. A receiver drops a message that breaks any rule below, logs why, and draws its default pointer.

### `0x5540` request, client to host (4 bytes v1, or 5 bytes v2)

| Offset | Size | Field | Rule |
| --- | --- | --- | --- |
| 0 | u8 | version | 1 (4 bytes) or 2 (5 bytes with `flags`) |
| 1 | u8 | enabled | 1 = send shapes and leave the cursor out of the video; 0 = stop |
| 2 | u16 | max edge | Largest width or height the client accepts, 1–127. Nightjar sends 96 unless the host advertised `CursorShapeVersion` 2, and then 127. |
| 4 | u8 | flags (v2 only) | bit 0 = opt into `0x5542` cursor position sync (requires `0x5542` in `a=x-rl-control`); bit 1 = with bit 0, ask for cursor state (`0x5542` version 2) instead, from a `CursorShapeVersion` 3 host, which a version 2 host ignores; other bits 0 |

Every enable request starts a fresh session: both sides empty their shape cache, and the host sends the current shape (or `HIDE`) right away. Sending enable again therefore resynchronizes a client that lost track. A disable request ends the session; the host stops sending shapes and positions and draws the cursor into the video again. The host also ends the session when the stream ends.

### `0x5542` position, host to client (12 bytes, unreliable)

Sent only while a v2 enable request set `flags` bit 0 and the host advertised `0x5542` in `a=x-rl-control`.

| Offset | Size | Field | Rule |
| --- | --- | --- | --- |
| 0 | u8 | version | 1 |
| 1 | u8 | flags | bit 0 = cursor is currently visible |
| 2 | u16 | x_norm | Hotspot X normalized to `0..=65535` across the streamed picture width |
| 4 | u16 | y_norm | Hotspot Y normalized to `0..=65535` across the streamed picture height |
| 6 | u16 | reserved | 0 |
| 8 | u32 | seq | Monotonically increasing sequence number; clients drop out-of-order packets |

### `0x5542` version 2, cursor state, host to client (20 bytes)

Sent instead of version 1 to a request with `flags` bits 0 and 1, by a `CursorShapeVersion` 3 host. It carries what a client needs to switch between relative and absolute input on its own ([automatic mouse mode](../controls.md#mouse-modes)). Every message is the cursor's complete state, so the newest one (by `seq`) is all a client needs.

| Offset | Size | Field | Rule |
| --- | --- | --- | --- |
| 0 | u8 | version | 2 |
| 1 | u8 | flags | bit 0 `VISIBLE`: the OS shows a cursor on the streamed display; bit 1 `CLIPPED`: the OS confines the cursor and the clip fields are valid; bit 2 `COMPOSITED`: the cursor is in the video, because the host could not separate it from the picture; other bits 0 |
| 2 | u16 | x_norm | Hotspot X across the picture, as in version 1; while hidden, the last visible position |
| 4 | u16 | y_norm | Hotspot Y, likewise |
| 6 | u16 | reserved | 0 |
| 8 | u32 | seq | One counter for every `0x5542` of the stream, however it was sent |
| 12 | u16 | clip_left | With `CLIPPED`: the leftmost hotspot X the clip allows, normalized like `x_norm`; 0 otherwise |
| 14 | u16 | clip_top | The topmost hotspot Y, likewise |
| 16 | u16 | clip_right | The rightmost hotspot X, inclusive (a 1Ã—1 lock has `clip_left == clip_right`) |
| 18 | u16 | clip_bottom | The bottommost hotspot Y, inclusive |

- **Clip.** Windows' clip rect (`GetClipCursor`) when it is not the whole virtual screen, intersected with the streamed display and mapped like positions and absolute input, black bars included.
- **`COMPOSITED`.** The capture could not separate the pointer for this frame (on a virtual display whose hardware cursor is not active, or a cursor the hardware cursor cannot take). `VISIBLE` and the position then come from the OS. A client draws no cursor of its own while it is set, because the video shows the PC's.
- **Delivery.** A change of position alone goes unreliable and unsequenced, as version 1 does. A change of `VISIBLE`, `CLIPPED`, `COMPOSITED` or the clip goes twice with the same `seq`: unreliable, so that no shape image on the reliable channel holds it up, and reliable, so that it cannot be lost. The first state after an enable is sent both ways too. A state also goes again unreliable under the next `seq`, unchanged, when the PC holds its cursor against the client's mouse input: after that input, a newer frame shows a visible cursor that is not `COMPOSITED` where none of the client's latest absolute positions put it, or the input was relative. A cursor a game keeps putting back on one spot (re-centring) then still reaches the client as moves; an echo of the client's own position never goes again. A client applies a message only when its `seq` is newer than the last one it applied, and drops the other copy.
- **Rules.** A receiver drops a message shorter than 20 bytes, a version below 2, a version 2 with unknown flag bits or a non-zero reserved field, and a clip whose left lies past its right or top past its bottom. Clip fields are ignored without `CLIPPED`. A later version is read for these fields and the rest is ignored.

### `0x5541` shape, host to client (8 bytes, or 20 or 24 + pixels for `IMAGE`)

Header:

| Offset | Size | Field | Rule |
| --- | --- | --- | --- |
| 0 | u8 | version | 1; 2 only for an `IMAGE` that carries its original extent |
| 1 | u8 | kind | 0 `HIDE`, 1 `DEFAULT`, 2 `SHOW`, 3 `IMAGE` |
| 2 | u16 | reserved | 0 |
| 4 | u32 | id | Cache id. 0 for `HIDE` and `DEFAULT`; non-zero for `SHOW` and `IMAGE`. |

Kinds:

- `HIDE` (8 bytes): the host cursor is hidden, for example while a game captures the mouse. The client draws no pointer until the next `DEFAULT`, `SHOW` or `IMAGE`.
- `DEFAULT` (8 bytes): show the client's own default pointer. A host sends it for a cursor it cannot convert.
- `SHOW` (8 bytes): show the image cached under `id`.
- `IMAGE` (20 or 24 bytes + pixels): define `id` with this image and show it.

`IMAGE` continues after the header:

| Offset | Size | Field | Rule |
| --- | --- | --- | --- |
| 8 | u16 | width | 1 to max edge (at most 127) |
| 10 | u16 | height | 1 to max edge (at most 127) |
| 12 | u16 | hotspot x | Less than width |
| 14 | u16 | hotspot y | Less than height |
| 16 | u8 | format | 1 = RGBA8888 |
| 17 | u8 | reserved | 0 |
| 18 | u16 | scale | The host display's scale in percent, 100–400 (100 = 96 DPI) |
| 20 | u16 | original width | Version 2 only: the host's full width before it shrank the image, or 0; at least `width`, at most 1024 |
| 22 | u16 | original height | Version 2 only: the host's full height before it shrank the image, or 0; at least `height`, at most 1024 |
| 20 or 24 | width × height × 4 | pixels | Rows top to bottom, no padding; per pixel R, G, B, A in sRGB with straight (not premultiplied) alpha |

A version 1 message is 20 + width × height × 4 bytes; version 2 is 24 + width × height × 4, so the largest is 64,540 bytes: 127 is the largest square that fits one encrypted control message. A host shrinks an image larger than the client's max edge, keeping its aspect and adjusting `scale` with it. Only a host whose client asked for more than 96 may send version 2; such a client restores the original extent and draws the pointer at the size the host drew it. A version 1 client rejects version 2, so a host never sends it to one. If a host cannot send a shape, it sends `DEFAULT`. Hosts convert monochrome and XOR cursors (such as the classic Windows I-beam) to RGBA, for example black with a white outline around the whole glyph, or send `DEFAULT`. Animated cursors send one `IMAGE` or `SHOW` per frame change and should reuse ids for repeating frames.

**Size on screen.** `scale` is the host display's scale for the image as sent: a host that shrinks a cursor to the max edge scales it down and adjusts `scale` with it. Clients that draw the pointer as a device pointer of their own (Nightjar's Android Local cursor mode) draw one host pixel at 100% scale as one density-independent pixel (dp), so the same cursor looks the same size whether the host display runs at 100% or 200%. `scale` stops at 100 even where shrinking would lower it further. For a version 2 image with `scale` 100 they draw the original extent at the host display's scale, which the last image that was not shrunk or has a higher `scale` told (`scale` × original / sent size). Before the first of those they draw it as sent, and correct it at the next `SHOW`. Clients that draw the image over the video (Nightjar desktop with Local cursor) draw it at `image × (displayed picture size / stream size)`, restoring a version 2 image's original extent first, so the pointer keeps the size the host drew it relative to the picture; neither display's scale changes it. A host should send the cursor at its display's own scale and set `scale` to match.

## Caching

Defining an id with `IMAGE` and showing it with `SHOW` both make it the most recently used. The client keeps at least the 32 most recently used ids; the host tracks the same order over the messages it sent in this session and sends `IMAGE` again for any id that has dropped out of the last 32. An id that is redefined replaces its old image. A `SHOW` for an id the client does not have (for example after it rejected that image) shows the default pointer and is logged.

Ids are opaque to the client. A host may derive them from a hash of the image or from the operating system's cursor handle, as long as one id never names two different images within a session.

## Client behavior (Nightjar)

- Requests shapes only when the host advertises both the serverinfo field and `0x5540` for the stream, and only while it draws the pointer: on Android in Local cursor touch mode or Automatic mouse mode with a mouse, on the desktop with the Debug setting **Local cursor** on (the default) in Desktop pointer mode (the pointer), Captured mode (a sprite at the `0x5542` position) and Automatic mouse mode. It sends a max edge of 96, or 127 when the host advertised `CursorShapeVersion` 2, and `enabled = 0` when the user leaves that mode.
- In Automatic mouse mode it asks for cursor state (`flags` bits 0 and 1) once for the whole stream and keeps it while it switches between relative and absolute input. It tells the host's own cursor moves from the echo of the absolute positions it sent itself by keeping those positions until the host reports them back, so the host reports every move and needs no knowledge of the client's input.
- Accepts `0x5541` only between its own enable and disable requests; anything else is dropped in the native layer.
- Checks size bounds on the control stream's receive thread and does everything else on a background thread: full validation, conversion, scaling and caching by id. Video, audio and input paths are not touched.
- On a message it cannot use, logs the reason, draws its own arrow and tells the user once per session that the PC's cursor shape could not be drawn.
- From a host with [positions alone](#advertising-support) only Nightjar on Apple TV asks for them: with the Siri Remote as the mouse, a click on the text field that already has the focus opens the keyboard.
- Without host support, nothing changes: the pointer stays Nightjar's arrow and the PC's cursor stays in the video.

## Host requirements

- Leave the cursor out of the captured video for the whole session (between enable and disable), and put it back afterwards.
- Send the current state right after an enable request, then only on changes. Coalesce rapid changes; a cursor rarely needs more than 60 messages per second.
- Never send `0x5541` to a client that has not enabled the session, and never send an image larger than the client's max edge. Send version 2 `IMAGE`s only to a client whose request asked for more than 96; a version 1 client rejects them.
- Send `0x5542` version 2 only to a client whose request set `flags` bit 1, and never delay or debounce it: a client switches its input on it. Report every move of the cursor, the client's own included, and report a visible, separated cursor again where the PC holds it against the client's input, even where it did not move; a cursor that is in the video because it could not be separated is `COMPOSITED`, never hidden.
