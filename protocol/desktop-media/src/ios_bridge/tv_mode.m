// Apple TV's HDMI modes: reads them, sets one and remembers the one to go back to. When and which is
// decided in sdl/tv_mode.rs. The interface (CADisplay) is undocumented: a tvOS update can take it
// away, and Apple's App Store refuses it, so build.rs leaves this file out with NIGHTJAR_APP_STORE=1.
//
// Adapted on 2026-12-30 from Moonlight 120Hz (https://github.com/lajoerkk/moonlight-120hz, commit
// 9397c4cb), Limelight/ViewControllers/StreamFrameViewController.m, by Lauri Erkkilä (lajoerkk),
// based on Moonlight iOS/tvOS by Diego Waxemberg, Cameron Gutman and contributors, GPL-3.0. Brought
// to Nightjar by Slowie (dwojc6). Part of Rubylight (https://github.com/RamazanKara/Rubylight).
//
// Main thread only. Compiled with `-fobjc-arc -Wall -Werror`.

#import <TargetConditionals.h>
#if TARGET_OS_TV
#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#import <objc/message.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>

// `Mode` in sdl/tv_mode.rs.
typedef struct {
    int32_t width;
    int32_t height;
    uint32_t millihz;
    uint32_t range; // 0 SDR, 1 HDR10, else a mark of the range's name
} NJTvMode;

static NSString *const NJKeptMode = @"NightjarTvMode";
// The TV's own mode as tvOS gave it.
static NSObject *njHome;

static uint32_t nj_range(id value) {
    NSString *name = [value description] ?: @"";
    if ([name isEqualToString:@"SDR"]) return 0;
    if ([name isEqualToString:@"HDR10"]) return 1;
    uint32_t hash = 2166136261u;
    for (const char *c = name.UTF8String; c && *c; c++) {
        hash = (hash ^ (uint8_t)*c) * 16777619u;
    }
    return hash | 0x80000000u;
}

// `object`'s `key` if it has one of that class. A future tvOS may drop or change any of them.
static id nj_read(NSObject *object, NSString *key, Class cls) {
    if (![object respondsToSelector:NSSelectorFromString(key)]) return nil;
    id value = [object valueForKey:key];
    return [value isKindOfClass:cls] ? value : nil;
}

// False for what does not describe itself as a mode.
static bool nj_describe(NSObject *mode, NJTvMode *out) {
    int width = [nj_read(mode, @"width", NSNumber.class) intValue];
    int height = [nj_read(mode, @"height", NSNumber.class) intValue];
    double hz = [nj_read(mode, @"refreshRate", NSNumber.class) doubleValue];
    id range = nj_read(mode, @"hdrMode", NSObject.class);
    if (width <= 0 || height <= 0 || !isfinite(hz) || hz < 1 || hz > 1000 || !range) return false;
    *out = (NJTvMode){width, height, (uint32_t)lround(hz * 1000), nj_range(range)};
    return true;
}

static bool nj_is(NSObject *mode, const NJTvMode *b) {
    NJTvMode a;
    return nj_describe(mode, &a) && a.width == b->width && a.height == b->height && a.millihz == b->millihz &&
           a.range == b->range;
}

// Looked up each time: a TV that was unplugged comes back as another object. Throws as KVC does.
static NSObject *nj_tv_out(void) {
    Class cls = NSClassFromString(@"CADisplay");
    SEL displays = NSSelectorFromString(@"displays");
    if (![cls respondsToSelector:displays]) return nil;
    id screens = ((id (*)(id, SEL))objc_msgSend)(cls, displays);
    if (![screens isKindOfClass:NSArray.class]) return nil;
    for (NSObject *screen in screens) {
        if ([nj_read(screen, @"name", NSString.class) isEqual:@"TVOut"] &&
            [screen respondsToSelector:NSSelectorFromString(@"setCurrentMode:")]) {
            return screen;
        }
    }
    return nil;
}

// The mode the TV shows; false without a TV or without the interface.
bool nj_tv_mode(NJTvMode *current) {
    @autoreleasepool {
        @try {
            return nj_describe(nj_read(nj_tv_out(), @"currentMode", NSObject.class), current);
        } @catch (NSException *e) {
            return false;
        }
    }
}

