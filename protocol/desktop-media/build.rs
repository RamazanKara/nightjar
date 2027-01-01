//! Native C/ObjC dependency discovery and FFmpeg/Opus bindgen for nightjar-desktop-media.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_LIBDE265_DIR");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_IOS_DEPS_DIR");
    println!("cargo:rerun-if-env-changed=IPHONEOS_DEPLOYMENT_TARGET");
    println!("cargo:rerun-if-env-changed=TVOS_DEPLOYMENT_TARGET");
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "linux" {
        // This package links its own media tests. The desktop binary applies
        // the same rule at its own final link (desktop/build.rs).
        println!("cargo:rerun-if-changed=rav1d.ld");
        println!(
            "cargo:rustc-link-arg=-Wl,--version-script={}/rav1d.ld",
            manifest_dir.display()
        );
    }
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_triple = std::env::var("TARGET").unwrap_or_default();
    let opt_level = std::env::var("OPT_LEVEL").unwrap_or_default();
    let objc_opt = opt_level != "0";
    // iOS/iPadOS and tvOS share the UIKit build: one bridge library, static media libraries from
    // ios-deps.sh. They differ in SDK, minimum-version flag and a few frameworks.
    let tvos = target_os == "tvos";
    let ios = target_os == "ios" || tvos;
    let (deploy_env, default_deploy) = if tvos {
        ("TVOS_DEPLOYMENT_TARGET", "17.0")
    } else {
        ("IPHONEOS_DEPLOYMENT_TARGET", "16.0")
    };
    let ios_deploy = std::env::var(deploy_env)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_deploy.to_owned());
    let ios_sim = ios
        && (std::env::var("CARGO_CFG_TARGET_ABI").as_deref() == Ok("sim")
            || target_triple.ends_with("-sim")
            || target_arch == "x86_64");
    let mut ios_sdk_path: Option<String> = None;

    println!("cargo:rustc-check-cfg=cfg(pyrowave_metal)");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_PYROWAVE_METAL");
    // Apple TV at 120 Hz needs an undocumented interface, which Apple's App Store refuses. A build for
    // the store leaves out the file that names it, and the app finds no such mode.
    println!("cargo:rustc-check-cfg=cfg(tv_120hz)");
    // iPhone's way to the Home Screen (`ios_bridge/home_screen.m`) is undocumented and left out alike.
    println!("cargo:rustc-check-cfg=cfg(ios_home_screen)");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_APP_STORE");
    let app_store = std::env::var("NIGHTJAR_APP_STORE").as_deref() == Ok("1");
    let tv_120hz = tvos && !app_store;
    if target_os == "macos" {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let arch = if target_arch == "aarch64" { "arm64" } else { "x86_64" };
        let mut objc_sources = vec![
            ("metalfx", "src/stream/metalfx.m", false),
            ("macos_vt", "src/stream/macos_vt.m", true),
            ("macos_metal_present", "src/stream/macos_metal_present.m", true),
            ("frame_gen_metal", "src/stream/frame_gen_metal.m", true),
            ("frame_gen_vt", "src/stream/frame_gen_vt.m", true),
            ("apple_network", "src/apple_network.m", true),
            ("macos_activity", "src/stream/macos_activity.m", true),
            ("macos_audio_input", "src/stream/macos_audio_input.m", true),
            ("macos_system_keys", "src/stream/macos_system_keys.m", true),
            ("macos_raw_mouse", "src/stream/macos_raw_mouse.m", true),
            ("mac_swipes", "src/stream/touchpad/mac_swipes.m", true),
            ("vt444_presenter", "src/metal/vt444_presenter.m", false),
        ];
        let metal = std::env::var("NIGHTJAR_PYROWAVE_METAL").as_deref() == Ok("1");
        if metal {
            assert_eq!(arch, "arm64", "the native PyroWave Metal decoder requires Apple silicon");
            println!("cargo:rustc-cfg=pyrowave_metal");
            objc_sources.push(("pyrowave_metal", "src/stream/pyrowave_sdk/metal.m", true));
        }
        let mut objects = Vec::with_capacity(objc_sources.len());
        for (name, rel, strict) in objc_sources {
            let path = manifest_dir.join(rel);
            println!("cargo:rerun-if-changed={}", path.display());
            let obj = out.join(format!("{name}.o"));
            let mut cmd = std::process::Command::new("clang");
            cmd.args(["-fobjc-arc", "-arch", arch, "-mmacosx-version-min=13.0", "-c"]);
            if name == "pyrowave_metal" {
                let prefix = std::path::PathBuf::from(
                    std::env::var_os("NIGHTJAR_FFMPEG_DIR").expect("macos-deps prefix"),
                );
                cmd.arg("-I").arg(prefix.join("include"));
            }
            if objc_opt {
                cmd.arg("-O2");
            }
            if strict {
                cmd.args(["-Wall", "-Werror"]);
            }
            let status = cmd
                .arg(&path)
                .arg("-o")
                .arg(&obj)
                .status()
                .unwrap_or_else(|e| panic!("compile {rel}: {e}"));
            assert!(status.success(), "compile {rel}");
            objects.push(obj);
        }
        let mut ar = std::process::Command::new("ar");
        // ar replaces members by name. Drop the optional bridge when switching builds.
        let archive = out.join("libnightjar_metalfx.a");
        if archive.exists() {
            std::fs::remove_file(&archive).expect("replace macOS ObjC bridges");
        }
        ar.arg("crs").arg(archive);
        for obj in &objects {
            ar.arg(obj);
        }
        assert!(ar.status().unwrap().success(), "archive macOS ObjC bridges");
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=nightjar_metalfx");
        if metal {
            println!("cargo:rustc-link-lib=static=pyrowave-metal");
        }
        for framework in [
            "AppKit",
            "CoreAudio",
            "Network",
            "CoreGraphics",
            "AVFoundation",
            "CoreMedia",
            "CoreVideo",
            "Foundation",
            "GameController",
            "IOKit",
            "IOSurface",
            "Metal",
            "MetalFX",
            "QuartzCore",
            "VideoToolbox",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    } else if ios {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let arch = if target_arch == "aarch64" {
            "arm64"
        } else {
            "x86_64"
        };
        let (sdk, min_flag) = match (tvos, ios_sim) {
            (false, false) => ("iphoneos", format!("-miphoneos-version-min={ios_deploy}")),
            (false, true) => (
                "iphonesimulator",
                format!("-mios-simulator-version-min={ios_deploy}"),
            ),
            (true, false) => ("appletvos", format!("-mtvos-version-min={ios_deploy}")),
            (true, true) => (
                "appletvsimulator",
                format!("-mtvos-simulator-version-min={ios_deploy}"),
            ),
        };
        let sdk_out = std::process::Command::new("xcrun")
            .args(["--sdk", sdk, "--show-sdk-path"])
            .output()
            .unwrap_or_else(|e| panic!("xcrun --sdk {sdk} --show-sdk-path: {e}"));
        assert!(sdk_out.status.success(), "xcrun --sdk {sdk} --show-sdk-path failed");
        let sysroot = String::from_utf8(sdk_out.stdout)
            .expect("UTF-8 SDK path")
            .trim()
            .to_owned();
        let clang_out = std::process::Command::new("xcrun")
            .args(["--sdk", sdk, "--find", "clang"])
            .output()
            .unwrap_or_else(|e| panic!("xcrun --sdk {sdk} --find clang: {e}"));
        assert!(clang_out.status.success(), "xcrun --find clang failed");
        let clang_bin = String::from_utf8(clang_out.stdout)
            .expect("UTF-8 clang path")
            .trim()
            .to_owned();
        let ar_out = std::process::Command::new("xcrun")
            .args(["--sdk", sdk, "--find", "ar"])
            .output()
            .unwrap_or_else(|e| panic!("xcrun --sdk {sdk} --find ar: {e}"));
        assert!(ar_out.status.success(), "xcrun --find ar failed");
        let ar_bin = String::from_utf8(ar_out.stdout)
            .expect("UTF-8 ar path")
            .trim()
            .to_owned();

        let mut objc_sources = vec![
            ("metalfx", "src/stream/metalfx.m", false),
            ("macos_vt", "src/stream/macos_vt.m", true),
            ("macos_metal_present", "src/stream/macos_metal_present.m", true),
            ("frame_gen_metal", "src/stream/frame_gen_metal.m", true),
            ("frame_gen_vt", "src/stream/frame_gen_vt.m", true),
            ("apple_network", "src/apple_network.m", true),
            ("macos_activity", "src/stream/macos_activity.m", true),
            ("vt444_presenter", "src/metal/vt444_presenter.m", false),
            ("ios_bridge", "src/ios_bridge.m", true),
            ("ios_monitor", "src/ios_bridge/monitor.m", true),
        ];
        if !tvos {
            println!("cargo:rerun-if-changed=src/ios_bridge/edge_swipe.h");
            objc_sources.push(("ios_launcher", "src/ios_bridge/launcher.m", true));
            if !app_store {
                println!("cargo:rustc-cfg=ios_home_screen");
                objc_sources.push(("home_screen", "src/ios_bridge/home_screen.m", true));
            }
        } else {
            objc_sources.push(("top_shelf", "src/ios_bridge/top_shelf.m", true));
        }
        if tvos {
            objc_sources.push(("ios_siri_remote", "src/ios_bridge/siri_remote.m", true));
            if tv_120hz {
                println!("cargo:rustc-cfg=tv_120hz");
                objc_sources.push(("tv_mode", "src/ios_bridge/tv_mode.m", true));
            }
        }
        let mut objects = Vec::with_capacity(objc_sources.len());
        for (name, rel, strict) in objc_sources {
            let path = manifest_dir.join(rel);
            println!("cargo:rerun-if-changed={}", path.display());
            let obj = out.join(format!("{name}.o"));
            let mut cmd = std::process::Command::new(&clang_bin);
            cmd.args(["-fobjc-arc", "-arch", arch, "-isysroot", &sysroot, &min_flag, "-c"]);
            if objc_opt {
                cmd.arg("-O2");
            }
            if strict {
                cmd.args(["-Wall", "-Werror"]);
            }
            let status = cmd
                .arg(&path)
                .arg("-o")
                .arg(&obj)
                .status()
                .unwrap_or_else(|e| panic!("compile {rel} for {sdk}: {e}"));
            assert!(status.success(), "compile {rel} for {sdk}");
            objects.push(obj);
        }
        if !tvos {
            // The iOS app and WidgetKit extension compile the same ActivityAttributes type.
            // Rust links the app via clang, so it needs Swift's SDK and compatibility paths.
            let swift = ["Activity.swift", "Shortcuts.swift"]
                .map(|name| manifest_dir.join("src/ios_bridge").join(name));
            for file in &swift {
                println!("cargo:rerun-if-changed={}", file.display());
            }
            let obj = out.join("stream_activity.o");
            let toolchain = std::path::Path::new(&clang_bin).parent().unwrap();
            let suffix = if ios_sim { "-simulator" } else { "" };
            let target = format!("{arch}-apple-ios{ios_deploy}{suffix}");
            let status = std::process::Command::new(toolchain.join("swiftc"))
                .args(["-target", &target, "-sdk", &sysroot])
                .args(["-parse-as-library", "-O", "-swift-version", "5"])
                // package-ios.py describes the intents to iOS under this module name.
                .args(["-module-name", "NightjarPlay", "-emit-object", "-whole-module-optimization"])
                // The binary supplies the weak links, so iOS 16.0 can load the app.
                .args(["-Xfrontend", "-disable-autolink-framework"])
                .args(["-Xfrontend", "ActivityKit"])
                .args(["-Xfrontend", "-disable-autolink-framework"])
                .args(["-Xfrontend", "AppIntents"])
                .args(&swift)
                .arg("-o")
                .arg(&obj)
                .status()
                .expect("compile Nightjar's Swift bridges");
            assert!(status.success(), "compile Nightjar's Swift bridges for {sdk}");
            objects.push(obj);
            let swift_lib = toolchain.join("../lib/swift").join(sdk);
            println!("cargo:rustc-link-search=native={}", swift_lib.display());
            println!("cargo:rustc-link-search=native={sysroot}/usr/lib/swift");
        }
        let mut ar = std::process::Command::new(&ar_bin);
        // ar replaces members by name. Drop the optional bridge when switching builds.
        let archive = out.join("libnightjar_ios_bridges.a");
        if archive.exists() {
            std::fs::remove_file(&archive).expect("replace iOS ObjC bridges");
        }
        ar.arg("crs").arg(archive);
        for obj in &objects {
            ar.arg(obj);
        }
        assert!(ar.status().unwrap().success(), "archive iOS ObjC bridges");
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=nightjar_ios_bridges");

        for framework in [
            "AudioToolbox",
            "AVFoundation",
            "CoreAudio",
            "CoreBluetooth",
            "CoreFoundation",
            "CoreGraphics",
            "CoreHaptics",
            "CoreMedia",
            "CoreText",
            "CoreVideo",
            "Foundation",
            "GameController",
            "ImageIO",
            "IOSurface",
            "Metal",
            "Network",
            "QuartzCore",
            "Security",
            "UIKit",
            "UniformTypeIdentifiers",
            "VideoToolbox",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        if !ios_sim {
            println!("cargo:rustc-link-lib=framework=MetalFX");
        }
        // The TV's HDR display mode (`AVDisplayManager`) and its Top Shelf.
        if tvos {
            println!("cargo:rustc-link-lib=framework=AVKit");
            println!("cargo:rustc-link-lib=framework=TVServices");
        }
        // Device motion (the gyro fallback for controllers without one) and Spotlight are iPhone
        // and iPad only.
        if !tvos {
            println!("cargo:rustc-link-lib=framework=CoreMotion");
            println!("cargo:rustc-link-lib=framework=CoreSpotlight");
        }
        for syslib in ["iconv", "z", "bz2", "c++"] {
            println!("cargo:rustc-link-lib={syslib}");
        }
        // Static SDL3 uses __isPlatformVersionAtLeast for @available checks on all iOS and tvOS targets.
        let rt_lib = match (tvos, ios_sim) {
            (false, false) => "clang_rt.ios",
            (false, true) => "clang_rt.iossim",
            (true, false) => "clang_rt.tvos",
            (true, true) => "clang_rt.tvossim",
        };
        link_apple_builtins(sdk, rt_lib);
        ios_sdk_path = Some(sysroot);
    }

    let windows = target_os == "windows";
    // MSYS2's UCRT64 on x86_64 PCs; ARM64 Windows has CLANGARM64 (clang, libc++, the UCRT).
    let msys = match target_arch.as_str() {
        "aarch64" => r"C:\msys64\clangarm64",
        _ => r"C:\msys64\ucrt64",
    };
    let prefix = std::env::var("NIGHTJAR_IOS_DEPS_DIR")
        .ok()
        .filter(|_| ios)
        .or_else(|| std::env::var("NIGHTJAR_FFMPEG_DIR").ok())
        .or_else(|| windows.then(|| msys.to_owned()));
    let mut bindings = bindgen::Builder::default()
        .header_contents(
            "nightjar-media.h",
            if windows {
                "#include <libavcodec/avcodec.h>\n#include <libavutil/hwcontext.h>\n#include <libavutil/pixdesc.h>\n#include <libavutil/hwcontext_d3d11va.h>\n#include <libavutil/hdr_dynamic_metadata.h>\n#include <libavutil/dovi_meta.h>\n"
            } else {
                "#include <libavcodec/avcodec.h>\n#include <libavutil/hwcontext.h>\n#include <libavutil/pixdesc.h>\n#include <libavutil/hdr_dynamic_metadata.h>\n"
            },
        )
        .allowlist_type("AV.*|RcOverride|UINT")
        .allowlist_function("avcodec_.*|av_packet_.*|av_frame_.*|av_hwdevice_.*|av_hwframe_map|av_hwframe_transfer_data|av_pix_fmt_desc_get|av_get_pix_fmt_name|av_strerror|av_buffer_unref|avutil_version|av_buffer_pool_.*|av_dict_set|av_dict_free|av_dovi_find_level")
        .allowlist_var("AV_.*|FF_THREAD_SLICE")
        .allowlist_recursively(false)
        .blocklist_type("ID3D.*")
        .prepend_enum_name(false)
        .layout_tests(false)
        .generate_comments(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()));
    if target_os == "linux" {
        bindings = bindings
            .header_contents("nightjar-drm.h", "#include <libavutil/hwcontext_drm.h>\n")
            .allowlist_function("av_get_pix_fmt");
    }
    // clang has no "gnullvm" environment, which bindgen passes on when it cross-compiles (an ARM64
    // build from an x86_64 PC): the MinGW triple clang knows stands for the same ABI.
    if let Some(arch) = target_triple.strip_suffix("-pc-windows-gnullvm") {
        bindings = bindings.clang_arg(format!("--target={arch}-w64-windows-gnu"));
    }
    if ios {
        let os = if tvos { "tvos" } else { "ios" };
        let clang_target = if ios_sim {
            format!("{target_arch}-apple-{os}{ios_deploy}-simulator")
        } else {
            format!("{target_arch}-apple-{os}{ios_deploy}")
        };
        bindings = bindings.clang_arg(format!("--target={clang_target}"));
        if let Some(sysroot) = &ios_sdk_path {
            bindings = bindings.clang_arg("-isysroot").clang_arg(sysroot);
        }
    }
    if windows {
        for name in [
            "ID3D11Device",
            "ID3D11DeviceContext",
            "ID3D11VideoDevice",
            "ID3D11VideoContext",
            "ID3D11Texture2D",
        ] {
            bindings = bindings.raw_line(format!("pub type {name} = std::ffi::c_void;"));
        }
    }
    // libde265 (the HEVC software floor, media/sw_hevc.rs): system pkg-config, then the
    // deps-scripts' prefix (macos-deps.sh/ios-deps.sh build it there, as they do dav1d), then
    // a vendored static build of the pinned release. Static wherever a static archive exists,
    // so shipped packages carry no libde265 runtime piece (LGPL notes in NOTICE).
    link_libde265(
        prefix.as_deref(),
        ios,
        &std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()),
        &target_os,
        &target_arch,
        &std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default(),
    );
    // The static libde265 AVX dispatch in sse.cc calls __cpu_indicator_init and reads
    // __cpu_model. This follows the target slice, including Intel builds on Apple Silicon.
    if target_os == "macos" && target_arch == "x86_64" {
        link_apple_builtins("macosx", "clang_rt.osx");
    }
    match prefix {
        Some(prefix) if ios => {
            bindings = bindings.clang_arg(format!("-I{prefix}/include"));
            println!("cargo:rustc-link-search=native={prefix}/lib");
            for library in ["SDL3", "avcodec", "avutil", "dav1d", "opus"] {
                println!("cargo:rustc-link-lib=static={library}");
            }
        }
        Some(prefix) => {
            bindings = bindings.clang_arg(format!("-I{prefix}/include"));
            println!("cargo:rustc-link-search=native={prefix}/lib");
            // Windows packages bring Opus in the same prefix. On Linux Opus is the system's
            // (libopus.so.0 keeps its soname) and the package ships FFmpeg in lib/ beside the
            // executable: the run path finds it there, whatever FFmpeg the machine has.
            let libraries: &[&str] = if windows {
                &["avcodec", "avutil", "opus"]
            } else {
                &["avcodec", "avutil"]
            };
            for library in libraries {
                println!("cargo:rustc-link-lib=dylib={library}");
            }
            if !windows {
                pkg_config::Config::new()
                    .probe("opus")
                    .unwrap_or_else(|e| panic!("opus not found: {e}"));
            }
        }
        None if ios => {
            panic!(
                "NIGHTJAR_IOS_DEPS_DIR (or NIGHTJAR_FFMPEG_DIR) must be set when building for iOS or tvOS; \
                 run client/protocol/desktop-media/ios-deps.sh first"
            );
        }
        None => {
            for library in ["libavcodec", "libavutil", "opus"] {
                let found = pkg_config::Config::new()
                    .probe(library)
                    .unwrap_or_else(|e| panic!("{library} not found: {e}"));
                for path in found.include_paths {
                    bindings = bindings.clang_arg(format!("-I{}", path.display()));
                }
            }
        }
    }
    bindings
        .generate()
        .expect("FFmpeg bindings")
        .write_to_file(
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("media.rs"),
        )
        .expect("write FFmpeg bindings");
}

