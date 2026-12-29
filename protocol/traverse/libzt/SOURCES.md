# Rubylight and Nightjar network SDK sources

[RamazanKara's Rubylight](https://github.com/RamazanKara/Rubylight) (formerly
Butterpollo), GPL-3.0-only, 2026-12-28. Apollo and Artemis by ClassicOldSong
inspired the network profile workflow. This archive accompanies the matching
application source, the bundled libraries and their target-specific notices.

* Tailscale Inc. and contributors provide tsnet v1.106.8 under BSD-3-Clause.
  The GPL shim, Go module checksums and vendored packages are in `tsnet/`.
  The build omits log uploads, the web client and the event bus debug UI.
  Android builds also omit app connectors, debug endpoints, Taildrive, OAuth
  client secrets, Serve and Funnel.
* ZeroTier, Inc. and contributors provide libzt at
  `a707ea6ae0910efdc1125d04758c411e2e9ea4f9` and the ZeroTierOne core.
  Their BSL 1.1 terms specify Apache-2.0 change dates of 2026-01-01 and
  2025-01-01 respectively. The CMake inputs, upstream licenses, submodule
  URLs and commits are under `libzt/upstream/` (`.gitmodules` and `REVISIONS`).
  Rubylight's dated patch adds a locked shutdown query in `src/Controls.cpp`
  and adjusts Windows library selection and Android callbacks in `CMakeLists.txt`.
  On Windows it checks the socket ABI in `src/Sockets.cpp` and uses wide state
  paths in `src/NodeService.cpp` and the core's `osdep/OSUtils.cpp` and
  `osdep/OSUtils.hpp`. macOS uses the platform SDK's route header.

## Rebuild offline

Install Python 3, Git, Go 1.27.5, CMake and the platform compilers described
in [libzt/README.md](libzt/README.md) and [tsnet/README.md](tsnet/README.md).
From this extracted directory, set `NETWORK_SDK_OFFLINE=1` in the environment.
For example, on Linux run

```sh
export NETWORK_SDK_OFFLINE=1 GOPROXY=off
python3 build_networks.py ../sdk
```

For Android, set `ANDROID_NDK_HOME` and run
`python3 build_android.py ../sdk --abi arm64-v8a` or omit the ABI for all
targets. Both scripts patch a temporary copy and emit the libraries and
notices. Go reports vendored dependencies without module checksums in
binary metadata. See `tsnet/go.sum` for the upstream checksums.

For the 32-bit ARM webOS build, install Zig 0.15.2 and run
`python3 webos_networks.py ../sdk`. The 2026-12-28 TV build uses the Go DNS
resolver and glibc 2.24 with the ARM soft-float calling convention.

On macOS with Xcode, run
`python3 apple_networks.py ../sdk --sdk iphoneos --deploy 16.0` for iPhone
and iPad or use `--sdk appletvos --deploy 17.0` for Apple TV. The 2026-12-28
Apple build wraps the Go C archive and libzt in separate frameworks and
omits UPnP and NAT-PMP. The simulator SDKs are `iphonesimulator` and
`appletvsimulator`. Use `--arch x86_64` for an Intel simulator.
