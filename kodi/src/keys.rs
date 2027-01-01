//! Keyboards, mice and remotes read from `/dev/input/event*` with `EVIOCGRAB` ownership.
//!
//! Ported from Punktfunk `clients/kodi/src/keys.rs` and `evdev_to_vk` from
//! `crates/core/punktfunk-core/src/input.rs` (MIT OR Apache-2.0, used under MIT).
//! Copyright (c) 2026 unom - Enrico Bühler
//! Changed by Rubylight, 2027-01-01: standalone zero-dependency module for `nightjar-kodi`
//! (never linked into iOS, iPadOS or Apple TV targets), explicit `grabbed` tracking and
//! `EVIOCGRAB(0)` release on `Drop`, `release_all()`, disconnect, panic unwind, and panic hook,
//! plus async-signal-safe `SIGTERM`/`SIGINT`/`SIGHUP`/`SIGQUIT` stop flag.
//!
//! Under `SIGKILL` or `panic = "abort"`, the Linux kernel's `evdev_release` automatically
//! releases every `EVIOCGRAB` held by the dying process when closing its file descriptors.

use std::ffi::{c_int, c_ulong};
use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::{AsRawFd as _, RawFd};
use std::os::unix::fs::{DirEntryExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

const O_NONBLOCK: i32 = 0x800;
const EVIOCGRAB: c_ulong = 0x4004_4590;

const SIGHUP: c_int = 1;
const SIGINT: c_int = 2;
const SIGQUIT: c_int = 3;
const SIGTERM: c_int = 15;

const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
const REL_WHEEL_HI_RES: u16 = 11;
const REL_HWHEEL_HI_RES: u16 = 12;
const KEY_ESC: u16 = 1;
const KEY_BACKSPACE: u16 = 14;
const KEY_ENTER: u16 = 28;
const KEY_A: u16 = 30;
const BTN_LEFT: u16 = 0x110;
const BTN_JOYSTICK: u16 = 0x120;
const BTN_GAMEPAD: u16 = 0x130;
const VK_RETURN: u8 = 0x0D;
/// One wheel detent in wire units (Windows `WHEEL_DELTA`).
const DETENT: i32 = 120;

/// How often newly plugged `/dev/input/event*` devices are rescanned.
const RESCAN: Duration = Duration::from_secs(2);

/// Maximum simultaneously grabbed event descriptors tracked for emergency panic release.
const MAX_GRABBED: usize = 32;

const EMPTY_FD: i32 = -1;
static GRABBED_FDS: [AtomicI32; MAX_GRABBED] = [const { AtomicI32::new(EMPTY_FD) }; MAX_GRABBED];
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static HANDLERS_INSTALLED: Once = Once::new();

unsafe extern "C" {
    #[link_name = "ioctl"]
    fn sys_ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    #[link_name = "signal"]
    fn sys_signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
}

extern "C" fn on_termination_signal(_sig: c_int) {
    STOP_REQUESTED.store(true, Ordering::Release);
}

/// Install async-signal-safe handlers for `SIGHUP`, `SIGINT`, `SIGQUIT` and `SIGTERM`, plus a
/// panic hook that calls [`release_registered_grabs`] before aborting or unwinding.
pub fn install_exit_handlers() {
    HANDLERS_INSTALLED.call_once(|| {
        for sig in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
            // SAFETY: `on_termination_signal` only executes an atomic store.
            unsafe {
                sys_signal(sig, on_termination_signal);
            }
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            release_registered_grabs();
            previous(info);
        }));
    });
}

/// Returns `true` after a termination signal requested a clean exit and grab release.
pub fn stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::Acquire)
}

/// Clear the stop flag (primarily for host unit tests).
pub fn clear_stop_requested() {
    STOP_REQUESTED.store(false, Ordering::Release);
}

fn register_grabbed_fd(fd: RawFd) {
    for slot in &GRABBED_FDS {
        if slot
            .compare_exchange(EMPTY_FD, fd, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return;
        }
    }
}

