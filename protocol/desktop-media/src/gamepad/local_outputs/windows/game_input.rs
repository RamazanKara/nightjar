//! SDL exposes GameInput's APP_LOCAL_DEVICE_ID as 64 hex digits. Ask the
//! system GameInput runtime for the ID of an already identified PnP path.
//! Only the unversioned GameInputCreate ABI (GameInput.h v0) is used.

use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::ffi::c_void;
use windows::core::{HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR};

pub(super) fn device_id(path: &str) -> Option<[u8; 32]> {
    if path.len() != 64 || !path.is_ascii() {
        return None;
    }
    let mut id = [0; 32];
    for (n, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&path[2 * n..2 * n + 2], 16).ok()?;
    }
    Some(id)
}

#[repr(C)]
struct Input {
    base: IUnknown_Vtbl,
    // GetCurrentTimestamp through FindDeviceFromPlatformHandle.
    unused: [*const c_void; 16],
    find: unsafe extern "system" fn(*mut c_void, PCWSTR, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct Device {
    base: IUnknown_Vtbl,
    info: unsafe extern "system" fn(*mut c_void) -> *const Info,
}

#[repr(C)]
struct Info {
    size: u32,
    // vendor, product, revision, interface, collection, usage, hardware and firmware versions
    unused: [u8; 28],
    id: [u8; 32],
}

pub(super) fn matches(path: &str, id: [u8; 32]) -> bool {
    query(path) == Some(id)
}

fn query(path: &str) -> Option<[u8; 32]> {
    type Create = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
    let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
    // SAFETY: the System32 export returns an IGameInput. Both returned interfaces
    // are IUnknown-derived and released before unloading the DLL. The path lives
    // through FindDeviceFromPlatformString and the info is borrowed from device.
    unsafe {
        let library =
            Library::load_with_flags("gameinput.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let create = library.get::<Create>(b"GameInputCreate\0").ok()?;
        let mut raw = std::ptr::null_mut();
        create(&mut raw).ok().ok()?;
        if raw.is_null() {
            return None;
        }
        let _input = IUnknown::from_raw(raw);
        let mut found = std::ptr::null_mut();
        let table = &**raw.cast::<*const Input>();
        (table.find)(raw, PCWSTR(wide.as_ptr()), &mut found)
            .ok()
            .ok()?;
        if found.is_null() {
            return None;
        }
        let _device = IUnknown::from_raw(found);
        let info = ((**found.cast::<*const Device>()).info)(found).as_ref()?;
        (info.size >= size_of::<Info>() as u32).then_some(info.id)
    }
}

#[cfg(test)]
#[test]
fn local_outputs_match_the_entire_gameinput_id() {
    assert_eq!(device_id(&"aB".repeat(32)), Some([0xab; 32]));
    assert_eq!(device_id(&"aa".repeat(31)), None);
    assert_eq!(device_id(&"zz".repeat(32)), None);
}
