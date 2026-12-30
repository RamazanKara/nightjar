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
// The TV's own mode as tvOS gave it, for a list that no longer names it.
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

static NJTvMode nj_mode(NSObject *mode) {
    return (NJTvMode){
        [[mode valueForKey:@"width"] intValue],
        [[mode valueForKey:@"height"] intValue],
        (uint32_t)lround([[mode valueForKey:@"refreshRate"] doubleValue] * 1000),
        nj_range([mode valueForKey:@"hdrMode"]),
    };
}

static bool nj_same(NJTvMode a, NJTvMode b) {
    return a.width == b.width && a.height == b.height && a.millihz == b.millihz && a.range == b.range;
}

// Looked up each time: a TV that was unplugged comes back as another object. Throws as KVC does.
static NSObject *nj_tv_out(void) {
    Class cls = NSClassFromString(@"CADisplay");
    SEL displays = NSSelectorFromString(@"displays");
    if (![cls respondsToSelector:displays]) return nil;
    for (NSObject *screen in ((id (*)(id, SEL))objc_msgSend)(cls, displays)) {
        if ([[screen valueForKey:@"name"] isEqual:@"TVOut"] &&
            [screen respondsToSelector:NSSelectorFromString(@"setCurrentMode:")]) {
            return screen;
        }
    }
    return nil;
}

// The modes offered, up to `most`, and the current one; -1 without a TV or without the interface.
intptr_t nj_tv_modes(NJTvMode *current, NJTvMode *modes, size_t most) {
    @autoreleasepool {
        @try {
            NSObject *screen = nj_tv_out();
            NSObject *now = [screen valueForKey:@"currentMode"];
            if (!now) return -1;
            *current = nj_mode(now);
            size_t count = 0;
            for (NSObject *mode in [screen valueForKey:@"availableModes"]) {
                if (count == most) break;
                modes[count++] = nj_mode(mode);
            }
            return (intptr_t)count;
        } @catch (NSException *e) {
            return -1;
        }
    }
}

bool nj_tv_set_mode(const NJTvMode *wanted) {
    @autoreleasepool {
        @try {
            NSObject *screen = nj_tv_out();
            if (!screen) return false;
            for (NSObject *mode in [screen valueForKey:@"availableModes"]) {
                if (nj_same(nj_mode(mode), *wanted)) {
                    [screen setValue:mode forKey:@"currentMode"];
                    return true;
                }
            }
            if (njHome && nj_same(nj_mode(njHome), *wanted)) {
                [screen setValue:njHome forKey:@"currentMode"];
                return true;
            }
        } @catch (NSException *e) {
            NSLog(@"Nightjar TV mode: %@", e.reason);
        }
        return false;
    }
}

// Remembers the TV's own mode and the one asked for, also for the next start of the app. Two nulls:
// the TV is back in its own.
void nj_tv_keep(const NJTvMode *home, const NJTvMode *asked) {
    @autoreleasepool {
        NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
        if (!home || !asked) {
            njHome = nil;
            [defaults removeObjectForKey:NJKeptMode];
            return;
        }
        @try {
            NSObject *now = [nj_tv_out() valueForKey:@"currentMode"];
            if (now && nj_same(nj_mode(now), *home)) njHome = now;
        } @catch (NSException *e) {
            NSLog(@"Nightjar TV mode: %@", e.reason);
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