// How many modes the TV offers. Fills in as many as there is `room` for.
size_t nj_tv_modes(NJTvMode *modes, size_t room) {
    @autoreleasepool {
        size_t count = 0;
        @try {
            for (NSObject *mode in (NSArray *)nj_read(nj_tv_out(), @"availableModes", NSArray.class)) {
                NJTvMode one;
                if (!nj_describe(mode, &one)) continue;
                if (count < room) modes[count] = one;
                count++;
            }
        } @catch (NSException *e) {
            NSLog(@"Nightjar TV mode: %@", e.reason);
        }
        return count;
    }
}

// The TV's own mode goes back as tvOS gave it, with its color format. Where the `first` try did not
// do it, as with a TV that was unplugged since, the listed one with the same numbers follows.
bool nj_tv_set_mode(const NJTvMode *wanted, bool first) {
    @autoreleasepool {
        @try {
            NSObject *screen = nj_tv_out();
            if (!screen) return false;
            NSObject *own = njHome && nj_is(njHome, wanted) ? njHome : nil;
            NSObject *mode = first ? own : nil;
            if (!mode) {
                for (NSObject *listed in (NSArray *)nj_read(screen, @"availableModes", NSArray.class)) {
                    if (nj_is(listed, wanted)) {
                        mode = listed;
                        break;
                    }
                }
            }
            mode = mode ?: own;
            if (!mode) return false;
            [screen setValue:mode forKey:@"currentMode"];
            return true;
        } @catch (NSException *e) {
            NSLog(@"Nightjar TV mode: %@", e.reason);
            return false;
        }
    }
}

// Holds on to the mode the TV shows now, which is `home`, its own. Null: the TV is back in it.
void nj_tv_hold(const NJTvMode *home) {
    njHome = nil;
    if (!home) return;
    @autoreleasepool {
        @try {
            NSObject *now = nj_read(nj_tv_out(), @"currentMode", NSObject.class);
            if (nj_is(now, home)) njHome = now;
        } @catch (NSException *e) {
            NSLog(@"Nightjar TV mode: %@", e.reason);
        }
    }
}

// Remembers the TV's own mode and the one asked for, for the next start of the app. Two nulls: the
// TV is back in its own.
void nj_tv_keep(const NJTvMode *home, const NJTvMode *asked) {
    @autoreleasepool {
        NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
        if (!home || !asked) {
            [defaults removeObjectForKey:NJKeptMode];
            return;
        }
        [defaults setObject:@[
            @(home->width), @(home->height), @(home->millihz), @(home->range),
            @(asked->width), @(asked->height), @(asked->millihz), @(asked->range),
        ] forKey:NJKeptMode];
    }
}

bool nj_tv_kept(NJTvMode *home, NJTvMode *asked) {
    @autoreleasepool {
        NSArray *kept = [NSUserDefaults.standardUserDefaults arrayForKey:NJKeptMode];
        if (kept.count != 8) return false;
        for (id value in kept) {
            if (![value isKindOfClass:NSNumber.class]) return false;
        }
        *home = (NJTvMode){[kept[0] intValue], [kept[1] intValue],
                           [kept[2] unsignedIntValue], [kept[3] unsignedIntValue]};
        *asked = (NJTvMode){[kept[4] intValue], [kept[5] intValue],
                            [kept[6] unsignedIntValue], [kept[7] unsignedIntValue]};
        return true;
    }
}

static UIBackgroundTaskIdentifier njTask;

static void nj_end_task(void) {
    if (njTask != UIBackgroundTaskInvalid) {
        [UIApplication.sharedApplication endBackgroundTask:njTask];
        njTask = UIBackgroundTaskInvalid;
    }
}

static void nj_background_turn(bool (*step)(void), int left) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 2), dispatch_get_main_queue(), ^{
        if (left > 0 && step()) {
            nj_background_turn(step, left - 1);
        } else {
            nj_end_task();
        }
    });
}

// Asks tvOS for the seconds it takes to see the TV's own mode back, and calls `step` meanwhile.
void nj_tv_finish_in_background(bool (*step)(void)) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{ njTask = UIBackgroundTaskInvalid; });
    if (njTask != UIBackgroundTaskInvalid) return;
    njTask = [UIApplication.sharedApplication beginBackgroundTaskWithName:@"Nightjar TV mode"
                                                        expirationHandler:^{ nj_end_task(); }];
    nj_background_turn(step, 16);
}
#endif // TARGET_OS_TV
