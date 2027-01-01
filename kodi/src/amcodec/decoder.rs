//! The Amlogic decoder port, picture relay and video plane settings.
//!
//! Ported from Punktfunk `crates/codec/pf-amcodec/src/decoder.rs` and
//! `crates/codec/pf-v4l2dec/src/uapi.rs` (MIT OR Apache-2.0, used under MIT).
//! Copyright (c) 2026 unom - Enrico Bühler
//! Changed by Rubylight, 2027-01-01: removed external crate dependencies (libc, pf-bitstream,
//! pf-v4l2dec), added explicit `multi_slice_guard` defaulting to `true` (TV-stick kernel-panic
//! guard), made `Knobs` testable on temp sysfs paths, and hooked optional `HevcRecoder`.

use std::borrow::Cow;
use std::ffi::{c_int, c_ulong};
use std::fs::File;
use std::io::{Error, ErrorKind, Result, Write as _};
use std::os::fd::{AsRawFd as _, RawFd};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Codec;
use super::hevc::{HevcRecoder, enforce_single_slice_guard};
use super::profile::{Caps, parse_profile};

const O_NONBLOCK: i32 = 0x800;
const O_WRONLY: i32 = 1;
const O_RDWR: i32 = 2;
const POLLIN: i16 = 1;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    #[link_name = "ioctl"]
    fn sys_ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    #[link_name = "poll"]
    fn sys_poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}

/// `amvdec_ioc.h`, the same on the 4.9 and 5.15 kernels.
mod ioc {
    pub const SYSINFO: u32 = 0x4004_530a;
    pub const TSTAMP_US64: u32 = 0x4004_5395;
    /// `AMSTREAM_IOC_SET` over [`super::Parm`].
    pub const SET: u32 = 0x4010_53c2;
    pub const SET_VFORMAT: u32 = 0x105;
    pub const PORT_INIT: u32 = 0x111;
    pub const SET_FRAME_BASE_PATH: u32 = 0x174;
    /// On `/dev/amvideo`, with the value itself as the argument.
    pub const TRICKMODE: u32 = 0x4004_5312;
}

/// `FRAME_BASE_PATH_AMLVIDEO_AMVIDEO`: decoder -> relay node -> video plane.
const PATH_RELAY_TO_PLANE: u64 = 1;
/// `SYNC_OUTSIDE`: driver runs no A/V sync of its own.
const SYNC_OUTSIDE: u64 = 0x02;
/// `NO_POC_REORDER` (H.264 only; HEVC reads this bit as I-frames only).
const SHOW_IN_DECODE_ORDER: u64 = 0x08;
/// Maximum wait for a full input queue before reporting `WouldBlock`.
const FEED_WAIT: Duration = Duration::from_millis(100);

/// `VIDIOC_QBUF` (`_IOWR('V', 15, struct v4l2_buffer)`) on 64-bit Linux.
pub const VIDIOC_QBUF: u32 = 0xC058_560F;
/// `VIDIOC_DQBUF` (`_IOWR('V', 17, struct v4l2_buffer)`) on 64-bit Linux.
pub const VIDIOC_DQBUF: u32 = 0xC058_5611;

/// `struct v4l2_timecode`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct V4l2Timecode {
    pub type_: u32,
    pub flags: u32,
    pub frames: u8,
    pub seconds: u8,
    pub minutes: u8,
    pub hours: u8,
    pub userbits: [u8; 4],
}

/// `struct v4l2_buffer` for 64-bit little-endian Linux (`x86_64`, `aarch64`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct V4l2Buffer {
    pub index: u32,
    pub type_: u32,
    pub bytesused: u32,
    pub flags: u32,
    pub field: u32,
    pub pad: u32,
    pub timestamp_sec: i64,
    pub timestamp_usec: i64,
    pub timecode: V4l2Timecode,
    pub sequence: u32,
    pub memory: u32,
    pub m: u64,
    pub length: u32,
    pub reserved2: u32,
    pub request_fd: i32,
}

/// `struct am_ioctl_parm`.
#[repr(C)]
struct Parm {
    data: u64,
    cmd: u32,
    reserved: u32,
}

