# Embedded Tailscale

The GPL-3.0-only shim links the official [Tailscale tsnet](https://github.com/tailscale/tailscale/tree/v1.106.8/tsnet)
module at v1.106.8 (Tailscale Inc & contributors, BSD-3-Clause). Rubylight
and Nightjar load it in process. There is no system VPN, system route change,
installed daemon, or need for elevated privileges.

Each profile supplies a separate private, persistent tsnet state directory.
That directory contains device credentials. Keep it out of backups, logs,
diagnostics and source control. The default control server is Tailscale's.
A custom HTTPS coordination server also controls the sign-in link. Trust it
before using it. Sign-in URLs go to the local UI. Startup rejects inherited
Tailscale authentication variables and builds with log uploads enabled.
The node waits for sign-in and any device approval before binding its tailnet
IPv4 address. The host chooses the tunnel port and clients request port zero.
The host also exposes its GameStream ports to the tailnet: HTTP and HTTPS
for pairing (`pairing.go`), RTSP and the UDP media ports for devices with the
ordinary Tailscale app (`streaming.go`). The client matches full and short
MagicDNS names and Tailscale IP literals against its authenticated peer map. TLS and pairing
run end to end. Accepting advertised subnets applies only to the embedded stack.
A separate worker checks the local node's authorization and assigned address
with a 200 ms deadline. A lost address or logout invalidates that socket on
the next check. A controller outage or a local status timeout leaves an
existing session intact because peers may still exchange packets directly.

## Build and test

Use Go 1.27.5, a target C compiler and a directory outside the source tree
for output. Run in this directory with `OUT` set to that absolute directory.
The module checksums are pinned in `go.sum`. Use a disk-backed `GOTMPDIR`
on machines with limited temporary storage.

```sh
go mod download
go mod verify
go vet -tags ts_omit_logtail,ts_omit_webclient,ts_omit_debugeventbus ./...
go test -race -tags ts_omit_logtail,ts_omit_webclient,ts_omit_debugeventbus,ts_omit_portmapper -timeout=120s .
CGO_ENABLED=1 go build -mod=readonly -trimpath -tags ts_omit_logtail,ts_omit_webclient,ts_omit_debugeventbus -buildmode=c-shared -o "$OUT/librltsnet.so" .
python3 notices.py "$OUT/librltsnet.so" > "$OUT/tsnet-notices.txt"
```

The test uses Tailscale's local test control, DERP and STUN servers with
temporary identities. It checks login, reuse after restart, isolation, port
selection, timeout and UDP exchange in both directions. `TestOrdinaryClientStreams`
opens every GameStream port as an ordinary client does, over IPv4 and IPv6.
`TestDevicesShareThePorts` streams next to busy devices. Both run on Linux only,
where their sockets stay on loopback. No test needs an account.
The port mapper is omitted in tests to avoid contacting a gateway.
Android leaves out more features. Test its build with
`-tags "$TAGS,ts_omit_portmapper"` and `TAGS` as set in the Android build below.

Install the library beside the desktop executable. On Windows build with
a target MinGW-w64 compiler and name the output `rltsnet.dll`. On macOS
use the platform compiler and place `librltsnet.dylib` under the app's
`Contents/Frameworks`. Keep the generated C
header for ABI checks. Rust loads the ABI v2 symbols (`rlts_start_v2` and
`rlts_login`) from the trusted app installation and keeps the Go runtime
loaded until process exit.

Nightjar desktop package scripts include both network providers only when
`RUBYLIGHT_NETWORK_SDKS=1`. Keep this setting consistent for packaging
and signing. Review redistribution terms for both providers before shipping.

For Gradle staging use [build_android.py](../build_android.py) from the parent directory.

Android uses the app's native library directory, with `librltsnet.so` for
each ABI. The Android-only import enables Tailscale's interface fallback
when the OS denies interface enumeration. For arm64-v8a with NDK r29 on
a Linux x86-64 build machine, set `ANDROID_NDK_HOME` and run the same
build with the following environment. `ANDROID_TAGS` in
[build_networks.py](../build_networks.py) lists the features left out on
Android. Never add `ts_omit_bakedroots` (the fallback for Android versions
without current root certificates), `ts_omit_tailnetlock` (the check of peer
key signatures) or the DNS, route and NAT traversal tags.

```sh
export GOOS=android GOARCH=arm64 CGO_ENABLED=1
export CC="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android25-clang"
TAGS="$(cd .. && python3 -c 'from build_networks import ANDROID_TAGS; print(ANDROID_TAGS)')"
go build -mod=readonly -trimpath -tags "$TAGS" -buildmode=c-shared -o "$OUT/arm64-v8a/librltsnet.so" .
"$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip" --strip-unneeded "$OUT/arm64-v8a/librltsnet.so"
python3 notices.py "$OUT/arm64-v8a/librltsnet.so" > "$OUT/tsnet-arm64-notices.txt"
```

## Paired tunnel and reconnect on Linux

This check runs the real shared library in separate Rust host and client
processes. It uses two disposable tsnet identities, a test device secret and
local HTTPS control, DERP and STUN servers. The network namespace has only
loopback. Its extra documentation address lets tsnet detect an active IPv4
interface. No public rendezvous or account is needed.

Build `$OUT/librltsnet.so` as above. From the Rubylight repository root run

```sh
RUBYLIGHT_NETWORK_SDKS=1 python3 tools/dev.py cargo --client -- test -p rubylight-traverse --test tsnet --no-run
```

Copy the executable shown for `tests/tsnet.rs` to `$OUT/paired`. Then run

```sh
cd client/protocol/traverse/tsnet
go test -c -tags ts_omit_logtail,ts_omit_webclient,ts_omit_debugeventbus,ts_omit_portmapper -o "$OUT/control.test" .
export TSNET_TRAVERSE_TEST="$OUT/paired" TMPDIR="$OUT"
unshare -Urn sh -ec 'ip link set lo up
ip addr add 192.0.2.1/32 dev lo
exec "$1" -test.v -test.run "^TestPairedInternetPlay$" -test.timeout=180s' sh "$OUT/control.test"
```

To exercise a first PIN pairing, also build the `nightjar-core` library
test executable with `RUBYLIGHT_NETWORK_SDKS=1`, copy it beside the shared
library and set `TSNET_PAIRING_TEST` to its absolute path in place of
`TSNET_TRAVERSE_TEST`. The two fresh profiles meet by short MagicDNS name
without any cached host records and complete the pinned HTTPS challenge.
The client then opens the host's RTSP port without the tunnel.

In each paired tunnel round the host sends 120 synthetic frames in four UDP packets each.
The client verifies their contents and returns one input update per frame
through the control channel. The second round restarts the client with its
saved identity. Both ends check the Tailscale route. This exercises the
paired transport without a display, encoder or decoder.

## Redistribution

Use [network_sources.py](../network_sources.py) to package the Go shim and
vendored dependencies together with the libzt inputs. The build tags above
exclude the web client and event bus debug UI, including their bundled assets.
Generate notices for each target with the same Go toolchain and source tree
as the build. The script reads build metadata, lists the linked modules with
versions and checksums, and collects license and notice files along the used
package paths including the Go runtime and its vendored packages. Review
the result for additional embedded assets and target toolchain obligations,
then include the notices in the distribution. Checksum the final packaged
binaries separately if stripping or signing changes their bytes. Retain the
matching source, including the Go toolchain version, module sources, build
instructions and dated changes, with the [Rubylight source](https://github.com/RamazanKara/Rubylight)
by RamazanKara (formerly Butterpollo). Never ship profile state.
