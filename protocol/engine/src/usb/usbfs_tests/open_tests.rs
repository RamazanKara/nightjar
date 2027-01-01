//! Descriptor parsing, interface claiming, and speed detection tests for usbfs.

use super::*;

#[test]
fn the_descriptors_name_the_device_its_configurations_and_interfaces() {
    let parsed = Descriptors::parse(&descriptors()).unwrap();
    assert_eq!(
        (parsed.vendor, parsed.product, parsed.bcd_device),
        (0x1209, 0x0001, 0x0100)
    );
    assert_eq!(parsed.configurations.len(), 2);
    let first = parsed.configuration(1).unwrap();
    assert_eq!(
        first.interfaces,
        vec![
            Interface {
                number: 0,
                class: 0xff
            },
            Interface {
                number: 1,
                class: 3
            }
        ]
    );
    assert_eq!(
        first.endpoints,
        vec![(0x01, 2), (0x81, 2), (0x82, 3), (0x83, 1), (0x03, 1)]
    );
    // Cut anywhere inside, they fail rather than describe half a device.
    let raw = descriptors();
    for cut in [10, 20, 30, raw.len() - 3] {
        assert!(Descriptors::parse(&raw[..cut]).is_err(), "cut at {cut}");
    }
    let mut zero = raw.clone();
    zero[18 + 9] = 0;
    assert!(Descriptors::parse(&zero).is_err());
    assert_eq!(bus_and_device(PATH), Some((1, 5)));
    assert_eq!(bus_and_device("/dev/bus/usb/x/5"), None);
}

#[test]
fn opening_claims_every_interface_and_closing_gives_them_back_to_their_drivers() {
    let kernel = FakeKernel::new();
    let device = UsbfsDevice::open(kernel.clone(), PATH).unwrap();
    let described = device.describe();
    assert_eq!(
        described,
        wire::Device {
            path: PATH.into(),
            busid: "1-5".into(),
            busnum: 1,
            devnum: 5,
            speed: 3,
            vendor: 0x1209,
            product: 0x0001,
            bcd_device: 0x0100,
            class: 0,
            subclass: 0,
            protocol: 0,
            configuration: 1,
            configurations: 2,
            interfaces: 2,
        }
    );
    // Class 0 on the device: the first interface's.
    assert_eq!(device.class(), 0xff);
    assert_eq!(
        kernel.log(),
        ["claim 0", "claim 1", "disconnect 1", "claim 1"]
    );
    device.close();
    device.close();
    assert_eq!(
        kernel.log()[4..],
        ["release 0", "release 1", "connect 1", "close"]
    );
}

/// What a kernel before Linux 4.13 makes of a device: no USBDEVFS_GET_SPEED (ENOTTY).
fn speed_on_an_old_kernel(change: impl FnOnce(&mut Machine)) -> u32 {
    let kernel = FakeKernel::new();
    kernel.machine().no_speed = Some(Errno(25));
    change(&mut kernel.machine());
    let device = UsbfsDevice::open(kernel.clone(), PATH).unwrap();
    let speed = device.describe().speed;
    device.close();
    speed
}

#[test]
fn a_kernel_that_cannot_say_the_speed_has_it_read_from_the_device() {
    // An NVIDIA Shield (Linux 4.9) opened nothing: every device failed on its speed.
    // 64-byte endpoints and no device qualifier: full speed, as a controller's receiver is.
    assert_eq!(speed_on_an_old_kernel(|_| {}), 2);
    // The kernel answering "unknown" reads the same.
    let kernel = FakeKernel::new();
    kernel.machine().speed = 0;
    let device = UsbfsDevice::open(kernel.clone(), PATH).unwrap();
    assert_eq!(device.describe().speed, 2);
    device.close();
    // A device qualifier: it can run at high speed, so it does.
    assert_eq!(speed_on_an_old_kernel(|m| m.qualifier = true), 3);
    assert_eq!(speed_on_an_old_kernel(|m| m.slow = true), 1);

    // A 512-byte bulk endpoint exists at high speed only; no qualifier is needed.
    let mut bulk = descriptors();
    let at = 18 + 9 + 9;
    assert_eq!(bulk[at..at + 4], [7, 5, 0x01, 2]);
    bulk[at + 4..at + 6].copy_from_slice(&512u16.to_le_bytes());
    assert_eq!(speed_on_an_old_kernel(|m| m.raw = Some(bulk.clone())), 3);
    // So does an interrupt endpoint with three transactions a microframe.
    let mut interrupt = descriptors();
    let at = 18 + 9 + 9 + 7 + 7;
    assert_eq!(interrupt[at..at + 4], [7, 5, 0x82, 3]);
    interrupt[at + 4..at + 6].copy_from_slice(&(2u16 << 11 | 64).to_le_bytes());
    assert_eq!(speed_on_an_old_kernel(|m| m.raw = Some(interrupt.clone())), 3);

    // USB 3 with a 512-byte control endpoint is SuperSpeed; USB 1.1 never has a qualifier.
    let mut usb3 = descriptors();
    usb3[2..4].copy_from_slice(&0x0300u16.to_le_bytes());
    usb3[7] = 9;
    assert_eq!(speed_on_an_old_kernel(|m| m.raw = Some(usb3.clone())), 5);
    let mut usb1 = descriptors();
    usb1[2..4].copy_from_slice(&0x0110u16.to_le_bytes());
    assert_eq!(
        speed_on_an_old_kernel(|m| {
            m.raw = Some(usb1.clone());
            m.qualifier = true;
        }),
        2
    );

    assert_eq!(speed_of_megabits("1.5"), Some(1));
    assert_eq!(speed_of_megabits("12"), Some(2));
    assert_eq!(speed_of_megabits("480"), Some(3));
    assert_eq!(speed_of_megabits("5000"), Some(5));
    assert_eq!(speed_of_megabits("10000"), Some(6));
    assert_eq!(speed_of_megabits(""), None);
}

