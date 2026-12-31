//! The devices libusb has taken from their Linux drivers, written down while Nightjar has them.
//!
//! libusb puts the drivers back when it lets go of a device, but a Nightjar that was killed or
//! crashed never gets there: the kernel frees the interfaces and leaves them without a driver, so
//! the wheel does nothing on this computer until it is plugged in again. The next start finds the
//! record here and gives the drivers back.
//!
//! One small file per port, in Nightjar's config directory. A running Nightjar holds its files
//! locked, and the kernel drops the lock with the process, whatever ended it. A file is emptied,
//! never deleted: another Nightjar may be waiting for its lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::System;

const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";
/// How long an attach waits for a start that is just giving the same device back.
const LOCK_WAIT: Duration = Duration::from_secs(1);

/// A device and the interfaces of it that had a driver. `boot` and `devnum` make it this one
/// plugging in: a device plugged in again, or found at a boot, has its drivers already.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Record {
    boot: String,
    pub(super) busnum: u32,
    pub(super) devnum: u32,
    vendor: u16,
    product: u16,
    pub(super) interfaces: Vec<u8>,
}

impl Record {
    fn same_device(&self, other: &Self) -> bool {
        Self { interfaces: Vec::new(), ..self.clone() } == Self { interfaces: Vec::new(), ..other.clone() }
    }
}

/// A device Nightjar has, on record until this drops.
pub(crate) struct Taken {
    sysfs: PathBuf,
    busid: String,
    file: File,
    record: Record,
}

impl Drop for Taken {
    fn drop(&mut self) {
        settle(&self.sysfs, &self.busid, &self.record, &mut self.file);
    }
}

fn read(file: &mut File) -> Option<Record> {
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

fn write(file: &mut File, record: &Record) -> std::io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(&serde_json::to_vec(record)?)
}

/// The driver an interface of the active configuration has. `usbfs` is a program that uses it.
fn driver(sysfs: &Path, busid: &str, interface: u8) -> Option<String> {
    let configuration = std::fs::read_to_string(sysfs.join(busid).join("bConfigurationValue")).ok()?;
    let link = sysfs.join(format!("{busid}:{}.{interface}", configuration.trim())).join("driver");
    Some(std::fs::read_link(link).ok()?.file_name()?.to_string_lossy().into_owned())
}

fn has_its_driver(sysfs: &Path, busid: &str, interface: u8) -> bool {
    driver(sysfs, busid, interface).is_some_and(|name| name != "usbfs")
}

/// Forgets the device once every interface has a driver again, and says whether it has; until
/// then the next start looks.
fn settle(sysfs: &Path, busid: &str, record: &Record, file: &mut File) -> bool {
    let back = record.interfaces.iter().all(|&interface| has_its_driver(sysfs, busid, interface));
    if back { let _ = file.set_len(0); }
    back
}

impl System {
    /// The device plugged in at `busid` now, with the interfaces that have a driver.
    fn record_of(&self, busid: &str) -> Option<Record> {
        let device = self.describe(busid)?;
        Some(Record {
            boot: std::fs::read_to_string(BOOT_ID).ok()?.trim().to_owned(),
            busnum: device.busnum,
            devnum: device.devnum,
            vendor: device.vendor,
            product: device.product,
            interfaces: (0..=u8::MAX).filter(|&interface| has_its_driver(&self.sysfs, busid, interface)).collect(),
        })
    }

