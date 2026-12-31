// macOS App Nap and timer-coalescing inhibition during active streams (nightjar#274),
// plus Input Monitoring permission checks for raw HID gamepads (nightjar#336), the thermal state
// and the Mac's battery.
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.

#import <TargetConditionals.h>
#import <AudioToolbox/AudioToolbox.h>
#import <Foundation/Foundation.h>
#import <os/workgroup.h>
#include <stdlib.h>
#if !TARGET_OS_IPHONE
#import <AVFoundation/AVFoundation.h>
#import <CoreGraphics/CGSession.h>
#import <IOKit/IOKitLib.h>
#import <IOKit/hidsystem/IOHIDLib.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#include <os/lock.h>
#include <stdbool.h>
#include <stdint.h>
#include <dispatch/dispatch.h>
#endif

void *nj_begin_latency_activity(void) {
    @autoreleasepool {
        NSActivityOptions options =
            NSActivityUserInitiated | NSActivityLatencyCritical;
        id<NSObject> token = [[NSProcessInfo processInfo]
            beginActivityWithOptions:options
                              reason:@"Low-latency game and audio streaming"];
        if (!token) {
            return NULL;
        }
        return (__bridge_retained void *)token;
    }
}

void nj_end_latency_activity(void *token_ptr) {
    if (!token_ptr) {
        return;
    }
    @autoreleasepool {
        id<NSObject> token = (__bridge_transfer id<NSObject>)token_ptr;
        [[NSProcessInfo processInfo] endActivity:token];
    }
}

// NSProcessInfoThermalState: 0 nominal, 1 fair, 2 serious, 3 critical. Any thread.
int32_t nj_apple_thermal_state(void) {
    @autoreleasepool {
        return (int32_t)[NSProcessInfo processInfo].thermalState;
    }
}

// --- CoreAudio os_workgroup bridge (macOS 11+, iOS 14+, tvOS 14+) ---

typedef struct {
    void *wg; // +1 retained os_workgroup_t
    os_workgroup_join_token_s token;
} NJAudioWorkgroupJoin;

// Returns a +1 retained os_workgroup_t for an initialized output AudioUnit, or NULL if
// unavailable (e.g., simulator or unsupported audio route).
void *nj_audio_unit_copy_workgroup(void *audio_unit) {
    if (!audio_unit) {
        return NULL;
    }
    void *raw = NULL;
    UInt32 size = (UInt32)sizeof(raw);
    OSStatus status = AudioUnitGetProperty(
        (AudioUnit)audio_unit,
        kAudioOutputUnitProperty_OSWorkgroup,
        kAudioUnitScope_Global,
        0,
        &raw,
        &size
    );
    if (status != noErr || !raw) {
        return NULL;
    }
    return raw;
}

void nj_audio_workgroup_release(void *wg) {
    if (wg) {
        // Consumes the +1 retained reference returned by CoreAudio.
        (void)(__bridge_transfer os_workgroup_t)wg;
    }
}

// Joins the calling thread to `wg` (must be balanced by `nj_audio_workgroup_leave` on the
// exact same thread). Returns an opaque join token, or NULL on failure.
void *nj_audio_workgroup_join(void *wg) {
    if (!wg) {
        return NULL;
    }
    os_workgroup_t group = (__bridge os_workgroup_t)wg;
    NJAudioWorkgroupJoin *join = (NJAudioWorkgroupJoin *)calloc(1, sizeof(*join));
    if (!join) {
        return NULL;
    }
    if (os_workgroup_join(group, &join->token) != 0) {
        free(join);
        return NULL;
    }
    // Retain our own reference to `group` so `leave` stays valid even if the AudioUnit closes
    // on another thread before this thread's TLS destructor runs.
    join->wg = (__bridge_retained void *)group;
    return join;
}

// Leaves the workgroup on the exact thread that called `nj_audio_workgroup_join`.
void nj_audio_workgroup_leave(void *join_ptr) {
    if (!join_ptr) {
        return;
    }
    NJAudioWorkgroupJoin *join = (NJAudioWorkgroupJoin *)join_ptr;
    os_workgroup_t group = (__bridge_transfer os_workgroup_t)join->wg;
    if (group) {
        os_workgroup_leave(group, &join->token);
    }
    free(join);
}

#if !TARGET_OS_IPHONE
typedef struct {
    int64_t percent; // -1 unknown
    int64_t milliamps; // negative while discharging
    int64_t millivolts;
    int64_t left_mah; // -1 unknown
    bool plugged_in;
} NJMacBattery;

