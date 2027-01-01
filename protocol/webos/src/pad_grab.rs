//! Keeps the TV from acting on an Xbox Elite Series 2 while Nightjar is in front.
//!
//! webOS 26 takes this controller for a remote as well, so a press arrives a second time as a key
//! (moonlight-tv#356). `EVIOCGRAB` gives a device's events to one open file alone, so the TV gets
//! none. Where SDL does not have the event node open, as on an LG C2, the node is opened and held
//! here. Where SDL reads the event node itself, the grab goes on SDL's own descriptor: on any other
//! it would take the controller from Nightjar too.

use std::collections::HashMap;
use std::ffi::{c_int, c_ulong};
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::logf;
use crate::usb_mouse::{EVIOCGRAB, ask, has, keys_down, open};

/// Vendor and product: on a cable, and over Bluetooth with the old and the new firmware.
// shortcut: only the controller whose doubled input is known; add others once they are tested.
const ELITE_2: [(u16, u16); 3] = [(0x045e, 0x0b00), (0x045e, 0x0b05), (0x045e, 0x0b22)];

const NODES: &str = "/sys/class/input";
/// A controller's further nodes may appear a little after SDL reports it.
const SETTLE: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_millis(100);

/// `BTN_SOUTH` up to the sticks' buttons. No other key counts as held: the controller reports
/// `KEY_UNKNOWN` as down for as long as it is connected.
const BUTTONS: std::ops::Range<usize> = 0x130..0x140;

const EVIOCGABS: c_ulong = 0x40;
/// The left stick and the D-pad, which the TV turns into arrow keys.
const ARROW_AXES: [c_ulong; 4] = [0x00, 0x01, 0x10, 0x11];

pub fn doubled_by_tv(vendor: u16, product: u16) -> bool {
    ELITE_2.contains(&(vendor, product))
}

enum Node {
    /// Grabbed on SDL's descriptor.
    Sdl,
    /// Grabbed on a file of our own; closing it gives the node back.
    Own { _file: File },
    /// The kernel refused; it stays with the TV.
    Refused,
}

#[derive(Default)]
pub struct PadGrab {
    /// The controllers the nodes were taken for, by SDL instance id.
    pads: Vec<i32>,
    nodes: HashMap<String, Node>,
    /// Set while nodes may still be missing.
    looking: Option<Looking>,
}

struct Looking {
    settled_at: Instant,
    next: Instant,
}

impl PadGrab {
    /// Called on every pass of the main loop, the thread SDL opens and closes controllers on, so a
    /// descriptor found here is still SDL's when it is used. No `pads`: all goes back to the TV.
    pub fn follow(&mut self, pads: Vec<i32>, now: Instant) {
        if pads != self.pads {
            self.release();
            self.looking = (!pads.is_empty()).then_some(Looking {
                settled_at: now + SETTLE,
                next: now,
            });
            self.pads = pads;
        }
        let Some(looking) = self.looking.as_mut().filter(|l| now >= l.next) else {
            return;
        };
        looking.next = now + LOOK;
        let settled = now >= looking.settled_at;
        match self.take() {
            Ok(held) if held || !settled => {}
            Ok(_) => self.looking = None,
            Err(e) => {
                logf!("controller grab: the TV keeps the controller: {e}");
                self.looking = None;
            }
        }
    }

    /// Takes what is new; true when a node has to wait for a button to be let go. The TV must see
    /// the release of a press it saw, or it repeats that key for good.
    fn take(&mut self) -> io::Result<bool> {
        let mut held = false;
        for node in elite_nodes(Path::new(NODES))? {
            if self.nodes.contains_key(&node) {
                continue;
            }
            // Without this list a grab might cut SDL off, so an error ends it here.
            let sdl = descriptors_of(Path::new(&format!("/dev/input/{node}")))?;
            let taken = match sdl.first() {
                Some(&fd) => {
                    // SAFETY: SDL's open descriptor; only this thread closes it, and not in here.
                    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
                    take_node(&fd).map(|done| done.then_some(Node::Sdl))
                }
                None => open(&node)
                    .and_then(|file| Ok(take_node(&file)?.then_some(Node::Own { _file: file }))),
            };
            match taken {
                Ok(None) => held = true,
                Ok(Some(taken)) => {
                    let whose = if matches!(taken, Node::Sdl) {
                        "SDL's"
                    } else {
                        "our own"
                    };
                    logf!("controller grab: {node} is Nightjar's alone ({whose} descriptor)");
                    self.nodes.insert(node, taken);
                }
                Err(e) => {
                    logf!("controller grab: the TV keeps {node}: {e}");
                    self.nodes.insert(node, Node::Refused);
                }
            }
        }
        Ok(held)
    }