fn unregister_grabbed_fd(fd: RawFd) {
    for slot in &GRABBED_FDS {
        let _ = slot.compare_exchange(fd, EMPTY_FD, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Explicitly release `EVIOCGRAB` on every descriptor currently recorded in the global registry.
/// Safe to call more than once and from the panic hook.
pub fn release_registered_grabs() {
    for slot in &GRABBED_FDS {
        let fd = slot.swap(EMPTY_FD, Ordering::AcqRel);
        if fd >= 0 {
            // SAFETY: `EVIOCGRAB` takes its integer value directly (0 = release).
            unsafe {
                let _ = sys_ioctl(fd, EVIOCGRAB, 0 as c_int);
            }
        }
    }
}

/// Remote-specific navigation actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteKey {
    Back,
    Menu,
}

/// Normalized mouse event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Move,
    ButtonDown,
    ButtonUp,
    Scroll,
}

/// Normalized mouse event emitted by [`Keys::poll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub code: u32,
    pub x: i32,
    pub y: i32,
    pub time_us: u64,
}

/// Input event produced by keyboards, mice and TV remotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMouse {
    Key { vk: u8, down: bool, repeat: bool },
    Mouse(MouseEvent),
    Remote(RemoteKey),
}

/// Abstraction over `EVIOCGRAB` so grab/release lifecycle is testable without `/dev/input`.
pub trait GrabOps {
    fn grab(&self) -> io::Result<()>;
    fn ungrab(&self) -> io::Result<()>;
}

struct EvdevGrabOps {
    fd: RawFd,
}