/// rustc passes -nodefaultlibs. Restore Clang's builtins at the final link so the linker
/// selects just the needed members of the SDK's archive, without bundling it into the rlib.
fn link_apple_builtins(sdk: &str, runtime: &str) {
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let output = std::process::Command::new("xcrun")
        .args(["--sdk", sdk, "clang", "--print-resource-dir"])
        .output()
        .unwrap_or_else(|e| panic!("xcrun --sdk {sdk} clang --print-resource-dir: {e}"));
    assert!(
        output.status.success(),
        "clang --print-resource-dir failed for {sdk}"
    );
    let resources = String::from_utf8(output.stdout).expect("UTF-8 clang resource dir");
    let dir = std::path::Path::new(resources.trim())
        .join("lib")
        .join("darwin");
    let archive = dir.join(format!("lib{runtime}.a"));
    assert!(
        archive.is_file(),
        "missing {sdk} compiler builtins: {}",
        archive.display()
    );
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static:-bundle={runtime}");
}

/// The pinned vendored libde265 release the fallback build (and the deps scripts) use.
const LIBDE265_VERSION: &str = "1.1.3";
const LIBDE265_TARBALL: &str = "libde265-1.1.3.tar.gz";
const LIBDE265_URL: &str =
    "https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz";
const LIBDE265_SHA256: &str =
    "554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905";