#[test]
fn a_device_that_cannot_be_opened_fails_loudly_and_closes() {
    let kernel = FakeKernel::new();
    let error = UsbfsDevice::open(kernel.clone(), "/proc/self/fd/9")
        .err()
        .unwrap();
    assert!(error.contains("not a USB device node"), "{error}");

    let kernel = FakeKernel::new();
    kernel.machine().refuse = Some(1);
    let error = UsbfsDevice::open(kernel.clone(), PATH).err().unwrap();
    assert!(error.contains("interface 1"), "{error}");
    assert_eq!(kernel.log(), ["claim 0", "claim 1", "release 0", "close"]);
}

#[test]
fn failed_open_reconnects_disconnected_drivers_and_drop_closes_usbfs_device() {
    // Interface 0 had a kernel driver disconnected before interface 1 refused claim:
    // open() must release interface 0 AND reconnect its kernel driver before closing.
    let kernel = FakeKernel::new();
    {
        let mut m = kernel.machine();
        m.drivers = vec![0];
        m.refuse = Some(1);
    }
    assert!(UsbfsDevice::open(kernel.clone(), PATH).is_err());
    assert_eq!(
        kernel.log(),
        [
            "claim 0",
            "disconnect 0",
            "claim 0",
            "claim 1",
            "release 0",
            "connect 0",
            "close"
        ]
    );

    // Dropping UsbfsDevice without an explicit close() still releases, reconnects, and closes.
    let kernel = FakeKernel::new();
    let device = UsbfsDevice::open(kernel.clone(), PATH).unwrap();
    drop(device);
    assert_eq!(
        kernel.log()[4..],
        ["release 0", "release 1", "connect 1", "close"]
    );
}

#[test]
fn composite_descriptors_with_non_contiguous_interface_numbers_claim_all() {
    let mut raw = vec![
        18, 1, 0x00, 0x02, 0, 0, 0, 64, 0x04, 0x5e, 0x02, 0xfe, 0x00, 0x01, 1, 2, 0, 1,
    ];
    let mut cfg = Vec::new();
    cfg.extend_from_slice(&interface(0, 0, 1, 0xff));
    cfg.extend_from_slice(&endpoint(0x81, 3));
    cfg.extend_from_slice(&interface(2, 0, 1, 0x03));
    cfg.extend_from_slice(&endpoint(0x82, 3));
    cfg.extend_from_slice(&interface(3, 0, 1, 0x01));
    cfg.extend_from_slice(&endpoint(0x83, 1));
    raw.extend(configuration(1, 3, &cfg));

    let kernel = FakeKernel::new();
    {
        let mut m = kernel.machine();
        m.raw = Some(raw);
        m.drivers = vec![2];
    }
    let device = UsbfsDevice::open(kernel.clone(), PATH).unwrap();
    assert_eq!(device.describe().interfaces, 3);
    assert_eq!(
        kernel.log(),
        ["claim 0", "claim 2", "disconnect 2", "claim 2", "claim 3"]
    );
    drop(device);
    assert_eq!(
        kernel.log()[5..],
        ["release 0", "release 2", "release 3", "connect 2", "close"]
    );
}

fn single_config_descriptors(config_value: u8) -> Vec<u8> {
    let mut raw = vec![
        18, 1, 0x00, 0x02, 0, 0, 0, 64, 0xc8, 0x2d, 0x01, 0x31, 0x00, 0x01, 1, 2, 0, 1,
    ];
    let mut cfg = Vec::new();
    cfg.extend_from_slice(&interface(0, 0, 1, 0x03));
    cfg.extend_from_slice(&endpoint(0x81, 3));
    cfg.extend_from_slice(&interface(1, 0, 1, 0xff));
    cfg.extend_from_slice(&endpoint(0x82, 3));
    raw.extend(configuration(config_value, 2, &cfg));
    raw
}

