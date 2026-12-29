//! Apple TV Keychain routing and deletion helper for `pin_lock.json` and sensitive config files.
//!
//! Matches `ios_bridge.m`'s `kSecClassGenericPassword` / `kSecUseUserIndependentKeychain` query
//! under service `io.github.ramazankara.nightjar.config`, so PIN hashes and lockout state survive
//! tvOS cache purges alongside `identity.json` and `hosts.json`, and are removed cleanly from the
//! Keychain when the player clears the PIN.

/// Keychain service name shared with `ios_bridge.m`'s `nj_ios_keychain_query`.
pub const KEYCHAIN_SERVICE: &str = "io.github.ramazankara.nightjar.config";

/// Config files whose tvOS backup lives in the device Keychain rather than `NSUserDefaults`.
pub const KEYCHAIN_FILES: &[&str] = &[
    "identity.json",
    "hosts.json",
    nightjar_desktop_config::pin_lock::FILE,
];

const ERR_SEC_SUCCESS: i32 = 0;
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

/// True when `name` holds secrets or security state (pairing key, host secrets, PIN hash/lockout)
/// that must live in the tvOS Keychain rather than `NSUserDefaults`.
pub fn uses_keychain(name: &str) -> bool {
    KEYCHAIN_FILES.contains(&name)
}

/// Deleting an item that is already absent (`errSecItemNotFound`) is a clean success; any other
/// `OSStatus` indicates a Keychain failure.
pub fn is_delete_ok(status: i32) -> bool {
    status == ERR_SEC_SUCCESS || status == ERR_SEC_ITEM_NOT_FOUND
}

/// Removes `key` from the tvOS user-independent Keychain under [`KEYCHAIN_SERVICE`].
/// Returns `true` when the item was deleted or was already absent, `false` on Keychain error.
#[cfg(target_os = "tvos")]
pub fn keychain_delete(key: &str) -> bool {
    sys::delete(key)
}

#[cfg(not(target_os = "tvos"))]
#[allow(dead_code)]
pub fn keychain_delete(key: &str) -> bool {
    let _ = key;
    false
}

#[cfg(target_os = "tvos")]
mod sys {
    use super::{KEYCHAIN_SERVICE, is_delete_ok};
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type OSStatus = i32;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[repr(C)]
    struct CfCallBacks {
        _opaque: [u8; 0],
    }

    // Security.framework and CoreFoundation.framework are linked by `nightjar-desktop-media`.
    unsafe extern "C" {
        static kCFBooleanTrue: CFTypeRef;
        static kCFTypeDictionaryKeyCallBacks: CfCallBacks;
        static kCFTypeDictionaryValueCallBacks: CfCallBacks;
        static kSecClass: CFStringRef;
        static kSecClassGenericPassword: CFStringRef;
        static kSecAttrService: CFStringRef;
        static kSecAttrAccount: CFStringRef;
        static kSecUseUserIndependentKeychain: CFStringRef;

        fn CFStringCreateWithBytes(
            alloc: CFAllocatorRef,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> CFStringRef;
        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            num_values: isize,
            key_callbacks: *const CfCallBacks,
            value_callbacks: *const CfCallBacks,
        ) -> CFDictionaryRef;
        fn CFRelease(cf: CFTypeRef);
        fn SecItemDelete(query: CFDictionaryRef) -> OSStatus;
    }

    struct CfOwned(CFTypeRef);

    impl CfOwned {
        fn new(ptr: CFTypeRef) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }
    }

    impl Drop for CfOwned {
        fn drop(&mut self) {
            // SAFETY: `self.0` was created by a CoreFoundation `Create` function and is non-null.
            unsafe { CFRelease(self.0) };
        }
    }

    fn cf_string(text: &str) -> Option<CfOwned> {
        let len = isize::try_from(text.len()).ok()?;
        // SAFETY: `text.as_ptr()` is valid UTF-8 for `len` bytes; null allocator is `kCFAllocatorDefault`.
        let raw = unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                text.as_ptr(),
                len,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        CfOwned::new(raw)
    }

    pub(super) fn delete(key: &str) -> bool {
        let Some(service) = cf_string(KEYCHAIN_SERVICE) else {
            return false;
        };
        let Some(account) = cf_string(key) else {
            return false;
        };
        // SAFETY: All static CFString/CFBoolean symbols and callbacks are immutable framework globals;
        // `service` and `account` stay alive across `CFDictionaryCreate` and `SecItemDelete`.
        unsafe {
            let keys = [
                kSecClass,
                kSecAttrService,
                kSecAttrAccount,
                kSecUseUserIndependentKeychain,
            ];
            let values = [
                kSecClassGenericPassword,
                service.0,
                account.0,
                kCFBooleanTrue,
            ];
            let Some(query) = CfOwned::new(CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )) else {
                return false;
            };
            let status = SecItemDelete(query.0);
            if !is_delete_ok(status) {
                eprintln!("nightjar: Keychain delete of {key} failed: {status}");
                return false;
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_config_files_including_pin_lock_use_keychain() {
        assert_eq!(KEYCHAIN_SERVICE, "io.github.ramazankara.nightjar.config");
        assert!(uses_keychain("identity.json"));
        assert!(uses_keychain("hosts.json"));
        assert!(uses_keychain("pin_lock.json"));
        assert!(!uses_keychain("settings.json"));
        assert!(!uses_keychain("open_play.json"));
        assert!(!uses_keychain("recent.json"));
    }

    #[test]
    fn keychain_delete_status_treats_success_and_missing_item_as_clean() {
        assert!(is_delete_ok(0));
        assert!(is_delete_ok(-25300));
        assert!(!is_delete_ok(-25308)); // errSecInteractionNotAllowed
        assert!(!is_delete_ok(-50)); // errSecParam
    }
}