/// Links libde265 for `sw_hevc.rs`, in the repo's established provisioning order: an explicit
/// `NIGHTJAR_LIBDE265_DIR`, the system library through pkg-config (static when the archive is
/// there, as MSYS2's package and the deps scripts' prefixes ship it), the FFmpeg deps prefix
/// (`NIGHTJAR_FFMPEG_DIR`/MSYS2/iOS deps), and finally a vendored static cmake build of the
/// pinned release. iOS never probes the host's pkg-config (wrong architecture); the vendored
/// build is skipped there too, `ios-deps.sh` being the only iOS provisioning.
fn link_libde265(
    prefix: Option<&str>,
    ios: bool,
    out_dir: &std::path::Path,
    target_os: &str,
    target_arch: &str,
    target_env: &str,
) {
    if let Ok(dir) = std::env::var("NIGHTJAR_LIBDE265_DIR")
        && !dir.is_empty()
        && link_libde265_from(std::path::Path::new(&dir), target_os)
    {
        return;
    }
    if !ios {
        let mut config = pkg_config::Config::new();
        config.cargo_metadata(false);
        if let Ok(found) = config.probe("libde265") {
            let has_static = found
                .link_paths
                .iter()
                .any(|path| path.join("libde265.a").is_file());
            if has_static {
                for path in &found.link_paths {
                    println!("cargo:rustc-link-search=native={}", path.display());
                }
                println!("cargo:rustc-link-lib=static=de265");
                link_cxx_runtime(target_os);
                return;
            }
            // No static archive: the dynamic library pkg-config describes.
            if pkg_config::Config::new().probe("libde265").is_ok() {
                return;
            }
        }
    }
    if let Some(prefix) = prefix
        && link_libde265_from(std::path::Path::new(prefix), target_os)
    {
        return;
    }
    if ios {
        panic!(
            "libde265 not found in the iOS deps prefix; run client/protocol/desktop-media/ios-deps.sh first \
             (or set NIGHTJAR_LIBDE265_DIR)"
        );
    }
    vendored_libde265(out_dir, target_os, target_arch, target_env);
}

