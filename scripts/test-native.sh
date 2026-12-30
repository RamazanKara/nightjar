#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
core=app/src/main/jni/moonlight-core
tests=app/src/test/native
out=app/build/native-tests
mkdir -p "$out"

flags=(-std=gnu11 -O2 -ffunction-sections -fdata-sections -I "$core" "-Wl,--gc-sections")
sanitize=("-fsanitize=address,undefined" -fno-sanitize-recover=all -fno-omit-frame-pointer)

# Each xargs worker owns both binaries for one case. A compile or test failure
# exits the worker and xargs propagates it to the job after the other cases finish.
if [[ ${1:-} == --case ]]; then
    test=$2
    for mode in plain sanitized; do
        extra=()
        if [ "$mode" = sanitized ]; then extra=("${sanitize[@]}"); fi
        bin="$out/$test-$mode"
        case "$test" in
            aaudio_queue|dualsense_usb_audio)
                cc "${flags[@]}" "${extra[@]}" -fno-builtin "$tests/${test}_test.c" -o "$bin"
                ;;
            aaudio_output)
                cc "${flags[@]}" "${extra[@]}" -I "$tests/fake_jni" -I "$tests/fake_aaudio" \
                    "$tests/aaudio_output_test.c" -ldl -lpthread -o "$bin"
                ;;
            vulkan_front_buffer|frame_gen_vulkan)
                # Vulkan's headers from the NDK, whose others would shadow the host's, or the system's
                ndk="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/include"
                if [ -d "$ndk/vulkan" ]; then
                    mkdir -p "$out/vulkan-headers"
                    ln -sfn "$ndk/vulkan" "$out/vulkan-headers/vulkan"
                    ln -sfn "$ndk/vk_video" "$out/vulkan-headers/vk_video"
                    extra+=(-isystem "$out/vulkan-headers")
                fi
                sources=(app/src/main/jni/vulkan/tests/front_buffer_compression_test.cpp)
                if [ "$test" = frame_gen_vulkan ]; then
                    cc -c -I protocol/desktop-media/src/frame_gen app/src/main/jni/frame_gen/passes.S -o "$bin-passes.o"
                    sources=("$tests/frame_gen_vulkan_test.cpp" app/src/main/jni/frame_gen/vulkan_frame_gen.cpp
                        app/src/main/jni/frame_gen/vulkan_frame_gen_setup.cpp "$bin-passes.o")
                    extra+=(-I "$tests/fake_ndk" -lpthread)
                fi
                c++ -std=c++17 -O2 -Wall -Wextra -Werror -pedantic -Wno-missing-field-initializers "${extra[@]}" \
                    "${sources[@]}" -o "$bin"
                ;;
            *)
                c++ -std=c++17 -O2 -Wall -Wextra -Werror -pedantic "${extra[@]}" \
                    "$tests/${test}_test.cpp" -o "$bin"
                ;;
        esac
        "$bin"
        echo "$test ($mode): passed"
    done
    exit 0
fi

export TEST_NATIVE_JOBS=${TEST_NATIVE_JOBS:-$(nproc 2>/dev/null || getconf _NPROCESSORS_ONLN || echo 1)}
[[ "$TEST_NATIVE_JOBS" =~ ^[1-9][0-9]*$ ]] || { echo "Invalid TEST_NATIVE_JOBS" >&2; exit 2; }
printf '%s\n' vulkan_frame_pacer vulkan_present_scheduler pyrowave_schedule pyrowave_present_timing \
    pyrowave_direct_buffers \
    pyrowave_presentation pyrowave_frame_gen_fill pyrowave_device_path pyrowave_image_hold pyrowave_present_poll \
    vulkan_perf_hint vulkan_front_buffer vulkan_output_format vulkan_decoder_fence vulkan_hdr10plus vulkan_ycbcr_components \
    window_dataspace written_time frame_warp_mask frame_gen_schedule frame_gen_search_plan frame_gen_spirv_groups frame_gen_vulkan lens_draw aaudio_queue dualsense_usb_audio aaudio_output |
    xargs -P "$TEST_NATIVE_JOBS" -n 1 bash scripts/test-native.sh --case

if [ "${TEST_NATIVE_SKIP_WORKSPACE_TESTS:-0}" != "1" ]; then
    cargo test --locked --manifest-path protocol/Cargo.toml --workspace --exclude nightjar-desktop --exclude nightjar-desktop-media --exclude nightjar-desktop-ui --exclude nightjar-desktop-config
fi
cargo build --locked --manifest-path protocol/Cargo.toml -p rubylight-protocol-ffi --release
echo 'int anb09_dummy(void) { return 42; }' | c++ -shared -x c - -Wl,-soname,libanb09sample.so -o "$out/libanb09sample.so"
for mode in plain sanitized; do
    extra=()
    if [ "$mode" = sanitized ]; then extra=("${sanitize[@]}"); fi
    c++ -std=c++17 -O2 "${extra[@]}" -I"app/src/main/jni/adrenotools/lib/linkernsbypass" \
        "$tests/elf_soname_patcher_test.cpp" \
        app/src/main/jni/adrenotools/lib/linkernsbypass/elf_soname_patcher.cpp \
        -o "$out/elf_soname_patcher"
    "$out/elf_soname_patcher" "$out/libanb09sample.so"
done
target_dir="${CARGO_TARGET_DIR:-protocol/target}"
c++ -std=c++17 -O2 "${sanitize[@]}" "$tests/pyrowave_frame_test.cpp" \
    "$target_dir/release/librubylight_protocol.a" -o "$out/pyrowave_frame"
"$out/pyrowave_frame"
bash protocol/tests/differential.sh