    /// Puts the device at `busid` on record in `dir`, before libusb takes it. None when it can't
    /// be, which is no reason not to use the device.
    pub(super) fn note_taken(&self, dir: &Path, busid: &str) -> Option<Taken> {
        self.describe(busid)?;
        let noted = (|| {
            std::fs::create_dir_all(dir)?;
            let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(busid))?;
            let deadline = Instant::now() + LOCK_WAIT;
            while let Err(e) = file.try_lock() {
                match e {
                    TryLockError::WouldBlock if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                    e => return Err(e.into()),
                }
            }
            // Read only now: whoever had the lock was giving the drivers back.
            let mut record = self.record_of(busid).ok_or(std::io::ErrorKind::NotFound)?;
            // Left by a Nightjar that was killed, and taken again before a start gave it back.
            if let Some(left) = read(&mut file).filter(|left| left.same_device(&record)) {
                record.interfaces.extend(left.interfaces);
                record.interfaces.sort_unstable();
                record.interfaces.dedup();
            }
            write(&mut file, &record)?;
            Ok::<_, std::io::Error>((file, record))
        })();
        match noted {
            Ok((file, record)) => Some(Taken { sysfs: self.sysfs.clone(), busid: busid.to_owned(), file, record }),
            Err(e) => {
                eprintln!("nightjar: USB {busid}: could not be put on record, so a crash would leave it without its driver: {e}");
                None
            }
        }
    }

    /// Has `attach` give the drivers back to every device on record in `dir` that no running
    /// Nightjar has and that is still plugged in as it was.
    pub(super) fn give_back_left(&self, dir: &Path, mut attach: impl FnMut(&str, &Record)) {
        let Ok(files) = std::fs::read_dir(dir) else { return };
        for entry in files.flatten() {
            let Ok(busid) = entry.file_name().into_string() else { continue };
            let Ok(mut file) = OpenOptions::new().read(true).write(true).open(entry.path()) else { continue };
            if file.try_lock().is_err() { continue; }
            let Some(left) = read(&mut file) else { continue };
            // usbip-host, or whatever else took the whole device since, keeps it.
            let usual = std::fs::read_link(self.sysfs.join(&busid).join("driver")).is_ok_and(|link| link.file_name().is_some_and(|name| name == "usb"));
            if !usual || !self.record_of(&busid).is_some_and(|now| now.same_device(&left)) {
                let _ = file.set_len(0);
                continue;
            }
            let without: Vec<u8> = left.interfaces.iter().copied().filter(|&interface| driver(&self.sysfs, &busid, interface).is_none()).collect();
            let tried = !without.is_empty();
            if tried { attach(&busid, &Record { interfaces: without, ..left.clone() }); }
            let back = settle(&self.sysfs, &busid, &left, &mut file);
            if tried {
                let how = if back { "back with its own driver" } else { "still not with its own driver on every interface" };
                eprintln!("nightjar: USB {busid}: left without a driver when Nightjar stopped unexpectedly; {how}");
            }
        }
    }
}

fn dir() -> Option<PathBuf> {
    crate::config::config_dir().ok().map(|dir| dir.join("usb-taken"))
}

/// [`System::note_taken`] on this computer.
pub(crate) fn note(busid: &str) -> Option<Taken> {
    System::real().note_taken(&dir()?, busid)
}

/// Gives back what a Nightjar that was killed or crashed left without a driver. Off the start's
/// path, and without a look at any USB device when nothing is on record.
pub fn give_back_in_background() {
    let Some(dir) = dir().filter(|dir| dir.is_dir()) else { return };
    let started = std::thread::Builder::new().name("usb-give-back".into()).spawn(move || {
        System::real().give_back_left(&dir, |busid, left| {
            if let Err(e) = attach(left) { eprintln!("nightjar: USB {busid}: could not be given back: {e}"); }
        });
    });
    if let Err(e) = started { eprintln!("nightjar: no thread to give USB devices back: {e}"); }
}

fn attach(left: &Record) -> rusb::Result<()> {
    use rusb::UsbContext;
    let devices = rusb::Context::new()?.devices()?;
    let device = devices.iter()
        .find(|d| (u32::from(d.bus_number()), u32::from(d.address())) == (left.busnum, left.devnum))
        .ok_or(rusb::Error::NoDevice)?;
    let handle = device.open()?;
    for &interface in &left.interfaces {
        match handle.attach_kernel_driver(interface) {
            // Busy: a driver that came back on an interface before took this one with it (sound,
            // a webcam, a serial port), or a program claimed it meanwhile.
            Ok(()) | Err(rusb::Error::Busy | rusb::Error::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