impl GrabOps for EvdevGrabOps {
    fn grab(&self) -> io::Result<()> {
        // SAFETY: `EVIOCGRAB` takes its integer argument directly (1 = acquire).
        let rc = unsafe { sys_ioctl(self.fd, EVIOCGRAB, 1 as c_int) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        register_grabbed_fd(self.fd);
        Ok(())
    }

    fn ungrab(&self) -> io::Result<()> {
        unregister_grabbed_fd(self.fd);
        // SAFETY: `EVIOCGRAB` takes its integer argument directly (0 = release).
        let rc = unsafe { sys_ioctl(self.fd, EVIOCGRAB, 0 as c_int) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Polls all connected keyboard, mouse and remote evdev nodes and releases grabs on drop.
#[derive(Default)]
pub struct Keys {
    devices: Vec<Device>,
    seen: Vec<(PathBuf, u64)>,
    scanned: Option<Instant>,
}

impl Keys {
    /// Append queued input events since the previous call, rescanning `/dev/input` periodically.
    pub fn poll(&mut self, out: &mut Vec<KeyMouse>) {
        if stop_requested() {
            self.release_all();
            return;
        }
        if self.scanned.is_none_or(|at| at.elapsed() >= RESCAN) {
            self.scan();
            self.scanned = Some(Instant::now());
        }
        self.devices.retain_mut(|device| device.read(out));
    }

    /// Explicitly ungrab and close every open input device.
    pub fn release_all(&mut self) {
        self.devices.clear();
        self.seen.clear();
        self.scanned = None;
    }

    fn scan(&mut self) {
        let Ok(entries) = std::fs::read_dir("/dev/input") else {
            return;
        };
        let nodes: Vec<(PathBuf, u64)> = entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
            .map(|e| (e.path(), e.ino()))
            .collect();
        self.seen.retain(|node| nodes.contains(node));
        for node in nodes {
            if !self.seen.contains(&node) {
                self.devices.extend(Device::open(&node.0));
                self.seen.push(node);
            }
        }
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Guard owning exclusive `EVIOCGRAB` ownership for one device node and releasing it on drop.
pub struct GrabGuard<G: GrabOps> {
    ops: G,
    grabbed: bool,
}

impl<G: GrabOps> GrabGuard<G> {
    /// Acquire the grab through `ops`. If acquiring fails, `is_grabbed()` stays `false` and
    /// `ungrab()` will not be called on drop.
    pub fn acquire(ops: G) -> (Self, io::Result<()>) {
        let result = ops.grab();
        let grabbed = result.is_ok();
        (Self { ops, grabbed }, result)
    }

    /// Whether this guard currently owns an active grab.
    pub const fn is_grabbed(&self) -> bool {
        self.grabbed
    }

    /// Explicitly release the grab if currently held. Safe to call multiple times.
    pub fn release(&mut self) {
        if self.grabbed {
            self.grabbed = false;
            let _ = self.ops.ungrab();
        }
    }
}

impl<G: GrabOps> Drop for GrabGuard<G> {
    fn drop(&mut self) {
        self.release();
    }
}

struct Device {
    node: File,
    grab: Option<GrabGuard<EvdevGrabOps>>,
    remote: bool,
    fine_wheel: bool,
}

/// Kernel `struct input_event` layout on 64-bit Linux (`x86_64` and `aarch64`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawEvent {
    pub time_us: u64,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

pub const RAW_EVENT_BYTES: usize = 24;

impl RawEvent {
    /// Decode one 24-byte `struct input_event` in native endianness.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let i64_at = |at: usize| Some(i64::from_ne_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
        let u16_at = |at: usize| Some(u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
        Some(Self {
            time_us: (i64_at(0)? as u64)
                .saturating_mul(1_000_000)
                .saturating_add(i64_at(8)? as u64),
            kind: u16_at(16)?,
            code: u16_at(18)?,
            value: i32::from_ne_bytes(bytes.get(20..24)?.try_into().ok()?),
        })
    }
}

impl Device {
    fn open(path: &Path) -> Option<Self> {
        let node = File::options()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
            .ok()?;
        let keys = bits(&node, EV_KEY);
        let rel = bits(&node, EV_REL);
        let mouse = has(&keys, BTN_LEFT) && has(&rel, REL_X) && has(&rel, REL_Y);
        let pad = has(&keys, BTN_GAMEPAD) || has(&keys, BTN_JOYSTICK);
        if pad || !(mouse || has(&keys, KEY_ENTER)) {
            return None;
        }
        let (grab_guard, grab_res) = GrabGuard::acquire(EvdevGrabOps {
            fd: node.as_raw_fd(),
        });
        if let Err(err) = grab_res {
            eprintln!("nightjar-kodi: {} not grabbed: {err}", path.display());
        }
        Some(Self {
            remote: !has(&keys, KEY_A),
            fine_wheel: has(&rel, REL_WHEEL_HI_RES),
            grab: Some(grab_guard),
            node,
        })
    }

    fn read(&mut self, out: &mut Vec<KeyMouse>) -> bool {
        let mut buf = [0u8; RAW_EVENT_BYTES * 64];
        let mut moved = Moved::default();
        let alive = loop {
            match self.node.read(&mut buf) {
                Ok(0) => break false,
                Ok(n) => {
                    let (chunks, _) = buf[..n].as_chunks::<RAW_EVENT_BYTES>();
                    for raw in chunks.iter().filter_map(|chunk| RawEvent::read(chunk)) {
                        self.take(raw, &mut moved, out);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break e.kind() == io::ErrorKind::WouldBlock,
            }
        };
        moved.flush(out);
        if !alive && let Some(grab) = self.grab.as_mut() {
            grab.release();
        }
        alive
    }

    fn take(&self, raw: RawEvent, moved: &mut Moved, out: &mut Vec<KeyMouse>) {
        match (raw.kind, raw.code) {
            (EV_KEY, code) => {
                moved.flush(out);
                out.extend(decode_key(code, raw.value, self.remote));
            }
            (EV_REL, REL_X) => moved.add(raw.value, 0, raw.time_us),
            (EV_REL, REL_Y) => moved.add(0, raw.value, raw.time_us),
            (EV_REL, REL_WHEEL) if !self.fine_wheel => out.push(scroll(0, raw.value * DETENT)),
            (EV_REL, REL_HWHEEL) if !self.fine_wheel => out.push(scroll(1, raw.value * DETENT)),
            (EV_REL, REL_WHEEL_HI_RES) => out.push(scroll(0, raw.value)),
            (EV_REL, REL_HWHEEL_HI_RES) => out.push(scroll(1, raw.value)),
            _ => {}
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(mut grab) = self.grab.take() {
            grab.release();
        }
    }
}

#[derive(Default)]
struct Moved {
    x: i32,
    y: i32,
    time_us: u64,
}

impl Moved {
    fn add(&mut self, x: i32, y: i32, time_us: u64) {
        self.x += x;
        self.y += y;
        self.time_us = time_us;
    }

    fn flush(&mut self, out: &mut Vec<KeyMouse>) {
        let moved = std::mem::take(self);
        if (moved.x, moved.y) != (0, 0) {
            out.push(KeyMouse::Mouse(MouseEvent {
                kind: MouseKind::Move,
                code: 0,
                x: moved.x,
                y: moved.y,
                time_us: moved.time_us,
            }));
        }
    }
}

fn scroll(axis: u32, amount: i32) -> KeyMouse {
    KeyMouse::Mouse(MouseEvent {
        kind: MouseKind::Scroll,
        code: axis,
        x: amount,
        y: 0,
        time_us: 0,
    })
}

/// Translate one evdev `EV_KEY` event (`value`: 0=up, 1=down, 2=repeat) into a [`KeyMouse`].
pub fn decode_key(code: u16, value: i32, remote: bool) -> Option<KeyMouse> {
    let vk = match code {
        0x110..=0x114 => {
            let button = [1, 3, 2, 4, 5][usize::from(code - BTN_LEFT)];
            let kind = if value == 0 {
                MouseKind::ButtonUp
            } else {
                MouseKind::ButtonDown
            };
            return Some(KeyMouse::Mouse(MouseEvent {
                kind,
                code: button,
                x: 0,
                y: 0,
                time_us: 0,
            }));
        }
        // KEY_BACK, KEY_EXIT
        158 | 174 => return (value == 1).then_some(KeyMouse::Remote(RemoteKey::Back)),
        KEY_ESC | KEY_BACKSPACE if remote => {
            return (value == 1).then_some(KeyMouse::Remote(RemoteKey::Back));
        }
        // KEY_MENU, KEY_HOMEPAGE, KEY_INFO, KEY_CONTEXT_MENU
        139 | 172 | 358 | 438 => {
            return (value == 1).then_some(KeyMouse::Remote(RemoteKey::Menu));
        }
        // KEY_OK, KEY_SELECT
        352 | 353 => VK_RETURN,
        _ => evdev_to_vk(code)?,
    };
    Some(KeyMouse::Key {
        vk,
        down: value != 0,
        repeat: value == 2,
    })
}

/// Linux evdev key code to US-positional Windows virtual-key code.
pub fn evdev_to_vk(evdev: u16) -> Option<u8> {
    Some(match evdev {
        14 => 0x08,  // KEY_BACKSPACE
        15 => 0x09,  // KEY_TAB
        28 => 0x0D,  // KEY_ENTER
        119 => 0x13, // KEY_PAUSE
        58 => 0x14,  // KEY_CAPSLOCK
        1 => 0x1B,   // KEY_ESC
        57 => 0x20,  // KEY_SPACE
        104 => 0x21, // KEY_PAGEUP
        109 => 0x22, // KEY_PAGEDOWN
        107 => 0x23, // KEY_END
        102 => 0x24, // KEY_HOME
        105 => 0x25, // KEY_LEFT
        103 => 0x26, // KEY_UP
        106 => 0x27, // KEY_RIGHT
        108 => 0x28, // KEY_DOWN
        99 => 0x2C,  // KEY_SYSRQ
        110 => 0x2D, // KEY_INSERT
        111 => 0x2E, // KEY_DELETE
        11 => 0x30,
        2 => 0x31,
        3 => 0x32,
        4 => 0x33,
        5 => 0x34,
        6 => 0x35,
        7 => 0x36,
        8 => 0x37,
        9 => 0x38,
        10 => 0x39,
        30 => 0x41,
        48 => 0x42,
        46 => 0x43,
        32 => 0x44,
        18 => 0x45,
        33 => 0x46,
        34 => 0x47,
        35 => 0x48,
        23 => 0x49,
        36 => 0x4A,
        37 => 0x4B,
        38 => 0x4C,
        50 => 0x4D,
        49 => 0x4E,
        24 => 0x4F,
        25 => 0x50,
        16 => 0x51,
        19 => 0x52,
        31 => 0x53,
        20 => 0x54,
        22 => 0x55,
        47 => 0x56,
        17 => 0x57,
        45 => 0x58,
        21 => 0x59,
        44 => 0x5A,
        125 => 0x5B,
        126 => 0x5C,
        127 => 0x5D,
        82 => 0x60,
        79 => 0x61,
        80 => 0x62,
        81 => 0x63,
        75 => 0x64,
        76 => 0x65,
        77 => 0x66,
        71 => 0x67,
        72 => 0x68,
        73 => 0x69,
        55 => 0x6A,
        78 => 0x6B,
        96 => 0x6C,
        74 => 0x6D,
        83 => 0x6E,
        98 => 0x6F,
        59 => 0x70,
        60 => 0x71,
        61 => 0x72,
        62 => 0x73,
        63 => 0x74,
        64 => 0x75,
        65 => 0x76,
        66 => 0x77,
        67 => 0x78,
        68 => 0x79,
        87 => 0x7A,
        88 => 0x7B,
        69 => 0x90,
        70 => 0x91,
        42 => 0xA0,
        54 => 0xA1,
        29 => 0xA2,
        97 => 0xA3,
        56 => 0xA4,
        100 => 0xA5,
        39 => 0xBA,
        13 => 0xBB,
        51 => 0xBC,
        12 => 0xBD,
        52 => 0xBE,
        53 => 0xBF,
        41 => 0xC0,
        26 => 0xDB,
        43 => 0xDC,
        27 => 0xDD,
        40 => 0xDE,
        86 => 0xE2,
        122 => 0x15,
        123 => 0x19,
        92 => 0x1C,
        94 => 0x1D,
        93 => 0xF2,
        85 => 0xF3,
        89 => 0xC1,
        121 => 0xC2,
        124 => 0xE1,
        _ => return None,
    })
}

fn bits(node: &File, kind: u16) -> [u8; 96] {
    let mut bits = [0u8; 96];
    let request = 2u32 << 30 | (bits.len() as u32) << 16 | 0x45 << 8 | (0x20 + u32::from(kind));
    // SAFETY: `request` encodes the exact length of `bits`.
    unsafe {
        let _ = sys_ioctl(node.as_raw_fd(), request as c_ulong, bits.as_mut_ptr());
    }
    bits
}

fn has(bits: &[u8; 96], code: u16) -> bool {
    bits[usize::from(code / 8)] & (1 << (code % 8)) != 0
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    struct FakeGrab {
        grabs: Rc<Cell<usize>>,
        ungrabs: Rc<Cell<usize>>,
        fail_grab: bool,
        fail_ungrab: bool,
    }

    impl GrabOps for FakeGrab {
        fn grab(&self) -> io::Result<()> {
            self.grabs.set(self.grabs.get() + 1);
            if self.fail_grab {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                Ok(())
            }
        }

        fn ungrab(&self) -> io::Result<()> {
            self.ungrabs.set(self.ungrabs.get() + 1);
            if self.fail_ungrab {
                Err(io::Error::from(io::ErrorKind::BrokenPipe))
            } else {
                Ok(())
            }
        }
    }

    fn device() -> Device {
        Device {
            node: File::open("/dev/null").unwrap(),
            grab: None,
            remote: false,
            fine_wheel: false,
        }
    }

    fn raw(kind: u16, code: u16, value: i32) -> RawEvent {
        RawEvent {
            time_us: 1_000,
            kind,
            code,
            value,
        }
    }

    #[test]
    fn a_remotes_escape_is_back_and_a_keyboards_is_escape() {
        let back = Some(KeyMouse::Remote(RemoteKey::Back));
        assert_eq!(decode_key(KEY_ESC, 1, true), back);
        assert_eq!(decode_key(KEY_ESC, 0, true), None);
        assert_eq!(
            decode_key(KEY_ESC, 1, false),
            Some(KeyMouse::Key {
                vk: 0x1B,
                down: true,
                repeat: false,
            })
        );
        assert_eq!(decode_key(158, 1, false), back);
        assert_eq!(
            decode_key(139, 1, true),
            Some(KeyMouse::Remote(RemoteKey::Menu))
        );
    }

    #[test]
    fn a_remotes_ok_is_enter_and_repeats() {
        let enter = |down, repeat| {
            Some(KeyMouse::Key {
                vk: VK_RETURN,
                down,
                repeat,
            })
        };
        assert_eq!(decode_key(352, 1, true), enter(true, false));
        assert_eq!(decode_key(352, 2, true), enter(true, true));
        assert_eq!(decode_key(352, 0, true), enter(false, false));
    }

    #[test]
    fn motion_adds_up_and_goes_out_before_a_click() {
        let (device, mut moved, mut out) = (device(), Moved::default(), Vec::new());
        for r in [
            raw(EV_REL, REL_X, 3),
            raw(EV_REL, REL_Y, -2),
            raw(EV_REL, REL_X, 4),
            raw(EV_KEY, BTN_LEFT, 1),
            raw(EV_REL, REL_WHEEL, -1),
        ] {
            device.take(r, &mut moved, &mut out);
        }
        moved.flush(&mut out);
        assert_eq!(
            out,
            [
                KeyMouse::Mouse(MouseEvent {
                    kind: MouseKind::Move,
                    code: 0,
                    x: 7,
                    y: -2,
                    time_us: 1_000,
                }),
                KeyMouse::Mouse(MouseEvent {
                    kind: MouseKind::ButtonDown,
                    code: 1,
                    x: 0,
                    y: 0,
                    time_us: 0,
                }),
                scroll(0, -DETENT),
            ]
        );
    }

    #[test]
    fn an_event_is_read_as_the_kernel_lays_it_out() {
        let mut bytes = Vec::new();
        bytes.extend(5i64.to_ne_bytes());
        bytes.extend(7i64.to_ne_bytes());
        bytes.extend(EV_KEY.to_ne_bytes());
        bytes.extend(KEY_ENTER.to_ne_bytes());
        bytes.extend(1i32.to_ne_bytes());
        assert_eq!(bytes.len(), RAW_EVENT_BYTES);
        let ev = RawEvent::read(&bytes).unwrap();
        assert_eq!((ev.time_us, ev.code, ev.value), (5_000_007, 28, 1));
    }

    #[test]
    fn grab_is_released_once_on_drop_and_explicit_release() {
        let grabs = Rc::new(Cell::new(0));
        let ungrabs = Rc::new(Cell::new(0));
        {
            let (mut guard, res) = GrabGuard::acquire(FakeGrab {
                grabs: grabs.clone(),
                ungrabs: ungrabs.clone(),
                fail_grab: false,
                fail_ungrab: false,
            });
            assert!(res.is_ok() && guard.is_grabbed());
            guard.release();
            assert!(!guard.is_grabbed());
            guard.release();
        }
        assert_eq!((grabs.get(), ungrabs.get()), (1, 1));
    }

    #[test]
    fn grab_is_released_on_panic_unwind() {
        let grabs = Rc::new(Cell::new(0));
        let ungrabs = Rc::new(Cell::new(0));
        let (g, u) = (grabs.clone(), ungrabs.clone());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (_guard, res) = GrabGuard::acquire(FakeGrab {
                grabs: g,
                ungrabs: u,
                fail_grab: false,
                fail_ungrab: false,
            });
            assert!(res.is_ok());
            panic!("simulated crash");
        }));
        assert!(result.is_err());
        assert_eq!((grabs.get(), ungrabs.get()), (1, 1));
    }

    #[test]
    fn failed_grab_does_not_ungrab_and_failed_ungrab_does_not_panic() {
        let grabs = Rc::new(Cell::new(0));
        let ungrabs = Rc::new(Cell::new(0));
        {
            let (guard, res) = GrabGuard::acquire(FakeGrab {
                grabs: grabs.clone(),
                ungrabs: ungrabs.clone(),
                fail_grab: true,
                fail_ungrab: false,
            });
            assert!(res.is_err() && !guard.is_grabbed());
        }
        assert_eq!((grabs.get(), ungrabs.get()), (1, 0));

        let grabs2 = Rc::new(Cell::new(0));
        let ungrabs2 = Rc::new(Cell::new(0));
        {
            let (guard, res) = GrabGuard::acquire(FakeGrab {
                grabs: grabs2.clone(),
                ungrabs: ungrabs2.clone(),
                fail_grab: false,
                fail_ungrab: true,
            });
            assert!(res.is_ok() && guard.is_grabbed());
        }
        assert_eq!((grabs2.get(), ungrabs2.get()), (1, 1));
    }

    #[test]
    fn stop_signal_flag_triggers_release_all_in_poll() {
        clear_stop_requested();
        let mut keys = Keys::default();
        keys.seen.push((PathBuf::from("/dev/input/event0"), 42));
        on_termination_signal(SIGTERM);
        assert!(stop_requested());
        let mut out = Vec::new();
        keys.poll(&mut out);
        assert!(keys.seen.is_empty());
        clear_stop_requested();
    }

    #[test]
    fn evdev_to_vk_maps_common_keys() {
        assert_eq!(evdev_to_vk(KEY_A), Some(0x41));
        assert_eq!(evdev_to_vk(KEY_ENTER), Some(0x0D));
        assert_eq!(evdev_to_vk(42), Some(0xA0)); // LSHIFT
        assert_eq!(evdev_to_vk(999), None);
    }
}