#[test]
fn stalled_get_configuration_falls_back_only_for_sole_nonzero_configuration() {
    // Rubylight #264: single-configuration dongle (e.g. 8BitDo receiver) stalls GET_CONFIGURATION
    // with EPIPE (errno 32). Use its sole non-zero bConfigurationValue (tested with 2, not just 1)
    // and synthesize host GET_CONFIGURATION from tracked state.
    let kernel = FakeKernel::new();
    {
        let mut m = kernel.machine();
        m.raw = Some(single_config_descriptors(2));
        m.configuration_result = Some(Err(EPIPE));
        m.drivers = vec![0];
    }
    let device = Arc::new(UsbfsDevice::open(kernel.clone(), PATH).unwrap());
    let described = device.describe();
    assert_eq!(described.configuration, 2);
    assert_eq!(described.configurations, 1);
    assert_eq!(described.interfaces, 2);
    assert_eq!(
        kernel.log(),
        ["claim 0", "disconnect 0", "claim 0", "claim 1"]
    );

    // Host GET_CONFIGURATION during enumeration must be answered from tracked state without hitting
    // the stalling EP0 endpoint.
    let (tunnel, mut driver) = pipe();
    let serving = device.clone();
    let served = std::thread::spawn(move || serve(tunnel, serving));
    driver.import("1-5").unwrap();
    let get_cfg = driver.submit(0, wire::DIR_IN, 1, [0x80, 8, 0, 0, 0, 0, 1, 0], &[], &[]);
    let (header, data, _) = driver.reply(true);
    assert_eq!(status_of(&header), (get_cfg, 0));
    assert_eq!(data, [2]);
    assert!(submits(&kernel).is_empty());
    drop(driver);
    served.join().unwrap().unwrap();
    drop(device);

    // Multi-configuration device stalling GET_CONFIGURATION stays an error and closes.
    let multi = FakeKernel::new();
    multi.machine().configuration_result = Some(Err(EPIPE));
    let err = UsbfsDevice::open(multi.clone(), PATH).err().unwrap();
    assert!(err.contains("errno 32"), "{err}");
    assert_eq!(multi.log(), ["close"]);

    // Single configuration with invalid bConfigurationValue == 0 stays an error.
    let zero_cfg = FakeKernel::new();
    {
        let mut m = zero_cfg.machine();
        m.raw = Some(single_config_descriptors(0));
        m.configuration_result = Some(Err(EPIPE));
    }
    assert!(UsbfsDevice::open(zero_cfg.clone(), PATH).is_err());
    assert_eq!(zero_cfg.log(), ["close"]);

    // Non-EPIPE failure (e.g. ENODEV on unplug) never falls back.
    let unplugged = FakeKernel::new();
    {
        let mut m = unplugged.machine();
        m.raw = Some(single_config_descriptors(1));
        m.configuration_result = Some(Err(ENODEV));
    }
    let err = UsbfsDevice::open(unplugged.clone(), PATH).err().unwrap();
    assert!(err.contains("errno 19"), "{err}");
    assert_eq!(unplugged.log(), ["close"]);

    // Explicitly unconfigured device (Ok(0)) is preserved without claiming any interface.
    let unconfigured = FakeKernel::new();
    {
        let mut m = unconfigured.machine();
        m.raw = Some(single_config_descriptors(1));
        m.configuration_result = Some(Ok(0));
    }
    let dev0 = UsbfsDevice::open(unconfigured.clone(), PATH).unwrap();
    assert_eq!(dev0.describe().configuration, 0);
    assert_eq!(dev0.describe().interfaces, 0);
    assert!(unconfigured.log().is_empty());
    dev0.close();
    assert_eq!(unconfigured.log(), ["close"]);

    // Claim rollback still releases and reconnects drivers after an EPIPE fallback.
    let rollback = FakeKernel::new();
    {
        let mut m = rollback.machine();
        m.raw = Some(single_config_descriptors(2));
        m.configuration_result = Some(Err(EPIPE));
        m.drivers = vec![0];
        m.refuse = Some(1);
    }
    assert!(UsbfsDevice::open(rollback.clone(), PATH).is_err());
    assert_eq!(
        rollback.log(),
        [
            "claim 0",
            "disconnect 0",
            "claim 0",
            "claim 1",
            "release 0",
            "connect 0",
            "close"
        ]
    );

    // Sysfs bConfigurationValue parser preserves explicit unconfigured state (empty).
    assert_eq!(parse_sysfs_configuration("1\n"), Some(1));
    assert_eq!(parse_sysfs_configuration("2"), Some(2));
    assert_eq!(parse_sysfs_configuration(""), Some(0));
    assert_eq!(parse_sysfs_configuration("\n"), Some(0));
    assert_eq!(parse_sysfs_configuration("bad"), None);
}
