// macOS App Nap and timer-coalescing inhibition during active streams (nightjar#274),
// plus Input Monitoring permission checks for raw HID gamepads (nightjar#336).
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.

#import <TargetConditionals.h>
#import <Foundation/Foundation.h>
#if !TARGET_OS_IPHONE
#import <AVFoundation/AVFoundation.h>
#import <CoreGraphics/CGSession.h>
#import <IOKit/hidsystem/IOHIDLib.h>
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

#if !TARGET_OS_IPHONE
int32_t nj_macos_input_monitoring_access(void) {
    return (int32_t)IOHIDCheckAccess(kIOHIDRequestTypeListenEvent);
}

bool nj_macos_request_input_monitoring_access(void) {
    return IOHIDRequestAccess(kIOHIDRequestTypeListenEvent);
}

// AVAuthorizationStatus for audio: 0 notDetermined, 1 restricted, 2 denied, 3 authorized.
int32_t nj_macos_microphone_status(void) {
    return (int32_t)[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
}

// Requests microphone access and waits (bounded) for the user's answer, so the caller on the
// stream-open path learns Denied instead of a bare SDL open failure. Returns the new status.
int32_t nj_macos_request_microphone_access(void) {
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block int32_t status = 0;
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                             completionHandler:^(BOOL granted) {
                                 status = granted ? 3 : 2;
                                 dispatch_semaphore_signal(done);
                             }];
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, 10LL * NSEC_PER_SEC);
    if (dispatch_semaphore_wait(done, deadline) != 0) {
        return nj_macos_microphone_status();
    }
    return status;
}

typedef void (*nj_lock_callback)(int32_t locked);
static id nj_lock_observers[2];
static nj_lock_callback nj_lock_cb;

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
    // the seed (dispatched last, with the current state) wins. A NULL dictionary
    // means no GUI session, so seed nothing (the Rust default stands).
    CFDictionaryRef session = CGSessionCopyCurrentDictionary();
    if (session != NULL) {
        NSNumber *v = (__bridge NSNumber *)CFDictionaryGetValue(session, CFSTR("CGSSessionScreenIsLocked"));
        BOOL locked = v.boolValue;
        CFRelease(session);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (nj_lock_cb) nj_lock_cb(locked ? 1 : 0);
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