/// Links libde265 from a prefix directory holding `lib/libde265.a` (preferred), the platform
/// import/shared library otherwise. Whether it linked anything.
fn link_libde265_from(prefix: &std::path::Path, target_os: &str) -> bool {
    let lib = prefix.join("lib");
    let static_archive = lib.join("libde265.a");
    let shared = match target_os {
        "windows" => Some(lib.join("libde265.dll.a")),
        "macos" | "ios" => Some(lib.join("libde265.dylib")),
        _ => Some(lib.join("libde265.so")),
    };
    if static_archive.is_file() {
        println!("cargo:rustc-link-search=native={}", lib.display());
        println!("cargo:rustc-link-lib=static=de265");
        link_cxx_runtime(target_os);
        true
    } else if shared.is_some_and(|path| path.is_file()) {
        println!("cargo:rustc-link-search=native={}", lib.display());
        println!("cargo:rustc-link-lib=dylib=de265");
        true
    } else {
        false
    }
}

/// Use the target toolchain that built the static libde265, including when
/// cross-compiling from UCRT64 to CLANGARM64 (Windows gnullvm).
fn link_cxx_runtime(target_os: &str) {
    match target_os {
        "windows" if std::env::var("CARGO_CFG_TARGET_ABI").as_deref() == Ok("llvm") => {
            println!("cargo:rustc-link-lib=c++");
        }
        "windows" | "linux" => println!("cargo:rustc-link-lib=stdc++"),
        "macos" | "ios" => println!("cargo:rustc-link-lib=c++"),
        _ => {}
    }
}

