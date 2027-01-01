# Nightjar OpenXR Screen Layer (`nightjar-openxr`)

Standalone, opt-in Rust crate for presenting Nightjar's hardware-decoded Android `MediaCodec` video stream directly on an OpenXR compositor quad or cylinder layer (`XR_KHR_android_surface_swapchain` + `XR_KHR_composition_layer_cylinder`).

## Isolation from Default Builds
- Own Cargo workspace (`client/openxr/Cargo.toml`): not linked into `client/protocol/` or iOS/iPadOS/tvOS/macOS/Windows/Android default builds, and zero cost to default CI.
- Loads `libopenxr_loader.so` at runtime via `dlopen`/`dlsym` on Unix/Android so host tests and cross-checks need no vendor SDK headers.
- Android JNI exports are gated behind `--features android-jni` (plus `client/app/src/openxr/`, which is off in normal Gradle builds).

## Local Checks
```sh
cargo test --manifest-path client/openxr/Cargo.toml -j 4
cargo clippy --manifest-path client/openxr/Cargo.toml --all-targets --all-features -j 4 -- -D warnings
```
