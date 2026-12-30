// Apple `CADisplayLink` latch timing for phase lock (#116) on macOS 14+ and iOS 16+.
// Compiled with `-fobjc-arc -Wall -Werror`.

#import <TargetConditionals.h>
#if TARGET_OS_IPHONE
#import <UIKit/UIKit.h>
#else
#import <AppKit/AppKit.h>
#endif
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#include <math.h>
#include <os/lock.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

typedef struct {
    double timestamp_secs;
    double target_timestamp_secs;
    double duration_secs;
    bool valid;
} NJDisplayLatch;

#if !TARGET_OS_IPHONE
// Avoid `@available(macOS 14.0, *)`: Rust links the final binary without Clang's
// `libclang_rt.osx.a`, leaving Clang's `___isPlatformVersionAtLeast` symbol undefined
// when targeting `-mmacosx-version-min=13.0`.
static bool nj_macos_14_or_newer(void) {
    NSOperatingSystemVersion version = { 14, 0, 0 };
    return [[NSProcessInfo processInfo] isOperatingSystemAtLeastVersion:version];
}
#endif

#if TARGET_OS_TV
// The rate of a mode UIScreen does not tell of (sdl/tv_mode.rs), 0 without one.
static _Atomic(float) g_tv_hz;
void nj_display_link_tv_rate(float hz) {
    atomic_store(&g_tv_hz, hz);
}
#endif

// --- CADisplayLink Latch Timing (macOS 14+, phase lock #116) ---

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wunguarded-availability-new"
@interface NJDisplayLink : NSObject {
@public
    os_unfair_lock lock;
    NJDisplayLatch latest;
#if TARGET_OS_TV
    float tv_hz;
    CAFrameRateRange own_range;
#endif
}
@property (nonatomic, strong) CADisplayLink *link;
- (void)onDisplayLink:(CADisplayLink *)sender;
#if TARGET_OS_TV
- (void)followTvRate:(CADisplayLink *)link;
#endif
@end

@implementation NJDisplayLink
- (instancetype)init {
    self = [super init];
    if (self) {
        lock = OS_UNFAIR_LOCK_INIT;
        latest.timestamp_secs = 0.0;
        latest.target_timestamp_secs = 0.0;
        latest.duration_secs = 0.0;
        latest.valid = false;
    }
    return self;
}

#if TARGET_OS_TV
- (void)followTvRate:(CADisplayLink *)link {
    float hz = atomic_load(&g_tv_hz);
    if (hz == tv_hz) {
        return;
    }
    if (tv_hz == 0) {
        own_range = link.preferredFrameRateRange;
    }
    tv_hz = hz;
    // 119.88 lies between whole rates.
    link.preferredFrameRateRange = hz > 0 ? CAFrameRateRangeMake(floorf(hz), ceilf(hz), hz) : own_range;
}
#endif

- (void)onDisplayLink:(CADisplayLink *)sender {
#if TARGET_OS_TV
    [self followTvRate:sender];
#endif
    double ts = sender.timestamp;
    double target = sender.targetTimestamp;
    double dur = sender.duration;
    if (dur <= 0.0 && target > ts) {
        dur = target - ts;
    }
    os_unfair_lock_lock(&lock);
    latest.timestamp_secs = ts;
    latest.target_timestamp_secs = target;
    latest.duration_secs = dur;
    latest.valid = (ts > 0.0 && target >= ts && dur > 0.0);
    os_unfair_lock_unlock(&lock);
}

- (void)dealloc {
    if (_link) {
        [_link invalidate];
        _link = nil;
    }
}
@end

void *nj_display_link_new(void *native_window) {
    @autoreleasepool {
        if (!native_window) {
            return NULL;
        }
#if TARGET_OS_IPHONE
        UIWindow *window = (__bridge UIWindow *)native_window;
        UIScreen *screen = window.windowScene.screen ?: window.screen;
        NJDisplayLink *holder = [NJDisplayLink new];
        CADisplayLink *link = screen
            ? [screen displayLinkWithTarget:holder selector:@selector(onDisplayLink:)]
            : [CADisplayLink displayLinkWithTarget:holder selector:@selector(onDisplayLink:)];
        if (!link) {
            return NULL;
        }
        NSInteger maxFps = screen ? screen.maximumFramesPerSecond : 60;
        if (maxFps > 60) {
            float maxF = (float)maxFps;
            link.preferredFrameRateRange = CAFrameRateRangeMake(60.0f, maxF, maxF);
        }
#if TARGET_OS_TV
        [holder followTvRate:link];
#endif
        [link addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];
        holder.link = link;
        return (__bridge_retained void *)holder;
#else
        if (nj_macos_14_or_newer()) {
            NSWindow *window = (__bridge NSWindow *)native_window;
            if (![window respondsToSelector:@selector(displayLinkWithTarget:selector:)]) {
                return NULL;
            }
            NJDisplayLink *holder = [NJDisplayLink new];
            CADisplayLink *link = [window displayLinkWithTarget:holder selector:@selector(onDisplayLink:)];
            if (!link) {
                return NULL;
            }
            NSScreen *screen = window.screen ?: [NSScreen mainScreen];
            NSInteger maxFps = screen ? screen.maximumFramesPerSecond : 60;
            if (maxFps > 60) {
                float maxF = (float)maxFps;
                link.preferredFrameRateRange = CAFrameRateRangeMake(60.0f, maxF, maxF);
            }
            [link addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];
            holder.link = link;
            return (__bridge_retained void *)holder;
        }
        return NULL;
#endif
    }
}

