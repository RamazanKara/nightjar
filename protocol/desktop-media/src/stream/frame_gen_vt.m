// VideoToolbox's motion estimation as a search for frame generation (macOS, iOS and tvOS 26).
// Compiled with `-fobjc-arc -Wall -Werror`.
//
// The functions are looked up when the first stream asks for them, so the app needs no newer SDK to
// build and starts on older systems. The types below stand for `VTMotionEstimationSession.h`'s.

#import <TargetConditionals.h>
#import <Foundation/Foundation.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/QuartzCore.h>
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

typedef void (^NJMotionHandler)(OSStatus status, uint32_t info_flags, CFDictionaryRef info,
                                CVPixelBufferRef vectors);
typedef OSStatus (*NJMotionCreate)(CFAllocatorRef allocator, CFDictionaryRef options, uint32_t width,
                                   uint32_t height, CFTypeRef *out);
typedef OSStatus (*NJMotionAttributes)(CFTypeRef session, CFDictionaryRef *out);
typedef OSStatus (*NJMotionEstimate)(CFTypeRef session, CVPixelBufferRef reference,
                                     CVPixelBufferRef current, uint32_t flags, CFDictionaryRef options,
                                     NJMotionHandler handler);
typedef OSStatus (*NJMotionComplete)(CFTypeRef session);
typedef void (*NJMotionInvalidate)(CFTypeRef session);

// `kVTMotionEstimationFrameFlags_CurrentBufferWillBeNextReferenceBuffer`.
#define NJ_NEXT_REFERENCE 1u

typedef struct {
    NJMotionCreate create;
    NJMotionAttributes attributes;
    NJMotionEstimate estimate;
    NJMotionComplete complete;
    NJMotionInvalidate invalidate;
    CFStringRef vector_size;
    CFStringRef multi_pass;
    bool found;
} NJMotionApi;

static const NJMotionApi *nj_motion_api(void) {
    static NJMotionApi api;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        // macOS 15 exports the symbols but refuses sessions. The public API starts at 26.
        NSOperatingSystemVersion minimum = { 26, 0, 0 };
        if (![[NSProcessInfo processInfo] isOperatingSystemAtLeastVersion:minimum]) {
            return;
        }
        // The app links VideoToolbox already; this only names it.
        void *lib = dlopen("/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox", RTLD_LAZY);
        if (!lib) {
            return;
        }
        api.create = (NJMotionCreate)dlsym(lib, "VTMotionEstimationSessionCreate");
        api.attributes =
            (NJMotionAttributes)dlsym(lib, "VTMotionEstimationSessionCopySourcePixelBufferAttributes");
        api.estimate = (NJMotionEstimate)dlsym(lib, "VTMotionEstimationSessionEstimateMotionVectors");
        api.complete = (NJMotionComplete)dlsym(lib, "VTMotionEstimationSessionCompleteFrames");
        api.invalidate = (NJMotionInvalidate)dlsym(lib, "VTMotionEstimationSessionInvalidate");
        CFStringRef *size = (CFStringRef *)dlsym(lib, "kVTMotionEstimationSessionCreationOption_MotionVectorSize");
        CFStringRef *passes = (CFStringRef *)dlsym(lib, "kVTMotionEstimationSessionCreationOption_UseMultiPassSearch");
        api.vector_size = size ? *size : NULL;
        api.multi_pass = passes ? *passes : NULL;
        api.found = api.create && api.estimate && api.complete && api.invalidate && api.vector_size;
    });
    return &api;
}

@interface NJMotionSearch : NSObject {
@public
    CFTypeRef session;
}
@end

@implementation NJMotionSearch
- (void)dealloc {
    if (session) {
        const NJMotionApi *api = nj_motion_api();
        api->complete(session);
        api->invalidate(session);
        CFRelease(session);
        session = NULL;
    }
}
@end

bool nj_fg_vt_available(void) {
    return nj_motion_api()->found;
}