static int64_t nj_battery_number(CFDictionaryRef properties, CFStringRef key, int64_t missing) {
    CFTypeRef value = CFDictionaryGetValue(properties, key);
    int64_t number = missing;
    if (value && CFGetTypeID(value) == CFNumberGetTypeID()) {
        CFNumberGetValue((CFNumberRef)value, kCFNumberSInt64Type, &number);
    }
    return number;
}

// The built-in battery as the I/O registry has it; false on a Mac without one. Any thread.
bool nj_macos_battery(NJMacBattery *out) {
    io_service_t battery = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSmartBattery"));
    if (!battery) {
        return false;
    }
    CFMutableDictionaryRef properties = NULL;
    kern_return_t read = IORegistryEntryCreateCFProperties(battery, &properties, kCFAllocatorDefault, 0);
    IOObjectRelease(battery);
    if (read != KERN_SUCCESS || !properties) {
        return false;
    }
    CFTypeRef installed = CFDictionaryGetValue(properties, CFSTR("BatteryInstalled"));
    CFTypeRef external = CFDictionaryGetValue(properties, CFSTR("ExternalConnected"));
    bool present = installed == kCFBooleanTrue;
    out->plugged_in = external == kCFBooleanTrue;
    // In percent on Apple silicon; in mAh against MaxCapacity on Intel.
    int64_t now = nj_battery_number(properties, CFSTR("CurrentCapacity"), -1);
    int64_t full = nj_battery_number(properties, CFSTR("MaxCapacity"), 0);
    out->percent = now >= 0 && full > 0 ? now * 100 / full : -1;
    out->milliamps = nj_battery_number(properties, CFSTR("Amperage"), 0);
    out->millivolts = nj_battery_number(properties, CFSTR("Voltage"), 0);
    out->left_mah = nj_battery_number(properties, CFSTR("AppleRawCurrentCapacity"), full > 100 ? now : -1);
    CFRelease(properties);
    return present;
}

// Turns the display on as a key would (nightjar#526): macOS counts no controller as the user.
void nj_macos_wake_display(void) {
    static IOPMAssertionID activity = kIOPMNullAssertionID;
    (void)IOPMAssertionDeclareUserActivity(CFSTR("Input during a stream"), kIOPMUserActiveLocal, &activity);
}

int32_t nj_macos_input_monitoring_access(void) {
    return (int32_t)IOHIDCheckAccess(kIOHIDRequestTypeListenEvent);
}

bool nj_macos_request_input_monitoring_access(void) {
    return IOHIDRequestAccess(kIOHIDRequestTypeListenEvent);
}

typedef void (*nj_mic_access_callback)(void);

static os_unfair_lock g_mic_access_lock = OS_UNFAIR_LOCK_INIT;
static bool g_mic_access_in_flight = false;
// Fallback result recorded by the async TCC completion handler only if AVFoundation's
// live authorization status is still NotDetermined when the callback runs:
// 0 = none/pending, 2 = denied, 3 = authorized.
static int32_t g_mic_access_completion_result = 0;
static nj_mic_access_callback g_mic_access_wake = NULL;

// AVAuthorizationStatus for audio: 0 notDetermined, 1 restricted, 2 denied, 3 authorized.
int32_t nj_macos_microphone_status(void) {
    @autoreleasepool {
        int32_t live = (int32_t)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if (live != 0) {
            os_unfair_lock_lock(&g_mic_access_lock);
            g_mic_access_completion_result = 0;
            os_unfair_lock_unlock(&g_mic_access_lock);
            return live;
        }
        os_unfair_lock_lock(&g_mic_access_lock);
        bool in_flight = g_mic_access_in_flight;
        int32_t completed = g_mic_access_completion_result;
        os_unfair_lock_unlock(&g_mic_access_lock);
        if (in_flight) {
            return 0;
        }
        return completed;
    }
}