/// Runs a command, panicking with the step named (build logs carry the command's own output).
fn run(program: &str, args: &[&str], what: &str) {
    let status = std::process::Command::new(program)
        .args(args)
        .status()
        .unwrap_or_else(|e| panic!("{what}: cannot run {program}: {e}"));
    assert!(status.success(), "{what}: {program} failed ({status})");
}

/// Whether `program` runs at all (for the cmake generator choice).
fn runs(program: &str) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The vendored fallback: download the pinned libde265 tarball (curl, verified against its
/// SHA-256), extract it (tar), and build it static with cmake into `OUT_DIR`, then link it.
/// Panics with guidance when the tools are missing: installing the system library
/// (MSYS2 `mingw-w64-ucrt-x86_64-libde265`, `libde265-dev`, Homebrew `libde265`) is the
/// provisioning this fallback exists to avoid needing.
fn vendored_libde265(
    out_dir: &std::path::Path,
    target_os: &str,
    target_arch: &str,
    target_env: &str,
) {
    let install = out_dir.join("libde265-prefix");
    if link_libde265_from(&install, target_os) {
        return;
    }
    let source = out_dir.join(format!("libde265-{LIBDE265_VERSION}"));
    if !source.exists() {
        let tarball = out_dir.join(LIBDE265_TARBALL);
        if !tarball.exists() {
            run(
                "curl",
                &[
                    "-fLsS",
                    "--retry",
                    "4",
                    "--retry-all-errors",
                    "-o",
                    &tarball.display().to_string(),
                    LIBDE265_URL,
                ],
                "libde265: downloading the pinned tarball; install cmake and curl, or the system libde265",
            );
        }
        use sha2::Digest;
        let bytes = std::fs::read(&tarball).expect("libde265: reading the downloaded tarball");
        let digest = sha2::Sha256::digest(&bytes);
        let got = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert!(
            got == LIBDE265_SHA256,
            "libde265: {LIBDE265_TARBALL} sha256 {got} != pinned {LIBDE265_SHA256}"
        );
        run(
            "tar",
            &[
                "-xzf",
                &tarball.display().to_string(),
                "-C",
                &out_dir.display().to_string(),
            ],
            "libde265: extracting the pinned tarball",
        );
    }
    let build = out_dir.join("libde265-build");
    let jobs = std::env::var("NUM_JOBS").unwrap_or_else(|_| "4".into());
    // A generator that drives the toolchain this crate links with: Ninja or MinGW Makefiles
    // for the GNU Windows targets (a Visual Studio build would emit a library rustc's GNU
    // linker cannot use); cmake's default elsewhere (Visual Studio included, for MSVC).
    let gnu_windows = target_os == "windows" && target_env != "msvc";
    let generator = if runs("ninja") {
        Some("Ninja")
    } else if gnu_windows {
        Some("MinGW Makefiles")
    } else {
        None
    };
    let mut configure: Vec<String> = vec![
        "-S".into(),
        source.display().to_string(),
        "-B".into(),
        build.display().to_string(),
        "-DCMAKE_BUILD_TYPE=Release".into(),
        format!("-DCMAKE_INSTALL_PREFIX={}", install.display()),
        "-DCMAKE_INSTALL_LIBDIR=lib".into(),
        "-DBUILD_SHARED_LIBS=OFF".into(),
        "-DENABLE_SDL=OFF".into(),
        "-DENABLE_ENCODER=OFF".into(),
        "-DENABLE_SHERLOCK265=OFF".into(),
    ];
    if let Some(generator) = generator {
        configure.push("-G".into());
        configure.push(generator.into());
    }
    if target_os == "macos" {
        let arch = if target_arch == "aarch64" { "arm64" } else { target_arch };
        configure.push(format!("-DCMAKE_OSX_ARCHITECTURES={arch}"));
        configure.push("-DCMAKE_OSX_DEPLOYMENT_TARGET=13.0".into());
    }
    let configure_refs: Vec<&str> = configure.iter().map(String::as_str).collect();
    run(
        "cmake",
        &configure_refs,
        &format!("libde265: configuring {LIBDE265_VERSION} (install cmake, or the system libde265)"),
    );
    let mut build_args: Vec<String> = vec![
        "--build".into(),
        build.display().to_string(),
        "--parallel".into(),
        jobs,
    ];
    if generator.is_none() && target_os == "windows" {
        build_args.push("--config".into());
        build_args.push("Release".into());
    }
    let build_refs: Vec<&str> = build_args.iter().map(String::as_str).collect();
    run("cmake", &build_refs, "libde265: building");
    run(
        "cmake",
        &[
            "--install",
            &build.display().to_string(),
            "--prefix",
            &install.display().to_string(),
        ],
        "libde265: installing",
    );
    assert!(
        link_libde265_from(&install, target_os),
        "libde265: the vendored build installed no libde265.a to link"
    );
}
