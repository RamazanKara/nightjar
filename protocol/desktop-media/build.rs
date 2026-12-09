//! Native C/ObjC dependency discovery and FFmpeg/Opus bindgen for nightjar-desktop-media.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=NIGHTJAR_IOS_DEPS_DIR");
    println!("cargo:rerun-if-env-changed=IPHONEOS_DEPLOYMENT_TARGET");
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_triple = std::env::var("TARGET").unwrap_or_default();
    let opt_level = std::env::var("OPT_LEVEL").unwrap_or_default();
    let objc_opt = opt_level != "0";
    let ios = target_os == "ios";
    let ios_deploy = std::env::var("IPHONEOS_DEPLOYMENT_TARGET")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "16.0".to_owned());
    let ios_sim = ios
        && (std::env::var("CARGO_CFG_TARGET_ABI").as_deref() == Ok("sim")
            || target_triple.ends_with("-sim")
            || target_arch == "x86_64");
    let mut ios_sdk_path: Option<String> = None;

    if target_os == "macos" {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let arch = if target_arch == "aarch64" { "arm64" } else { "x86_64" };
        let objc_sources = [
            ("metalfx", "src/stream/metalfx.m", false),
            ("macos_vt", "src/stream/macos_vt.m", true),
            ("macos_metal_present", "src/stream/macos_metal_present.m", true),
            ("macos_activity", "src/stream/macos_activity.m", true),
        ];
        let mut objects = Vec::with_capacity(objc_sources.len());
        for (name, rel, strict) in objc_sources {
            let path = manifest_dir.join(rel);
            println!("cargo:rerun-if-changed={}", path.display());
            let obj = out.join(format!("{name}.o"));
            let mut cmd = std::process::Command::new("clang");
            cmd.args(["-fobjc-arc", "-arch", arch, "-mmacosx-version-min=13.0", "-c"]);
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
        ar.arg("crs").arg(out.join("libnightjar_metalfx.a"));
        for obj in &objects {
            ar.arg(obj);
        }
        assert!(ar.status().unwrap().success(), "archive macOS ObjC bridges");
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=nightjar_metalfx");
        for framework in [
            "AppKit",
            "AVFoundation",
            "CoreMedia",
            "CoreVideo",
            "Foundation",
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
        let arch = if target_arch == "aarch64" { "arm64" } else { "x86_64" };
        let sdk = if ios_sim { "iphonesimulator" } else { "iphoneos" };
        let min_flag = if ios_sim {
            format!("-mios-simulator-version-min={ios_deploy}")
        } else {
            format!("-miphoneos-version-min={ios_deploy}")
        };
        let sdk_out = std::process::Command::new("xcrun")
            .args(["--sdk", sdk, "--show-sdk-path"])
            .output()
            .unwrap_or_else(|e| panic!("xcrun --sdk {sdk} --show-sdk-path: {e}"));
        assert!(sdk_out.status.success(), "xcrun --sdk {sdk} --show-sdk-path failed");
        let sysroot = String::from_utf8(sdk_out.stdout)
            .expect("UTF-8 iOS SDK path")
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

        let objc_sources = [
            ("metalfx", "src/stream/metalfx.m", false),
            ("macos_vt", "src/stream/macos_vt.m", true),
            ("macos_metal_present", "src/stream/macos_metal_present.m", true),
            ("macos_activity", "src/stream/macos_activity.m", true),
            ("ios_bridge", "src/ios_bridge.m", true),
        ];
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
        let mut ar = std::process::Command::new(&ar_bin);
        ar.arg("crs").arg(out.join("libnightjar_ios_bridges.a"));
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
            "CoreMotion",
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
        for syslib in ["iconv", "z", "bz2", "c++"] {
            println!("cargo:rustc-link-lib={syslib}");
        }
        // `rustc` passes `-nodefaultlibs`, omitting Clang's runtime builtins archive that provides
        // `___isPlatformVersionAtLeast` for `@available(...)` checks inside static `libSDL3.a`.
        let res_out = std::process::Command::new(&clang_bin)
            .arg("--print-resource-dir")
            .output()
            .unwrap_or_else(|e| panic!("{clang_bin} --print-resource-dir: {e}"));
        assert!(res_out.status.success(), "clang --print-resource-dir failed");
        let res_dir = String::from_utf8(res_out.stdout)
            .expect("UTF-8 clang resource dir")
            .trim()
            .to_owned();
        let rt_dir = std::path::PathBuf::from(res_dir).join("lib").join("darwin");
        let rt_lib = if ios_sim { "clang_rt.iossim" } else { "clang_rt.ios" };
        println!("cargo:rustc-link-search=native={}", rt_dir.display());
        println!("cargo:rustc-link-lib=static:-bundle={rt_lib}");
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
                "#include <libavcodec/avcodec.h>\n#include <libavutil/hwcontext.h>\n#include <libavutil/pixdesc.h>\n"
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
    // clang has no "gnullvm" environment, which bindgen passes on when it cross-compiles (an ARM64
    // build from an x86_64 PC): the MinGW triple clang knows stands for the same ABI.
    if let Some(arch) = target_triple.strip_suffix("-pc-windows-gnullvm") {
        bindings = bindings.clang_arg(format!("--target={arch}-w64-windows-gnu"));
    }
    if ios {
        let clang_target = if ios_sim {
            format!("{target_arch}-apple-ios{ios_deploy}-simulator")
        } else {
            format!("{target_arch}-apple-ios{ios_deploy}")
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
                "NIGHTJAR_IOS_DEPS_DIR (or NIGHTJAR_FFMPEG_DIR) must be set when building for iOS; \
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