/// `struct dec_sysinfo` as a 64-bit program lays it out.
#[repr(C)]
#[derive(Default)]
struct Sysinfo {
    format: u32,
    width: u32,
    height: u32,
    /// One picture's time in 1/96000 s.
    rate: u32,
    extra: u32,
    status: u32,
    ratio: u32,
    pad: u32,
    param: u64,
    ratio64: u64,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Parm>() == 16);
    assert!(size_of::<Sysinfo>() == 48);
    assert!(std::mem::offset_of!(Sysinfo, param) == 32);
    assert!(size_of::<V4l2Buffer>() == 88);
    assert!(std::mem::offset_of!(V4l2Buffer, timestamp_sec) == 24);
    assert!(std::mem::offset_of!(V4l2Buffer, m) == 64);
    assert!(std::mem::offset_of!(V4l2Buffer, length) == 72);
};

/// Parameters passed to [`Decoder::open`].
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Reject multi-slice HEVC pictures that can panic Amlogic TV-stick kernels.
    /// Defaults to `true` via [`Config::new`].
    pub multi_slice_guard: bool,
}

impl Config {
    /// Construct a decoder config with the TV-stick multi-slice kernel-panic guard enabled.
    pub const fn new(codec: Codec, width: u32, height: u32, fps: u32) -> Self {
        Self {
            codec,
            width,
            height,
            fps,
            multi_slice_guard: true,
        }
    }
}

/// Where the picture sits on the output, in output pixels. Edges past the output are cropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Format a [`Rect`] as `/sys/class/video/axis` coordinates (`x0 y0 x1 y1`).
pub fn axis(r: Rect) -> String {
    format!(
        "{} {} {} {}",
        r.x,
        r.y,
        r.x + r.width - 1,
        r.y + r.height - 1
    )
}

/// The codecs this box decodes. Empty where the SoC is not Amlogic's.
pub fn caps() -> Caps {
    std::fs::read_to_string("/sys/class/amstream/vcodec_profile")
        .map(|text| parse_profile(&text))
        .unwrap_or_default()
}

/// Moves the picture on the output plane.
pub fn place(at: Rect) -> Result<()> {
    std::fs::write("/sys/class/video/axis", axis(at))
}

/// One open decoder whose pictures go to the video plane. Dropping it closes the port and
/// restores the saved plane settings.
pub struct Decoder {
    config: Config,
    /// `None` only while [`Self::reset`] swaps ports.
    port: Option<File>,
    recoder: Option<Box<dyn HevcRecoder>>,
    relay: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    /// Last: dropped after the port and relay thread have stopped.
    _knobs: Knobs,
}

impl Decoder {
    /// Opens the port and shows the plane. `on_picture` runs on the relay thread for each
    /// decoded picture with the microsecond timestamp it was fed under.
    pub fn open(
        config: Config,
        rect: Rect,
        recoder: Option<Box<dyn HevcRecoder>>,
        on_picture: impl FnMut(u64) + Send + 'static,
    ) -> Result<Self> {
        let axis_value = axis(rect);
        let knobs = Knobs::set(&[
            ("/sys/class/tsync/enable", "0"),
            ("/sys/class/video/freerun_mode", "1"),
            ("/sys/class/video/screen_mode", "1"),
            ("/sys/class/video/axis", &axis_value),
            ("/sys/class/video/disable_video", "0"),
        ]);
        let port = open_port(&config)?;
        let plane = open("/dev/amvideo", O_RDWR)?;
        // SAFETY: argument is an integer value, not a pointer.
        check(unsafe { sys_ioctl(plane.as_raw_fd(), ioc::TRICKMODE as c_ulong, 0 as c_int) })?;
        let node = open("/dev/video10", O_RDWR)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let relay = std::thread::Builder::new()
            .name("amvideo-relay".into())
            .spawn(move || relay(&node, &stopped, on_picture))?;
        Ok(Self {
            config,
            port: Some(port),
            recoder,
            relay: Some(relay),
            stop,
            _knobs: knobs,
        })
    }