    fn release(&mut self) {
        for (node, taken) in self.nodes.drain() {
            if !matches!(taken, Node::Sdl) {
                continue;
            }
            // Looked up again: SDL has closed it when the controller is gone.
            let fds = descriptors_of(Path::new(&format!("/dev/input/{node}"))).unwrap_or_default();
            for fd in fds {
                let _ = grab(fd, false);
            }
            logf!("controller grab: {node} goes back to the TV");
        }
    }
}

/// Grabs one node, or returns false while something on it is held.
fn take_node(file: &impl AsRawFd) -> io::Result<bool> {
    let down = keys_down(file);
    if BUTTONS.into_iter().any(|button| has(&down, button))
        || ARROW_AXES
            .iter()
            .any(|&axis| off_centre(&axis_state(file, axis)))
    {
        return Ok(false);
    }
    grab(file.as_raw_fd(), true)?;
    Ok(true)
}

fn grab(fd: RawFd, on: bool) -> io::Result<()> {
    // SAFETY: EVIOCGRAB takes a plain int; on a descriptor of another kind it only fails.
    if unsafe { libc::ioctl(fd, EVIOCGRAB as _, c_int::from(on)) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `input_absinfo`: value, minimum, maximum, and three more. All zero where the axis is missing.
fn axis_state(file: &impl AsRawFd, axis: c_ulong) -> [i32; 6] {
    let mut buf = [0u8; 24];
    ask(file, EVIOCGABS + axis, &mut buf);
    let mut state = [0; 6];
    for (value, bytes) in state.iter_mut().zip(buf.as_chunks().0) {
        *value = i32::from_ne_bytes(*bytes);
    }
    state
}

/// Further than half the way out.
fn off_centre(&[value, min, max, ..]: &[i32; 6]) -> bool {
    let [value, min, max] = [value, min, max].map(i64::from);
    (2 * value - min - max).abs() * 2 > max - min
}

/// The event nodes of every Elite Series 2. Read from sysfs: opening a node to ask takes the TV
/// tens of milliseconds.
fn elite_nodes(dir: &Path) -> io::Result<Vec<String>> {
    let id = |node: &str, part: &str| {
        let text = fs::read_to_string(dir.join(node).join("device/id").join(part)).ok()?;
        u16::from_str_radix(text.trim(), 16).ok()
    };
    Ok(fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|node| node.starts_with("event"))
        .filter(|node| {
            id(node, "vendor")
                .zip(id(node, "product"))
                .is_some_and(|(vendor, product)| doubled_by_tv(vendor, product))
        })
        .collect())
}

/// This process's descriptors on `path`, SDL's first: it opens controllers for writing too, for
/// the motors, while `usb_mouse` has a node open only to read what it is.
fn descriptors_of(path: &Path) -> io::Result<Vec<RawFd>> {
    let mut fds: Vec<RawFd> = fs::read_dir("/proc/self/fd")?
        .flatten()
        .filter(|e| fs::read_link(e.path()).is_ok_and(|to| to == path))
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    // SAFETY: F_GETFL only reads the descriptor's flags, and fails on a closed one.
    fds.sort_by_key(
        |&fd| unsafe { libc::fcntl(fd, libc::F_GETFL) } & libc::O_ACCMODE != libc::O_RDWR,
    );
    Ok(fds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nightjar-pad-grab-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn only_the_elite_2s_event_nodes_are_found() {
        let dir = folder("nodes");
        for (node, vendor, product) in [
            ("event0", "0001", "0001"),
            ("event11", "045e", "02fd"), // Xbox One S
            ("event12", "045e", "0b22"),
            ("event13", "045e", "0b22"), // its keyboard
            ("js7", "045e", "0b22"),
        ] {
            let id = dir.join(node).join("device/id");
            fs::create_dir_all(&id).unwrap();
            fs::write(id.join("vendor"), format!("{vendor}\n")).unwrap();
            fs::write(id.join("product"), format!("{product}\n")).unwrap();
        }
        fs::create_dir_all(dir.join("event14")).unwrap();
        let mut found = elite_nodes(&dir).unwrap();
        found.sort();
        assert_eq!(found, ["event12", "event13"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sdls_descriptor_comes_before_a_read_only_one() {
        let dir = folder("descriptors");
        let path = dir.join("event12");
        fs::write(&path, "").unwrap();
        let reader = File::open(&path).unwrap();
        let sdl = File::options().read(true).write(true).open(&path).unwrap();
        assert_eq!(
            descriptors_of(&path).unwrap(),
            [sdl.as_raw_fd(), reader.as_raw_fd()]
        );
        drop((reader, sdl));
        assert!(descriptors_of(&path).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stick_or_d_pad_held_over_waits() {
        // value, minimum, maximum
        let at = |value, min, max| off_centre(&[value, min, max, 0, 0, 0]);
        assert!(!at(0, -1, 1) && at(-1, -1, 1) && at(1, -1, 1));
        assert!(!at(32768, 0, 65535) && !at(36000, 0, 65535));
        assert!(at(0, 0, 65535) && at(60000, 0, 65535));
        assert!(!at(0, 0, 0), "an axis the node does not have");
    }

    #[test]
    fn it_looks_until_the_nodes_settled_and_again_for_another_controller() {
        let start = Instant::now();
        let mut grab = PadGrab::default();
        grab.follow(vec![], start);
        assert!(grab.looking.is_none());
        grab.follow(vec![3], start);
        assert!(grab.looking.is_some());
        grab.follow(vec![], start + LOOK);
        assert!(grab.looking.is_none() && grab.nodes.is_empty());
    }

    /// Needs root and /dev/uinput: a made-up Elite 2, read by "SDL" and by "the TV".
    #[test]
    #[ignore = "needs /dev/uinput"]
    fn the_tv_gets_nothing_while_sdl_still_does() {
        use std::io::{Read, Write};
        let mut pad = File::options().write(true).open("/dev/uinput").unwrap();
        let set = |nr: c_ulong, value: c_int| {
            // SAFETY: _IOW('U', nr, int) takes a plain int.
            assert!(
                unsafe {
                    libc::ioctl(
                        pad.as_raw_fd(),
                        ((1 << 30) | (4 << 16) | (0x55 << 8) | nr) as _,
                        value,
                    )
                } >= 0
            );
        };
        const SOUTH: u16 = 0x130;
        /// KEY_UNKNOWN, which a real Elite 2 reports as held for as long as it is connected.
        const STUCK: u16 = 240;
        set(100, 1); // EV_KEY
        set(101, SOUTH.into());
        set(101, STUCK.into());
        // uinput_user_dev: name[80], bustype, vendor, product, version, then ff and axis limits.
        let mut device = vec![0u8; 80 + 8 + 4 + 4 * 64 * 4];
        device[..7].copy_from_slice(b"Elite 2");
        for (at, value) in [(80, 5u16), (82, 0x045e), (84, 0x0b22), (86, 1)] {
            device[at..at + 2].copy_from_slice(&value.to_ne_bytes());
        }
        pad.write_all(&device).unwrap();
        // SAFETY: UI_DEV_CREATE takes no argument.
        assert!(unsafe { libc::ioctl(pad.as_raw_fd(), 0x5501 as _) } >= 0);
        std::thread::sleep(Duration::from_millis(500));

        let node = elite_nodes(Path::new(NODES))
            .unwrap()
            .pop()
            .expect("the node");
        let path = format!("/dev/input/{node}");
        let mut sdl = File::options().read(true).write(true).open(&path).unwrap();
        let mut tv = open(&node).unwrap();
        let fd = sdl.as_raw_fd();
        // SAFETY: as SDL does, on an open descriptor.
        unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) };
        let size = size_of::<libc::input_event>();
        let mut send = |code: u16, down: i32| {
            for (kind, code, value) in [(1u16, code, down), (0, 0, 0)] {
                let mut event = vec![0u8; size];
                event[size - 8..size - 6].copy_from_slice(&kind.to_ne_bytes());
                event[size - 6..size - 4].copy_from_slice(&code.to_ne_bytes());
                event[size - 4..].copy_from_slice(&value.to_ne_bytes());
                pad.write_all(&event).unwrap();
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        send(STUCK, 1);
        let mut press = |down: i32| send(SOUTH, down);
        let got = |file: &mut File| file.read(&mut [0u8; 4096]).is_ok_and(|n| n > 0);

        press(1);
        assert!(got(&mut sdl) && got(&mut tv), "both read it before");
        let start = Instant::now();
        let mut grab = PadGrab::default();
        grab.follow(vec![1], start);
        press(0);
        assert!(
            got(&mut sdl) && got(&mut tv),
            "held over: the TV sees the release"
        );

        // The TV's reader is this process's too; SDL's, open for writing, has to be chosen.
        grab.follow(vec![1], start + LOOK);
        press(1);
        assert!(got(&mut sdl), "SDL keeps the controller");
        assert!(!got(&mut tv), "the TV gets nothing");
        press(0);
        assert!(got(&mut sdl) && !got(&mut tv));

        grab.follow(vec![], start + 2 * LOOK);
        press(1);
        assert!(got(&mut sdl) && got(&mut tv), "given back");
    }
}
