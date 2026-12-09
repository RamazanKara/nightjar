// macOS App Nap and timer-coalescing inhibition during active streams (nightjar#274),
// plus Input Monitoring permission checks for raw HID gamepads (nightjar#336).
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.

#import <TargetConditionals.h>
#import <Foundation/Foundation.h>
#if !TARGET_OS_IPHONE
#import <IOKit/hidsystem/IOHIDLib.h>
#include <stdbool.h>
#include <stdint.h>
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
#endif