// Starts an asynchronous microphone TCC request without blocking the calling thread
// (AppKit/SDL main loop). Concurrent requests are deduplicated while a prompt is in flight.
// When the completion handler fires, `on_complete` (if non-NULL) is invoked to wake the
// poller. Returns the current non-blocking status (0 notDetermined/pending, 1 restricted,
// 2 denied, 3 authorized).
int32_t nj_macos_request_microphone_access_async(nj_mic_access_callback on_complete) {
    @autoreleasepool {
        int32_t live = (int32_t)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
        if (live != 0) {
            os_unfair_lock_lock(&g_mic_access_lock);
            g_mic_access_completion_result = 0;
            os_unfair_lock_unlock(&g_mic_access_lock);
            return live;
        }

        bool should_request = false;
        int32_t immediate = 0;
        os_unfair_lock_lock(&g_mic_access_lock);
        if (on_complete != NULL) {
            g_mic_access_wake = on_complete;
        }
        if (g_mic_access_in_flight) {
            immediate = 0;
        } else if (g_mic_access_completion_result != 0) {
            immediate = g_mic_access_completion_result;
        } else {
            g_mic_access_in_flight = true;
            g_mic_access_completion_result = 0;
            should_request = true;
            immediate = 0;
        }
        os_unfair_lock_unlock(&g_mic_access_lock);

        if (!should_request) {
            return immediate;
        }

        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                                 completionHandler:^(BOOL granted) {
            @autoreleasepool {
                int32_t live_after =
                    (int32_t)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
                int32_t resolved = granted ? 3 : 2;
                nj_mic_access_callback wake = NULL;
                os_unfair_lock_lock(&g_mic_access_lock);
                // Prefer live AVFoundation status once determined so a future `tccutil reset`
                // is never masked by a stale cached result.
                g_mic_access_completion_result = (live_after == 0) ? resolved : 0;
                g_mic_access_in_flight = false;
                wake = g_mic_access_wake;
                os_unfair_lock_unlock(&g_mic_access_lock);
                if (wake != NULL) {
                    wake();
                }
            }
        }];

        // Re-read without blocking in case AVFoundation completed synchronously.
        return nj_macos_microphone_status();
    }
}

typedef void (*nj_lock_callback)(int32_t locked);
static id nj_lock_observers[2];
static nj_lock_callback nj_lock_cb;

// Whether the screen is locked now: 1 locked, 0 unlocked, -1 without a GUI session.
int32_t nj_macos_screen_locked(void) {
    CFDictionaryRef session = CGSessionCopyCurrentDictionary();
    if (session == NULL) return -1;
    NSNumber *v = (__bridge NSNumber *)CFDictionaryGetValue(session, CFSTR("CGSSessionScreenIsLocked"));
    BOOL locked = v.boolValue;
    CFRelease(session);
    return locked ? 1 : 0;
}

// Screen lock/unlock via DistributedNotificationCenter (the same names loginwindow posts).
// The callback fires on the main queue; delivery needs the main run loop to pump, which the
// device check must confirm (see session_lock.rs).
void nj_macos_install_lock_observers(nj_lock_callback callback) {
    NSDistributedNotificationCenter *center = [NSDistributedNotificationCenter defaultCenter];
    // Idempotent: a reconnect that installs without the previous handle being
    // dropped first must not leak/overwrite the prior observer tokens.
    for (int i = 0; i < 2; i++) {
        if (nj_lock_observers[i]) {
            [center removeObserver:nj_lock_observers[i]];
            nj_lock_observers[i] = nil;
        }
    }
    nj_lock_cb = callback;
    nj_lock_observers[0] = [center addObserverForName:@"com.apple.screenIsLocked"
                                               object:nil
                                                queue:[NSOperationQueue mainQueue]
                                           usingBlock:^(NSNotification *note) {
                                               if (nj_lock_cb) nj_lock_cb(1);
                                           }];
    nj_lock_observers[1] = [center addObserverForName:@"com.apple.screenIsUnlocked"
                                               object:nil
                                                queue:[NSOperationQueue mainQueue]
                                           usingBlock:^(NSNotification *note) {
                                               if (nj_lock_cb) nj_lock_cb(0);
                                           }];
    // Seed the current state: the observers above only fire on transitions, so a
    // session that starts already locked would never learn it. Querying after
    // registering means a transition in between queues before this block, and
    // the seed (dispatched last, with the current state) wins. Without a GUI
    // session seed nothing (the Rust default stands).
    int32_t locked = nj_macos_screen_locked();
    if (locked >= 0) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (nj_lock_cb) nj_lock_cb(locked);
        });
    }
}

void nj_macos_remove_lock_observers(void) {
    NSDistributedNotificationCenter *center = [NSDistributedNotificationCenter defaultCenter];
    for (int i = 0; i < 2; i++) {
        if (nj_lock_observers[i]) {
            [center removeObserver:nj_lock_observers[i]];
            nj_lock_observers[i] = nil;
        }
    }
    nj_lock_cb = NULL;
}
#endif
