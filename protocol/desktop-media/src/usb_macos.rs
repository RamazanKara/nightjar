//! The name macOS has for each USB device. libusb gives a device's ids and ports without opening
//! it, and its vendor and product strings only once it is open. macOS keeps the strings each
//! device reported when it was plugged in in the I/O Registry, so the picker reads them there,
//! without opening any device (as `usb_winusb` does on Windows and sysfs does on Linux).

/// One USB device in the I/O Registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub vid: u16,
    pub pid: u16,
    /// macOS's location id: the bus in the top byte, then one hub port per four bits from the
    /// controller down.
    pub location: u32,
    /// The vendor and product strings the device reported, None when it reported neither.
    pub name: Option<String>,
}

/// The location id of the device at `ports` on `bus`, as libusb numbers them on macOS: its bus is
/// the location id's top byte and its ports are the `PortNum` of each hub on the way down. None
/// for what a location id can't hold.
pub fn location(bus: u8, ports: &[u8]) -> Option<u32> {
    if ports.is_empty() || ports.len() > 6 || ports.iter().any(|port| !(1..=15).contains(port)) {
        return None;
    }
    let below_bus = ports.iter().enumerate().fold(0, |location, (depth, &port)| location | (u32::from(port) << (20 - 4 * depth)));
    Some((u32::from(bus) << 24) | below_bus)
}

/// The bus id libusb gives the device at `location` ([`location`] read back), for a device
/// libusb does not list itself. None for a location with no port: a controller's own hub.
pub fn busid(location: u32) -> Option<String> {
    let ports: Vec<u8> = (0..6).map(|depth| ((location >> (20 - 4 * depth)) & 0xf) as u8).take_while(|&port| port != 0).collect();
    (!ports.is_empty()).then(|| crate::usb::busid((location >> 24) as u8, &ports))
}

/// The name of the `vid:pid` device libusb lists at `ports` on `bus`: the one at that location,
/// or, when macOS lists none there, the first one the same model reported.
pub fn name(nodes: &[Node], vid: u16, pid: u16, bus: u8, ports: &[u8]) -> Option<String> {
    let here = location(bus, ports);
    let mut same = nodes.iter().filter(|n| n.vid == vid && n.pid == pid);
    match same.clone().find(|n| Some(n.location) == here) {
        Some(node) => node.name.clone(),
        None => same.find_map(|n| n.name.clone()),
    }
}

#[cfg(target_os = "macos")]
mod io {
    use std::ffi::{c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        pub fn IOServiceMatching(name: *const c_char) -> *const c_void;
        pub fn IOServiceGetMatchingServices(main_port: u32, matching: *const c_void, existing: *mut u32) -> i32;
        pub fn IOIteratorNext(iterator: u32) -> u32;
        pub fn IORegistryEntryCreateCFProperty(entry: u32, key: *const c_void, allocator: *const c_void, options: u32) -> *const c_void;
        pub fn IOObjectRelease(object: u32) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        pub fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
        pub fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        pub fn CFStringGetTypeID() -> usize;
        pub fn CFNumberGetTypeID() -> usize;
        pub fn CFGetTypeID(object: *const c_void) -> usize;
        pub fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> u8;
        pub fn CFRelease(object: *const c_void);
    }
}

