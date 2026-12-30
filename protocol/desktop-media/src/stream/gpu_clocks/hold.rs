//! Optional stream-scoped amdgpu STANDARD profile, 2026-12-27. Inspired by Nonary's
//! moonlight-qt gpuperformancehold.cpp (Chase Payne and contributors, GPL-3.0).
//! Nightjar uses the mapped decoder's render node and leaves battery systems alone.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::media::{Hardware, VaapiNode, vaapi_node};
use nightjar_core::sdp::VIDEO_FORMAT_H265;
use nightjar_core::session::VideoSetup;

fn eligible(setup: &VideoSetup) -> bool {
    setup.format == VIDEO_FORMAT_H265
        && setup.chroma_packing == 0
        && setup.fps == 60
        && matches!((setup.width, setup.height), (2560, 1440) | (3840, 2160))
}

/// The environment's switch, else "AMD stable clocks" in the settings.
fn wanted(env: Option<bool>, setting: bool) -> bool {
    env.unwrap_or(setting)
}

/// Whether this computer can hold its clocks at all, so the settings offer it: an amdgpu render
/// node and no system battery. Read once, as neither changes while Nightjar runs.
pub fn offered() -> bool {
    static OFFERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFFERED.get_or_init(|| {
        offered_in(
            Path::new("/sys/class/drm"),
            Path::new("/sys/class/power_supply"),
        )
    })
}

fn offered_in(drm: &Path, supplies: &Path) -> bool {
    let amdgpu = |node: fs::DirEntry| {
        node.file_name().to_string_lossy().starts_with("renderD")
            && fs::read_link(node.path().join("device/driver"))
                .is_ok_and(|driver| driver.ends_with("amdgpu"))
    };
    check_power(supplies).is_ok()
        && fs::read_dir(drm).is_ok_and(|nodes| nodes.flatten().any(amdgpu))
}

/// Keep this on the session, never on a decoder the next connection can reuse.
pub(crate) fn start(setup: &VideoSetup, hardware: Hardware, setting: bool) -> Option<File> {
    let env = crate::stream::env_flag("NIGHTJAR_AMD_STABLE_CLOCKS");
    if !eligible(setup) || !wanted(env, setting) {
        return None;
    }
    let VaapiNode::Mapped(minor) = vaapi_node(hardware) else {
        eprintln!("nightjar: leaving GPU clocks unchanged, no mapped render node");
        return None;
    };
    match acquire(minor) {
        Ok(file) => {
            eprintln!("nightjar: holding amdgpu STANDARD on renderD{minor} for this stream");
            Some(file)
        }
        Err(why) => {
            eprintln!("nightjar: leaving GPU clocks unchanged on renderD{minor}: {why}");
            None
        }
    }
}

fn check_power(supplies: &Path) -> io::Result<()> {
    for entry in fs::read_dir(supplies)? {
        let path = entry?.path();
        if fs::read_to_string(path.join("type"))?.trim() == "Battery"
            && !fs::read_to_string(path.join("scope")).is_ok_and(|s| s.trim() == "Device")
        {
            return Err(io::Error::other("system battery present"));
        }
    }
    Ok(())
}

fn automatic(device: &Path) -> io::Result<()> {
    if !fs::read_link(device.join("driver"))?.ends_with("amdgpu") {
        return Err(io::Error::other("driver is not amdgpu"));
    }
    if fs::read_to_string(device.join("power_dpm_force_performance_level"))?.trim() != "auto" {
        return Err(io::Error::other("performance level already selected"));
    }
    Ok(())
}

fn acquire(minor: u32) -> io::Result<File> {
    check_power(Path::new("/sys/class/power_supply"))?;
    let node = format!("renderD{minor}");
    let sys = Path::new("/sys/class/drm").join(&node);
    let device = sys.join("device");
    automatic(&device)?;
    let file = File::options()
        .read(true)
        .write(true)
        .open(Path::new("/dev/dri").join(node))?;
    let dev = file.metadata()?.rdev();
    if fs::read_to_string(sys.join("dev"))?.trim()
        != format!("{}:{}", libc::major(dev), libc::minor(dev))
    {
        return Err(io::Error::other("render node changed"));
    }
    // A separate DRM file owns the context. Closing it unwinds even a failed verification.
    let id = context(&file, 1, 0, 0)?; // AMDGPU_CTX_OP_ALLOC_CTX, normal priority
    automatic(&device)?;
    context(&file, 6, 1, id)?; // SET_STABLE_PSTATE, STANDARD
    if context(&file, 5, 0, id)? & 0xf != 1 {
        return Err(io::Error::other("driver did not confirm STANDARD"));
    }
    Ok(file)
}