void nj_display_link_pause(void *link_ptr, bool paused) {
    NJDisplayLink *holder = (__bridge NJDisplayLink *)link_ptr;
    holder.link.paused = paused;
    if (paused) {
        os_unfair_lock_lock(&holder->lock);
        holder->latest.valid = false;
        os_unfair_lock_unlock(&holder->lock);
    }
}

bool nj_display_link_latest(void *link_ptr, NJDisplayLatch *out) {
    if (!link_ptr || !out) {
        return false;
    }
    NJDisplayLink *holder = (__bridge NJDisplayLink *)link_ptr;
    os_unfair_lock_lock(&holder->lock);
    *out = holder->latest;
    os_unfair_lock_unlock(&holder->lock);
    return out->valid;
}

double nj_display_link_media_time(void) {
    return CACurrentMediaTime();
}

void nj_display_link_free(void *link_ptr) {
    @autoreleasepool {
        if (!link_ptr) {
            return;
        }
        NJDisplayLink *holder = (__bridge NJDisplayLink *)link_ptr;
        if (holder.link) {
            [holder.link invalidate];
            holder.link = nil;
        }
        (void)CFBridgingRelease(link_ptr);
    }
}
#pragma clang diagnostic pop

// --- When the display showed SDL's presents (MTLDrawable presentedTime, macOS 10.15.4, iOS 10.3) ---

typedef struct {
    uint64_t serial;
    double shown_secs;
} NJShown;

#define NJ_SHOWN_MOST 16

static os_unfair_lock g_shown_lock = OS_UNFAIR_LOCK_INIT;
static NJShown g_shown[NJ_SHOWN_MOST];
static size_t g_shown_count = 0;
static uint64_t g_presented = 0;

// SDL calls this with each drawable before it presents it (the property SDL.metal.presenting).
void nj_present_note(void *drawable_ptr) {
    if (!drawable_ptr) {
        return;
    }
    os_unfair_lock_lock(&g_shown_lock);
    uint64_t serial = ++g_presented;
    os_unfair_lock_unlock(&g_shown_lock);
#if TARGET_OS_SIMULATOR
    // The Simulator's drawables do not say when they were shown.
    (void)serial;
#else
    id<MTLDrawable> drawable = (__bridge id<MTLDrawable>)drawable_ptr;
    // On a thread of Metal's, some milliseconds after the refresh.
    [drawable addPresentedHandler:^(id<MTLDrawable> shown) {
        NJShown told = { serial, shown.presentedTime };
        os_unfair_lock_lock(&g_shown_lock);
        if (g_shown_count == NJ_SHOWN_MOST) {
            // Nobody reads them now: the newest are worth keeping.
            for (size_t i = 1; i < NJ_SHOWN_MOST; i++) {
                g_shown[i - 1] = g_shown[i];
            }
            g_shown_count--;
        }
        g_shown[g_shown_count++] = told;
        os_unfair_lock_unlock(&g_shown_lock);
    }];
#endif
}

uint64_t nj_present_count(void) {
    os_unfair_lock_lock(&g_shown_lock);
    uint64_t count = g_presented;
    os_unfair_lock_unlock(&g_shown_lock);
    return count;
}

// Moves up to `most` of what was told since the last call to `out`, oldest first.
size_t nj_present_take(NJShown *out, size_t most) {
    if (!out) {
        return 0;
    }
    os_unfair_lock_lock(&g_shown_lock);
    size_t taken = g_shown_count < most ? g_shown_count : most;
    for (size_t i = 0; i < taken; i++) {
        out[i] = g_shown[i];
    }
    for (size_t i = taken; i < g_shown_count; i++) {
        g_shown[i - taken] = g_shown[i];
    }
    g_shown_count -= taken;
    os_unfair_lock_unlock(&g_shown_lock);
    return taken;
}
