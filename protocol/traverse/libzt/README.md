# Embedded ZeroTier

Rubylight and Nightjar use [ZeroTier Sockets](https://docs.zerotier.com/sockets/)
in process. Configure a managed 16-digit network ID, authorize the displayed
10-digit node ID with its controller and assign an IPv4 address. The provider
needs no controller credentials. Keep the node state private. In particular,
`identity.secret` grants access as this node. All joined ZeroTier
networks share a node ID. Approve it separately
on each network. Removing the last membership deletes the local identity.

One libzt node owns the process-wide lwIP stack. Each network uses its own
assigned IPv4 address and UDP socket bound to that network’s virtual interface.
A membership can opt in to its advertised IPv4 subnet routes. Assigned
subnets take precedence over routed ones, followed by the longest matching
non-default route on that network. No OS routes are installed. All memberships
must use the same roots. To supply custom roots,
place libzt's binary root set (1–4096 bytes) in a file named `planet` next
to the network's `profile.json` before startup. The SDK cannot reliably
map a managed IP to a peer ID, so path type stays unknown.

## Desktop build

Install Git, CMake and a C++ compiler (Visual Studio with the Windows SDK on
Windows). From the repository root, run

```sh
python3 client/protocol/traverse/libzt/build.py "$HOME/.cache/rubylight-zt"
```

Install the library and its adjacent notices file beside the executable.
For macOS application bundles, use `Contents/Frameworks` for the library.
The build emits `libzt.so`, `libzt-shared.dll` or `libzt.dylib`. For macOS
set `GOARCH=amd64` or `GOARCH=arm64` to select an architecture. On Windows,
`GOARCH=arm64` selects the Visual Studio ARM64 target. Both Windows targets
use C++17 to convert UTF-8 state paths for the wide Windows APIs. The MSVC
DLL returns signed 32-bit socket results to all Windows clients. The package
check verifies both socket errors before the service starts.

The build pins the SDK
and its Git submodules, adapts the toolchain flags and adds a locked query
for service shutdown. A stock binary lacks this query. The process keeps the
library loaded because libzt's TCP/IP thread survives a service restart.
To stage both providers together, use [build_networks.py](../build_networks.py)
with the same output argument and the [tsnet prerequisites](../tsnet/README.md).

## Android build

Use Go from [tsnet](../tsnet/README.md), Git, CMake and the NDK pinned in
`client/app/build.gradle`. Set `ANDROID_NDK_HOME` to that NDK. The staging
script builds both providers, strips them with the NDK's `llvm-strip` and
collects their notices, which record the hashes of the stripped libraries. The
unstripped copies for reading crash traces go to `debug-symbols/<ABI>`, which
Gradle does not package. For a single ABI

```sh
sdk="$HOME/.cache/nightjar-overlays"
python3 client/protocol/traverse/build_android.py "$sdk" --abi arm64-v8a
cd client
./gradlew :app:assembleDebug -PoverlaySdk="$sdk" -PabiFilters=arm64-v8a -PrustProfile=android-dev
```

Omit both ABI options for all four targets. Use a fresh staging directory
for each build. Gradle checks for each selected ABI's two libraries and their
notices before packaging. The components are optional and built separately
from the regular Rust and Gradle builds.

## Offline SDK check on Linux

This test needs no account. A fresh user and network namespace keeps the SDK
offline. Run from the repository root after building the Linux library.

```sh
export LIBZT_TEST_SDK="$HOME/.cache/rubylight-zt/libzt.so"
export LIBZT_TEST_STATE="$(mktemp -d "$HOME/.cache/zt-test.XXXXXX")"
trap 'rm -rf -- "$LIBZT_TEST_STATE"' EXIT
python3 tools/dev.py cargo --client -- test -p rubylight-traverse --lib overlay::zerotier
```

Use the test executable path printed on the `Running unittests` line in
`unshare -Urn /path/to/test-executable --ignored isolated_libzt`. It checks
persistence across restart, two concurrent joins, an ephemeral virtual UDP bind,
receive timeout, route filtering and cancelling a pending enrollment.

The Linux test in `offline_routes.cpp` uses the pinned SDK’s C++ test
interfaces to inject two synthetic controller configurations into lwIP.
It checks both default routes, assigned subnet precedence, longest prefix
selection and ARP for each bound socket’s own next hop. From the patched
SDK checkout with a CMake Makefiles build in `build`, run the following
with `TEST` set to the absolute path of `offline_routes.cpp`.

```sh
flags=build/CMakeFiles/zt-shared.dir/flags.make
c++ $(sed -n 's/^CXX_\(INCLUDES\|FLAGS\) = //p' "$flags") -UNDEBUG "$TEST" \
  -Lbuild/lib -Wl,-rpath,"$PWD/build/lib" -lzt -pthread -o build/routes
unshare -Urn timeout 40s build/routes
```

## Offline SDK check on Windows

Run on an isolated Windows runner with no external connectivity. Set
`LIBZT_TEST_SDK` to the absolute DLL path, `LIBZT_TEST_STATE` to a new empty
directory, and `LIBZT_TEST_PLANET` to a valid binary test planet whose only
root endpoint is on loopback. The SDK can use public roots if a planet is
malformed. The test disables TCP relay and port mapping.

```powershell
python tools/dev.py cargo --client -- test -p rubylight-traverse --lib --target x86_64-pc-windows-gnu -- --ignored --nocapture isolated_libzt
```

Use `aarch64-pc-windows-gnullvm` on ARM64. The test prints the ANSI code
page. Use a legacy code page such as 1252 to reproduce the original issue.
It checks both identity files under `René-東京`, the same ID after restart
and no sibling state after removal.

## Sources and notices

The pinned [libzt license](https://github.com/zerotier/libzt/blob/a707ea6ae0910efdc1125d04758c411e2e9ea4f9/LICENSE.txt)
and [ZeroTierOne license](https://github.com/zerotier/ZeroTierOne/blob/c53c6bd9c320ea839c525972d8afba448a58606e/LICENSE.txt)
credit ZeroTier, Inc. Their BSL 1.1 terms specify Apache 2.0 change dates of
2026-01-01 and 2025-01-01 respectively. Check new revisions separately before
upgrading. The generated notices record the source revisions, library hash,
dated changes and license texts. They include ConcurrentQueue, the embedded
LZ4 in `node/Packet.cpp`, lwIP and its platform port, libnatpmp, MiniUPnPc,
nlohmann/json and prometheus-cpp-lite. The Apache 2.0 text comes from the
vendored redis-plus-plus license. The SDK target excludes the controller.
The libzt tree pins the following submodules, recorded by `git submodule status`
in every package.

| Source | Commit |
| --- | --- |
| [ZeroTierOne](https://github.com/zerotier/ZeroTierOne) | `c53c6bd9c320ea839c525972d8afba448a58606e` |
| [lwIP](https://github.com/joseph-henry/lwip) | `32708c0a8b140efb545cc35101ee5fdeca6d6489` |
| [lwIP contrib](https://github.com/joseph-henry/lwip-contrib) | `4fd612c9c72dfcd1db6618bd59c1a17d9f5b55f8` |

From `client/protocol/traverse` on Linux, run
`python3 network_sources.py Network-SDK-Sources.tar.gz` with Go 1.27.5 and Git.
Distribute this archive, the notices and the matching application source
alongside the binaries. The [archive README](SOURCES.md) explains offline
rebuilds. The same [dated patch](rubylight.patch) applies to both build paths.