fn context(file: &File, op: u32, flags: u32, id: u32) -> io::Result<u32> {
    // amdgpu_drm.h: DRM_COMMAND_BASE + DRM_AMDGPU_CTX, union drm_amdgpu_ctx.
    // The allocation id and GET_STABLE_PSTATE flags both occupy the first output word.
    let mut args = [op, flags, id, 0];
    let request = libc::_IOWR::<[u32; 4]>(u32::from(b'd'), 0x42);
    // SAFETY: the live amdgpu file receives a writable 16-byte request for this synchronous ioctl.
    if unsafe { libc::ioctl(file.as_raw_fd(), request, args.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(args[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_measured_hevc_at_sixty() {
        let mut s = VideoSetup {
            format: VIDEO_FORMAT_H265,
            width: 2560,
            height: 1440,
            fps: 60,
            chroma_packing: 0,
            logical_width: 2560,
            logical_height: 1440,
            color_space: 1,
            color_range: 0,
        };
        assert!(eligible(&s));
        (s.width, s.height) = (3840, 2160);
        assert!(eligible(&s));
        s.fps = 120;
        assert!(!eligible(&s));
        s.fps = 60;
        s.chroma_packing = 1;
        assert!(!eligible(&s));
        s.chroma_packing = 0;
        s.format = nightjar_core::sdp::VIDEO_FORMAT_H264;
        assert!(!eligible(&s));
    }

    #[test]
    fn the_variable_wins_over_the_setting() {
        assert!(!wanted(None, false) && wanted(None, true));
        assert!(wanted(Some(true), false) && !wanted(Some(false), true));
    }

    #[test]
    fn offered_only_with_amdgpu_and_without_a_battery() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("nightjar-hold-offered-{}", std::process::id()));
        let (drm, supplies) = (dir.join("drm"), dir.join("power"));
        fs::create_dir_all(&supplies).unwrap();
        assert!(!offered_in(&drm, &supplies), "no graphics chip");
        let link = |node: &str, driver: &str| {
            let device = drm.join(node).join("device");
            fs::create_dir_all(&device).unwrap();
            std::os::unix::fs::symlink(driver, device.join("driver")).unwrap();
        };
        link("renderD128", "nvidia");
        link("card1", "amdgpu");
        assert!(!offered_in(&drm, &supplies), "another driver");
        link("renderD129", "amdgpu");
        assert!(offered_in(&drm, &supplies));
        let battery = supplies.join("BAT0");
        fs::create_dir(&battery).unwrap();
        fs::write(battery.join("type"), "Battery\n").unwrap();
        assert!(!offered_in(&drm, &supplies), "a handheld or laptop");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn respects_other_drivers_levels_and_batteries() {
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("nightjar-hold-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        assert!(check_power(&dir).is_ok());
        let supply = dir.join("BAT0");
        fs::create_dir(&supply).unwrap();
        assert!(check_power(&dir).is_err());
        fs::write(supply.join("type"), "Battery\n").unwrap();
        assert!(check_power(&dir).is_err());
        fs::write(supply.join("scope"), "Device\n").unwrap();
        assert!(check_power(&dir).is_ok());
        let driver = dir.join("driver");
        let level = dir.join("power_dpm_force_performance_level");
        fs::write(&level, "auto\n").unwrap();
        std::os::unix::fs::symlink("other", &driver).unwrap();
        assert!(automatic(&dir).is_err());
        fs::remove_file(&driver).unwrap();
        std::os::unix::fs::symlink("amdgpu", &driver).unwrap();
        assert!(automatic(&dir).is_ok());
        for selected in ["manual", "low", "profile_peak", ""] {
            fs::write(&level, selected).unwrap();
            assert!(automatic(&dir).is_err());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "requires an idle amdgpu desktop and NIGHTJAR_TEST_RENDER_MINOR"]
    fn context_close_restores_auto() {
        let minor = std::env::var("NIGHTJAR_TEST_RENDER_MINOR")
            .unwrap()
            .parse()
            .unwrap();
        let device = Path::new("/sys/class/drm").join(format!("renderD{minor}/device"));
        let hold = acquire(minor).unwrap();
        assert_eq!(
            fs::read_to_string(device.join("power_dpm_force_performance_level"))
                .unwrap()
                .trim(),
            "profile_standard"
        );
        drop(hold);
        for _ in 0..50 {
            if automatic(&device).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        automatic(&device).unwrap();
    }
}
