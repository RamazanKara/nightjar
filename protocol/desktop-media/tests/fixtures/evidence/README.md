# Decoder loss fixtures

All images come from generated test patterns. `generate.py` checks the nine MP4s against
`checksums.json` with FFmpeg software decoding, one thread and tight NV12. It stops on a decode
error. The Rust test `evidence_clip_checksums_match_software_decode` also compares each repaired
picture with the full recording by source frame number. The aggregate checksum sorts pictures
to allow for presentation order in clips containing B pictures.

## Closed GOPs

These 256×144, 60 fps clips contain 60 pictures with IDRs at indices 0, 20 and 40.

- `h264-x264`, `hevc-x265` and `h264-slices` use the host's software encoder libraries with
  FFmpeg's testsrc2 input. The slices variant has four slices per picture.
- `h264-amf` and `hevc-amf` use FFmpeg's AMF encoders on an RX 7900 XT. They exercise stock
  AMF headers. The host recordings below exercise Rubylight's header changes.

`generate.py --write` rebuilds the software clips. Add `--amf` on an AMF machine to rebuild
the stock hardware clips. Encoder versions and driver versions can change the bytes.

Both GPU tests simulate the receiver holding frames until the next surviving IDR. They check
a clean stream, one lost P, bursts of five and thirty, two three-frame bursts starting 100 ms
apart, the frame before an IDR, an IDR, the first picture, and a lost recovery IDR. They compare
every surviving frame with the full software decode. They do not measure transport feedback.

## Rubylight host recordings

The RX 7900 XT encoded the scrolling pattern in
`rust/windows/graphics/src/amf/ltr_native_tests.rs` on 28 December 2026. The capture used a
scratch copy of `native_ltr_recovery_after_lost_frames` with these parameters:

- 256×144, 120 fps, 750 kbps, 64 frames, first loss index 5, gap 4.
- H.264 and HEVC, forced LTR repair. Invalidate wire frames 6–9 before index 9 and 18–21
  before index 21. Skip zero-based indices 5–8 and 17–20 when writing the wire stream.
- Save AMF's unrewritten bytes as `*-host-full` and the host's rewritten bytes as
  `*-host-wire`. Remux each at 120 fps with FFmpeg `-c copy -movflags +faststart` and
  `-tag:v hvc1` for HEVC. The 56 decoded wire pictures must equal the corresponding 64-frame
  reference pictures. H.264 repair here is a decoder stress test. Normal H.264 transport
  waits for an IDR.

The checked-in Quick Sync bitstream in media-policy has each slice cut after the header.
It can test reference selection but cannot supply a pixel reference. No full QSV or NVENC
recording was available for these tests.

## Running

From the repository root, use the hardware-specific filter on a machine with that decoder.
Check that the test count is nonzero.

```sh
python3 tools/dev.py cargo --client -- test --locked -p nightjar-desktop-media --lib evidence_clip_checksums_match_software_decode
python3 tools/dev.py cargo --client -- test --locked -p nightjar-desktop-media --lib -- --ignored --nocapture --test-threads=1 vaapi_loss_patterns vaapi_built_in vaapi_damaged vaapi_fallback_keeps
python3 tools/dev.py cargo --client -- test --locked -p nightjar-desktop-media --lib -- --ignored --nocapture --test-threads=1 d3d12_loss_patterns built_in_check_clips_pass_on_adapter_zero
```