    /// Validate and optionally recode an HEVC access unit before sending it to the port.
    /// The multi-slice TV-stick kernel-panic guard runs first whenever enabled (default: `true`).
    pub fn prepare_au<'a>(&mut self, au: &'a [u8]) -> Result<Cow<'a, [u8]>> {
        if self.config.codec == Codec::H265 {
            if self.config.multi_slice_guard {
                enforce_single_slice_guard(au)?;
            }
            if let Some(recoder) = self.recoder.as_mut() {
                return recoder.recode(au).ok_or_else(|| {
                    Error::new(
                        ErrorKind::InvalidData,
                        "HEVC reference sets could not be recoded",
                    )
                });
            }
        }
        Ok(Cow::Borrowed(au))
    }

    /// Hand one whole access unit to the decoder. `pts_us` must be non-zero to track it back.
    pub fn feed(&mut self, au: &[u8], pts_us: u64) -> Result<()> {
        let au = self.prepare_au(au)?;
        let mut port = self.port.as_ref().ok_or(ErrorKind::NotConnected)?;
        ioctl(port.as_raw_fd(), ioc::TSTAMP_US64, &mut { pts_us })?;
        let deadline = Instant::now() + FEED_WAIT;
        let mut rest = &*au;
        while !rest.is_empty() {
            match port.write(rest) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => rest = &rest[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Reopen the decoder port. The next access unit must be a keyframe.
    pub fn reset(&mut self) -> Result<()> {
        self.port = None;
        self.port = Some(open_port(&self.config)?);
        if let Some(recoder) = self.recoder.as_mut() {
            recoder.reset();
        }
        Ok(())
    }

    /// `true` once when a keyframe is due to avoid POC wrap in the attached recoder.
    pub fn keyframe_due(&mut self) -> bool {
        self.recoder
            .as_mut()
            .is_some_and(|recoder| recoder.refresh_due())
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.port = None;
        self.stop.store(true, Ordering::Relaxed);
        if let Some(relay) = self.relay.take() {
            let _ = relay.join();
        }
    }
}

fn open_port(config: &Config) -> Result<File> {
    let (vformat, format, path) = match config.codec {
        Codec::H264 => (2, 4, "/dev/amstream_vframe"),
        Codec::H265 => (11, 15, "/dev/amstream_hevc_frame"),
        Codec::Av1 => (16, 18, "/dev/amstream_hevc_frame"),
    };
    let port = open(path, O_WRONLY)?;
    let fd = port.as_raw_fd();
    set(fd, ioc::SET_VFORMAT, vformat)?;
    set(fd, ioc::SET_FRAME_BASE_PATH, PATH_RELAY_TO_PLANE)?;
    let low_delay = match config.codec {
        Codec::H264 => SHOW_IN_DECODE_ORDER,
        Codec::H265 | Codec::Av1 => 0,
    };
    let mut sysinfo = Sysinfo {
        format,
        width: config.width,
        height: config.height,
        rate: 96_000 / config.fps.max(1),
        param: SYNC_OUTSIDE | low_delay,
        ..Sysinfo::default()
    };
    ioctl(fd, ioc::SYSINFO, &mut sysinfo)?;
    set(fd, ioc::PORT_INIT, 0)?;
    Ok(port)
}

fn relay(node: &File, stop: &AtomicBool, mut on_picture: impl FnMut(u64)) {
    let fd = node.as_raw_fd();
    while !stop.load(Ordering::Relaxed) {
        let mut pfd = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid single pollfd entry.
        if unsafe { sys_poll(&mut pfd, 1, 50) } <= 0 {
            continue;
        }
        let mut buf = V4l2Buffer {
            type_: 1, // V4L2_BUF_TYPE_VIDEO_CAPTURE
            ..V4l2Buffer::default()
        };
        if ioctl(fd, VIDIOC_DQBUF, &mut buf).is_err() {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let pts_us = (buf.timestamp_sec as u64) << 32 | (buf.timestamp_usec as u64 & 0xffff_ffff);
        buf.flags = 0;
        let _ = ioctl(fd, VIDIOC_QBUF, &mut buf);
        on_picture(pts_us);
    }
}

/// Kernel sysfs settings changed for a stream and restored in reverse order on drop.
pub struct Knobs(Vec<(PathBuf, String)>);

impl Knobs {
    /// Save existing values (stripping `:legend` suffixes) and write new ones. Missing paths are
    /// skipped cleanly.
    pub fn set(values: &[(&str, &str)]) -> Self {
        Self::set_with_root(Path::new(""), values)
    }

    /// Variant prefixed with `root` for host unit tests against temporary directories.
    pub fn set_with_root(root: &Path, values: &[(&str, &str)]) -> Self {
        let mut saved = Vec::new();
        for (rel, value) in values {
            let path = if root.as_os_str().is_empty() {
                PathBuf::from(rel)
            } else {
                root.join(rel.trim_start_matches('/'))
            };
            let Ok(old) = std::fs::read_to_string(&path) else {
                continue;
            };
            let old = old.split(':').next().unwrap_or_default().trim();
            saved.push((path.clone(), old.to_owned()));
            let _ = std::fs::write(&path, value);
        }
        Self(saved)
    }
}

impl Drop for Knobs {
    fn drop(&mut self) {
        for (path, value) in self.0.iter().rev() {
            let _ = std::fs::write(path, value);
        }
    }
}

fn open(path: &str, access: i32) -> Result<File> {
    std::fs::OpenOptions::new()
        .read(access != O_WRONLY)
        .write(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .map_err(|e| Error::new(e.kind(), format!("open {path}: {e}")))
}

fn set(fd: RawFd, cmd: u32, data: u64) -> Result<()> {
    let mut parm = Parm {
        data,
        cmd,
        reserved: 0,
    };
    ioctl(fd, ioc::SET, &mut parm)
        .map_err(|e| Error::new(e.kind(), format!("decoder port setting {cmd:#x}: {e}")))
}

fn ioctl<T>(fd: RawFd, request: u32, arg: &mut T) -> Result<()> {
    loop {
        // SAFETY: `fd` is open and `arg` points to a live, properly sized struct for `request`.
        match check(unsafe { sys_ioctl(fd, request as c_ulong, std::ptr::from_mut(arg)) }) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            r => return r,
        }
    }
}

fn check(r: c_int) -> Result<()> {
    if r < 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_slice_guard_is_on_by_default() {
        let cfg = Config::new(Codec::H265, 1920, 1080, 60);
        assert!(cfg.multi_slice_guard);

        let multi_slice = [0, 0, 0, 1, 1 << 1, 1, 0xaa, 0, 0, 1, 1 << 1, 1, 0xbb];
        let mut decoder = Decoder {
            config: cfg,
            port: None,
            recoder: None,
            relay: None,
            stop: Arc::new(AtomicBool::new(true)),
            _knobs: Knobs(Vec::new()),
        };
        let err = decoder
            .prepare_au(&multi_slice)
            .expect_err("default config must reject multi-slice HEVC");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn axis_formats_inclusive_pixel_bounds() {
        assert_eq!(
            axis(Rect {
                x: 96,
                y: 0,
                width: 1728,
                height: 1080,
            }),
            "96 0 1823 1079"
        );
    }

    #[test]
    fn knobs_save_strip_legend_and_restore_on_drop() {
        let dir = std::env::temp_dir().join(format!("nightjar-amcodec-knobs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let screen = dir.join("sys/class/video/screen_mode");
        let axis_file = dir.join("sys/class/video/axis");
        std::fs::create_dir_all(screen.parent().expect("parent")).expect("mkdir");
        std::fs::write(&screen, "1:full stretch\n").expect("write screen");
        std::fs::write(&axis_file, "0 0 1919 1079").expect("write axis");

        {
            let _knobs = Knobs::set_with_root(
                &dir,
                &[
                    ("/sys/class/video/screen_mode", "0"),
                    ("/sys/class/video/axis", "10 10 100 100"),
                    ("/sys/class/video/missing_node", "1"),
                ],
            );
            assert_eq!(std::fs::read_to_string(&screen).unwrap(), "0");
            assert_eq!(std::fs::read_to_string(&axis_file).unwrap(), "10 10 100 100");
        }

        assert_eq!(std::fs::read_to_string(&screen).unwrap(), "1");
        assert_eq!(std::fs::read_to_string(&axis_file).unwrap(), "0 0 1919 1079");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v4l2_ioctl_codes_match_64bit_linux_abi() {
        assert_eq!(VIDIOC_QBUF, 0xC058_560F);
        assert_eq!(VIDIOC_DQBUF, 0xC058_5611);
    }
}
