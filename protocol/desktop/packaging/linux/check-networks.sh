#!/usr/bin/env bash
# Read the verified release archive's network checksums on stdin. Check the
# installed files and their dependencies inside the target runtime, before Xvfb.
set -euo pipefail
cd "$1"
test -x ./nightjar
sha256sum --strict --check -
for library in librltsnet.so libzt.so; do
	for file in "$library" "$library.notices.txt"; do
		[[ -s $file && ! -L $file ]] || { echo "Invalid network file $file" >&2; exit 1; }
	done
	deps=$(LC_ALL=C ldd -r "./$library")
	if [[ $deps == *"not found"* || $deps == *"undefined symbol"* ]]; then
		echo "Unresolved dependencies for $library: $deps" >&2
		exit 1
	fi
done
# Only AppRun supplies the AppImage's fallback libva and libdrm directories.
if [[ -x ./AppRun ]]; then
	./AppRun --check-private-networks
else
	./nightjar --check-private-networks
fi