// A search of `width` x `height` pictures with one vector per `block` x `block` pixels, or NULL with
// the system's reason in `status`.
void *nj_fg_vt_new(uint32_t width, uint32_t height, int32_t block, bool multi_pass, int32_t *status) {
    @autoreleasepool {
        const NJMotionApi *api = nj_motion_api();
        if (!api->found || !status) {
            return NULL;
        }
        NSMutableDictionary *options = [NSMutableDictionary new];
        options[(__bridge NSString *)api->vector_size] = @(block);
        if (api->multi_pass) {
            options[(__bridge NSString *)api->multi_pass] = @(multi_pass);
        }
        CFTypeRef session = NULL;
        *status = api->create(NULL, (__bridge CFDictionaryRef)options, width, height, &session);
        if (*status != 0 || !session) {
            return NULL;
        }
        NJMotionSearch *search = [NJMotionSearch new];
        search->session = session;
        return (__bridge_retained void *)search;
    }
}

// The pixel formats the search reads without a conversion, at most `most`.
size_t nj_fg_vt_formats(void *context, uint32_t *out, size_t most) {
    @autoreleasepool {
        const NJMotionApi *api = nj_motion_api();
        if (!context || !out || !api->attributes) {
            return 0;
        }
        NJMotionSearch *search = (__bridge NJMotionSearch *)context;
        CFDictionaryRef attributes = NULL;
        if (api->attributes(search->session, &attributes) != 0 || !attributes) {
            return 0;
        }
        NSDictionary *told = (__bridge_transfer NSDictionary *)attributes;
        id formats = told[(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey];
        NSArray *list = [formats isKindOfClass:[NSArray class]] ? formats : (formats ? @[formats] : @[]);
        size_t count = 0;
        for (id format in list) {
            if (count < most && [format isKindOfClass:[NSNumber class]]) {
                out[count++] = [(NSNumber *)format unsignedIntValue];
            }
        }
        return count;
    }
}

// What a search found: the vectors' picture, locked for reading, or a status that is not 0 and no picture.
// `took_ms` runs from the call to the answer.
typedef void (*NJMotionFound)(void *answer, int32_t status, uint32_t format, const void *base,
                              size_t row_bytes, size_t width, size_t height, double took_ms);

// Looks for the motion from `previous` to `newest` (CVPixelBuffers of the search's size). With 0
// returned `found` is called once with `answer`, on a thread of the system's; else never.
int32_t nj_fg_vt_search(void *context, void *previous, void *newest, NJMotionFound found, void *answer) {
    if (!context || !previous || !newest || !found) {
        return -1;
    }
    @autoreleasepool {
        NJMotionSearch *search = (__bridge NJMotionSearch *)context;
        CVPixelBufferRef reference = (CVPixelBufferRef)previous;
        CVPixelBufferRef current = (CVPixelBufferRef)newest;
        CVPixelBufferRetain(reference);
        CVPixelBufferRetain(current);
        double begun = CACurrentMediaTime();
        OSStatus status = nj_motion_api()->estimate(
            search->session, reference, current, NJ_NEXT_REFERENCE, NULL,
            ^(OSStatus result, uint32_t info_flags, CFDictionaryRef info, CVPixelBufferRef vectors) {
                (void)info_flags;
                (void)info;
                double took_ms = (CACurrentMediaTime() - begun) * 1000.0;
                CVPixelBufferRelease(reference);
                CVPixelBufferRelease(current);
                if (result != 0 || !vectors
                    || CVPixelBufferLockBaseAddress(vectors, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
                    found(answer, result != 0 ? result : -1, 0, NULL, 0, 0, 0, took_ms);
                    return;
                }
                bool planar = CVPixelBufferIsPlanar(vectors);
                found(answer, 0, CVPixelBufferGetPixelFormatType(vectors),
                      planar ? CVPixelBufferGetBaseAddressOfPlane(vectors, 0) : CVPixelBufferGetBaseAddress(vectors),
                      planar ? CVPixelBufferGetBytesPerRowOfPlane(vectors, 0) : CVPixelBufferGetBytesPerRow(vectors),
                      CVPixelBufferGetWidth(vectors), CVPixelBufferGetHeight(vectors), took_ms);
                CVPixelBufferUnlockBaseAddress(vectors, kCVPixelBufferLock_ReadOnly);
            });
        if (status != 0) {
            CVPixelBufferRelease(reference);
            CVPixelBufferRelease(current);
        }
        return status;
    }
}

// Not on the caller's thread: the last owner can be an answer's own thread, and the end of a session
// waits for its answers.
void nj_fg_vt_free(void *context) {
    if (context) {
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            @autoreleasepool {
                (void)CFBridgingRelease(context);
            }
        });
    }
}