/// Every USB device macOS has in the I/O Registry now.
#[cfg(target_os = "macos")]
pub fn nodes() -> Vec<Node> {
    use std::ffi::{c_void, CStr};

    /// `kCFStringEncodingUTF8`.
    const UTF8: u32 = 0x0800_0100;
    /// `kCFNumberSInt64Type`.
    const SINT64: isize = 4;

    /// A Core Foundation object this function owns.
    struct Owned(*const c_void);

    impl Owned {
        fn new(object: *const c_void) -> Option<Self> {
            if object.is_null() { None } else { Some(Self(object)) }
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: never null, and this is the one reference a Create function gave.
            unsafe { io::CFRelease(self.0) }
        }
    }

    fn property(entry: u32, key: &CStr) -> Option<Owned> {
        // SAFETY: `key` is NUL-terminated and `entry` is a live registry entry; both calls
        // follow the Create rule, and `Owned` releases what they return.
        unsafe {
            let key = Owned::new(io::CFStringCreateWithCString(std::ptr::null(), key.as_ptr(), UTF8))?;
            Owned::new(io::IORegistryEntryCreateCFProperty(entry, key.0, std::ptr::null(), 0))
        }
    }

    fn number(entry: u32, key: &CStr) -> Option<i64> {
        let value = property(entry, key)?;
        let mut number = 0i64;
        // SAFETY: `value` is a live object, read as a number only when it is one, into the i64
        // `SINT64` asks for.
        let read = unsafe {
            io::CFGetTypeID(value.0) == io::CFNumberGetTypeID()
                && io::CFNumberGetValue(value.0, SINT64, (&raw mut number).cast()) != 0
        };
        read.then_some(number)
    }

    /// The first of `keys` the entry has text under.
    fn string(entry: u32, keys: [&CStr; 2]) -> Option<String> {
        keys.into_iter().find_map(|key| {
            let value = property(entry, key)?;
            // A string descriptor holds at most 126 UTF-16 units: 378 bytes of UTF-8.
            let mut buffer = [0u8; 512];
            // SAFETY: `value` is a live object, read as a string only when it is one;
            // CFStringGetCString writes at most `buffer.len()` bytes, NUL included.
            let read = unsafe {
                io::CFGetTypeID(value.0) == io::CFStringGetTypeID()
                    && io::CFStringGetCString(value.0, buffer.as_mut_ptr().cast(), buffer.len() as isize, UTF8) != 0
            };
            if !read { return None; }
            let text = CStr::from_bytes_until_nul(&buffer).ok()?.to_string_lossy();
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        })
    }

    let mut nodes = Vec::new();
    let mut iterator = 0u32;
    // SAFETY: the class name is NUL-terminated; IOServiceGetMatchingServices takes over the
    // matching dictionary's reference and writes the iterator through a valid pointer. Port 0
    // is `kIOMainPortDefault`.
    let listed = unsafe {
        let matching = io::IOServiceMatching(c"IOUSBHostDevice".as_ptr());
        !matching.is_null() && io::IOServiceGetMatchingServices(0, matching, &mut iterator) == 0
    };
    if !listed { return nodes; }
    loop {
        // SAFETY: `iterator` is the live iterator from above.
        let entry = unsafe { io::IOIteratorNext(iterator) };
        if entry == 0 { break; }
        if let (Some(vid), Some(pid), Some(location)) = (number(entry, c"idVendor"), number(entry, c"idProduct"), number(entry, c"locationID")) {
            let vendor = string(entry, [c"kUSBVendorString", c"USB Vendor Name"]);
            let product = string(entry, [c"kUSBProductString", c"USB Product Name"]);
            // The registry holds these as 32-bit numbers: the low bits are the value.
            nodes.push(Node { vid: vid as u16, pid: pid as u16, location: location as u32, name: crate::usb::full_name(vendor, product) });
        }
        // SAFETY: `entry` came from IOIteratorNext and is released once.
        unsafe { io::IOObjectRelease(entry) };
    }
    // SAFETY: the iterator is released once, after its last use.
    unsafe { io::IOObjectRelease(iterator) };
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(pid: u16, location: u32, name: Option<&str>) -> Node {
        Node { vid: 0x044f, pid, location, name: name.map(str::to_owned) }
    }

    #[test]
    fn a_location_id_is_the_bus_then_one_port_per_four_bits() {
        assert_eq!(location(1, &[1]), Some(0x0110_0000));
        assert_eq!(location(0x14, &[2, 4, 1]), Some(0x1424_1000));
        assert_eq!(location(0, &[1, 2, 3, 4, 5, 15]), Some(0x0012_345f));
        // What a location id can't hold: no port, a seventh hub, port 0 or one past 15.
        assert_eq!(location(1, &[]), None);
        assert_eq!(location(1, &[1; 7]), None);
        assert_eq!(location(1, &[0]), None);
        assert_eq!(location(1, &[16]), None);
    }

    #[test]
    fn a_bus_id_is_the_location_id_read_back() {
        assert_eq!(busid(0x0110_0000).as_deref(), Some("1-1"));
        assert_eq!(busid(0x0113_2000).as_deref(), Some("1-1.3.2"));
        assert_eq!(busid(0x0012_345f).as_deref(), Some("0-1.2.3.4.5.15"));
        // A controller's own hub is at no port.
        assert_eq!(busid(0x0100_0000), None);
        for (bus, ports) in [(1, vec![1]), (0x14, vec![2, 4, 1]), (0, vec![1, 2, 3, 4, 5, 15])] {
            assert_eq!(busid(location(bus, &ports).unwrap()), Some(crate::usb::busid(bus, &ports)));
        }
    }

    #[test]
    fn the_name_is_the_one_at_the_devices_own_port() {
        let nodes = [node(0xb10a, 0x0110_0000, Some("Thrustmaster T.16000M")), node(0xb10a, 0x0120_0000, Some("Left stick")), node(0xb687, 0x0130_0000, None)];
        assert_eq!(name(&nodes, 0x044f, 0xb10a, 1, &[1]).as_deref(), Some("Thrustmaster T.16000M"));
        assert_eq!(name(&nodes, 0x044f, 0xb10a, 1, &[2]).as_deref(), Some("Left stick"));
        // One that reported no strings, and one macOS doesn't list: the picker names them itself.
        assert_eq!(name(&nodes, 0x044f, 0xb687, 1, &[3]), None);
        assert_eq!(name(&nodes, 0x1209, 0x0001, 1, &[1]), None);
    }

    #[test]
    fn a_device_listed_at_another_location_takes_its_models_name() {
        let nodes = [node(0xb10a, 0x0110_0000, None), node(0xb10a, 0x0120_0000, Some("Thrustmaster T.16000M"))];
        assert_eq!(name(&nodes, 0x044f, 0xb10a, 3, &[4]).as_deref(), Some("Thrustmaster T.16000M"));
        // Its own entry has no strings: not a twin's name.
        assert_eq!(name(&nodes, 0x044f, 0xb10a, 1, &[1]), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_lists_usb_devices_without_opening_them() {
        // Every name it reads has text; a Mac without USB devices lists none.
        for node in nodes() {
            assert_ne!(node.name.as_deref(), Some(""), "{node:?}");
        }
    }
}
