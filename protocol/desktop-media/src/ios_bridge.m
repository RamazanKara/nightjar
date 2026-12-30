// Native iOS / iPadOS and tvOS platform bridge for Nightjar:
// display/ProMotion/EDR/safe-area, orientation, AVAudioSession, CoreHaptics, CoreMotion,
// NWPathMonitor, UIPasteboard (changeCount + PNG), battery, keyboard inset,
// Apple Pencil interaction, UIActivityViewController share sheet, file picker, and QR scanner.
// Compiled with `-fobjc-arc -Wall -Werror -miphoneos-version-min=16.0` (or the simulator's, or
// tvOS's `-mtvos-version-min`). What tvOS doesn't have (device motion, screen brightness,
// rotation, the microphone, the pasteboard, battery, share sheet, Pencil) answers "unavailable"
// there, so the Rust side calls the same functions on both.

#import <TargetConditionals.h>
#if TARGET_OS_IPHONE

#import <AVFoundation/AVFoundation.h>
#if TARGET_OS_TV
#import <AVKit/AVKit.h>
#import <CoreMedia/CoreMedia.h>
#endif
#import <CoreHaptics/CoreHaptics.h>
#if !TARGET_OS_TV
#import <CoreMotion/CoreMotion.h>
#import <CoreSpotlight/CoreSpotlight.h>
#endif
#import <Foundation/Foundation.h>
#import <GameController/GameController.h>
#import <Network/Network.h>
#import <QuartzCore/QuartzCore.h>
#import <Security/Security.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <objc/runtime.h>
#include <arpa/inet.h>
#include <net/if.h>
#include <netinet/in.h>
#include <sys/utsname.h>
#include <math.h>
#include <os/lock.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    uint32_t native_width;
    uint32_t native_height;
    float scale;
    float max_fps;
    float edr_current;
    float edr_potential;
    float safe_top;
    float safe_bottom;
    float safe_left;
    float safe_right;
    bool is_pad;
    bool reduce_motion;
    bool valid;
} NJIosDisplayInfo;

typedef struct {
    bool satisfied;
    bool wifi;
    bool cellular;
    bool wired;
    bool expensive;
    bool constrained;
} NJIosNetworkInfo;

// ---------------------------------------------------------------------------
// Display, ProMotion, EDR, Safe Area, Brightness & Orientation
// ---------------------------------------------------------------------------

// A scene with the app's own window. A connected monitor's scene (ios_bridge/monitor.m) is none.
static bool nj_ios_is_app_scene(UIScene *scene) {
    return [scene isKindOfClass:[UIWindowScene class]] &&
        [scene.session.role isEqualToString:UIWindowSceneSessionRoleApplication];
}

static UIScreen *nj_ios_screen_for_window(void *ui_window) {
    if (ui_window) {
        UIWindow *win = (__bridge UIWindow *)ui_window;
        UIScreen *screen = win.windowScene.screen ?: win.screen;
        if (screen) {
            return screen;
        }
    }
    for (UIScene *scene in [UIApplication sharedApplication].connectedScenes) {
        if (nj_ios_is_app_scene(scene)) {
            UIWindowScene *ws = (UIWindowScene *)scene;
            if (ws.activationState == UISceneActivationStateForegroundActive && ws.screen) {
                return ws.screen;
            }
        }
    }
    for (UIScene *scene in [UIApplication sharedApplication].connectedScenes) {
        if (nj_ios_is_app_scene(scene)) {
            UIWindowScene *ws = (UIWindowScene *)scene;
            if (ws.screen) {
                return ws.screen;
            }
        }
    }
    return nil;
}

UIWindow *nj_ios_active_window(void *ui_window) {
    if (ui_window) {
        return (__bridge UIWindow *)ui_window;
    }
    for (UIScene *scene in [UIApplication sharedApplication].connectedScenes) {
        if (nj_ios_is_app_scene(scene)) {
            UIWindowScene *ws = (UIWindowScene *)scene;
            for (UIWindow *w in ws.windows) {
                if (w.isKeyWindow) {
                    return w;
                }
            }
            if (ws.windows.firstObject) {
                return ws.windows.firstObject;
            }
        }
    }
    return nil;
}

#if TARGET_OS_TV
// UIKit takes the app switcher snapshot before SDL can draw another frame.
// Keep the sign-in code covered until the foreground launcher has redrawn.
void nj_tv_cover_login(bool hide) {
    static UIView *cover;
    if (!hide) {
        [cover removeFromSuperview];
        cover = nil;
    } else if (!cover) {
        UIWindow *window = nj_ios_active_window(NULL);
        if (!window) return;
        cover = [[UIView alloc] initWithFrame:window.bounds];
        cover.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
        cover.backgroundColor = UIColor.blackColor;
        cover.userInteractionEnabled = NO;
        [window addSubview:cover];
    }
}
#else
bool nj_ios_exclude_backup(const char *path) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:YES relativeToURL:nil];
        return [url setResourceValue:@YES forKey:NSURLIsExcludedFromBackupKey error:nil];
    }
}
#endif

bool nj_ios_display_info(void *ui_window, NJIosDisplayInfo *out) {
    if (!out) {
        return false;
    }
    memset(out, 0, sizeof(*out));
    @autoreleasepool {
        UIWindow *win = nj_ios_active_window(ui_window);
        UIScreen *screen = nj_ios_screen_for_window(ui_window);
        if (!screen) {
            return false;
        }
        CGSize nativePx = screen.nativeBounds.size;
        CGSize logical = win ? win.bounds.size : screen.bounds.size;
        // nativeBounds is always portrait on iPhone/iPad; orient it to match current window aspect.
        bool wantLandscape = logical.width > logical.height;
        bool nativeLandscape = nativePx.width > nativePx.height;
        CGFloat nw = wantLandscape != nativeLandscape ? nativePx.height : nativePx.width;
        CGFloat nh = wantLandscape != nativeLandscape ? nativePx.width : nativePx.height;
        out->native_width = (uint32_t)(nw > 0 ? nw : 0);
        out->native_height = (uint32_t)(nh > 0 ? nh : 0);
        out->scale = (float)screen.scale;
        out->max_fps = (float)screen.maximumFramesPerSecond;
        out->edr_current = (float)screen.currentEDRHeadroom;
        out->edr_potential = (float)screen.potentialEDRHeadroom;
        if (win) {
            UIEdgeInsets insets = win.safeAreaInsets;
            out->safe_top = (float)insets.top;
            out->safe_bottom = (float)insets.bottom;
            out->safe_left = (float)insets.left;
            out->safe_right = (float)insets.right;
        }
        out->is_pad = ([UIDevice currentDevice].userInterfaceIdiom == UIUserInterfaceIdiomPad);
        out->reduce_motion = UIAccessibilityIsReduceMotionEnabled() ? true : false;
        out->valid = true;
        return true;
    }
}

#if !TARGET_OS_TV
// iPhone Duo: the active fold (a division reserved region, active only while the phone is
// partially open) across the window, in window points, as x, y, width, height. False when there
// is none, before iOS 27.1, or when built with an SDK older than iOS 27.1.
static bool nj_ios_query_fold(UIWindow *win, float *out_rect) {
#if __IPHONE_OS_VERSION_MAX_ALLOWED >= 270100
    if (@available(iOS 27.1, *)) {
        @autoreleasepool {
            UIView *view = win.rootViewController.view ?: win;
            NSArray<UIViewReservedRegion *> *regions =
                [view reservedRegionsOfKind:[UIViewReservedRegionKind divisionRegionKind]];
            for (UIViewReservedRegion *region in regions) {
                if (!region.isActive) {
                    continue;
                }
                CGRect frame = [view convertRect:region.frame toView:win];
                out_rect[0] = (float)frame.origin.x;
                out_rect[1] = (float)frame.origin.y;
                out_rect[2] = (float)frame.size.width;
                out_rect[3] = (float)frame.size.height;
                return true;
            }
        }
    }
#else
    (void)win;
    (void)out_rect;
#endif
    return false;
}

// nj_ios_query_fold for callers that ask every frame: UIKit is asked again after a tenth of a
// second, or at once when the window's size changed. Main thread only.
bool nj_ios_fold_division(void *ui_window, float *out_rect) {
    static CFTimeInterval asked = 0.0;
    static CGSize size;
    static bool folded = false;
    static float rect[4];
    if (!out_rect) {
        return false;
    }
    UIWindow *win = nj_ios_active_window(ui_window);
    if (!win) {
        return false;
    }
    CFTimeInterval now = CACurrentMediaTime();
    CGSize current = win.bounds.size;
    if (asked == 0.0 || now - asked >= 0.1 || !CGSizeEqualToSize(size, current)) {
        asked = now;
        size = current;
        folded = nj_ios_query_fold(win, rect);
    }
    if (folded) {
        memcpy(out_rect, rect, sizeof(rect));
    }
    return folded;
}

// Whether this phone folds (iPhone Duo): known by its model, or by a division reserved region in its
// window, active or not. The region alone is not enough: closed, the outer screen's window has none,
// so an app started closed would not know the phone. Nightjar changes its behaviour only where this
// is true. Remembered once seen.
// The decoder worker reads this flag when it sets up VideoToolbox.
static _Atomic bool g_foldable = false;

static bool nj_ios_model_folds(void) {
    static bool folds = false;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        struct utsname machine;
        NSString *model = uname(&machine) == 0 ? @(machine.machine) : nil;
#if TARGET_OS_SIMULATOR
        model = NSProcessInfo.processInfo.environment[@"SIMULATOR_MODEL_IDENTIFIER"] ?: model;
#endif
        folds = [model isEqualToString:@"iPhone19,4"];
    });
    return folds;
}

// What is known so far, without asking UIKit (cheap, every frame).
bool nj_ios_known_foldable(void) {
    return g_foldable || nj_ios_model_folds();
}

// The contact radius of a UITouch that UIKit is delivering now, in points.
float nj_ios_touch_radius(void *touch) {
    UITouch *live = (__bridge UITouch *)touch;
    return live ? (float)live.majorRadius : 0.0f;
}

// Asks iOS for the screen's full refresh rate while `hold`, and lets go after. SDL's own display link
// accepts anything from two thirds of it up, so iOS drops a 120 Hz screen to 80 Hz in the middle of a
// scroll and pages shake; a second link that takes nothing less keeps the screen, and with it SDL's
// link, at full rate. Main thread only.
@interface NJFullRateHold : NSObject
@property (nonatomic, strong) CADisplayLink *link;
- (void)tick:(CADisplayLink *)sender;
@end
@implementation NJFullRateHold
- (void)tick:(CADisplayLink *)sender {
    (void)sender;
}
@end

void nj_ios_hold_full_rate(bool hold) {
    static NJFullRateHold *holder = nil;
    if (!holder) {
        if (!hold) {
            return;
        }
        holder = [NJFullRateHold new];
        holder.link = [CADisplayLink displayLinkWithTarget:holder selector:@selector(tick:)];
        holder.link.paused = YES;
        [holder.link addToRunLoop:[NSRunLoop mainRunLoop] forMode:NSRunLoopCommonModes];
    }
    if (holder.link.paused != hold) {
        return;
    }
    if (hold) {
        // Read again at each start: the two screens of an iPhone Duo may differ.
        float full = (float)nj_ios_screen_for_window(NULL).maximumFramesPerSecond;
        if (full <= 0.0f) {
            return;
        }
        holder.link.preferredFrameRateRange = CAFrameRateRangeMake(full, full, full);
    }
    holder.link.paused = !hold;
}

// Keeps the app running for a while after it leaves the front, while `wanted`: iOS then grants some
// seconds, not minutes. It ends the app if a task is still open when they are over, so the handler
// closes it. Main thread only, as iOS calls the handler there.
void nj_ios_finish_in_background(bool wanted) {
#if TARGET_OS_TV
    (void)wanted;
#else
    static UIBackgroundTaskIdentifier task;
    static bool open = false;
    UIApplication *app = UIApplication.sharedApplication;
    if (wanted == open) {
        return;
    }
    if (!wanted) {
        open = false;
        UIBackgroundTaskIdentifier closing = task;
        task = UIBackgroundTaskInvalid;
        [app endBackgroundTask:closing];
        return;
    }
    __block UIBackgroundTaskIdentifier my_task = UIBackgroundTaskInvalid;
    my_task = [app beginBackgroundTaskWithName:@"File transfer"
                             expirationHandler:^{
                                 UIBackgroundTaskIdentifier expired = my_task;
                                 my_task = UIBackgroundTaskInvalid;
                                 if (expired == UIBackgroundTaskInvalid) {
                                     return;
                                 }
                                 if (open && task == expired) {
                                     open = false;
                                     task = UIBackgroundTaskInvalid;
                                 }
                                 [UIApplication.sharedApplication endBackgroundTask:expired];
                             }];
    task = my_task;
    open = my_task != UIBackgroundTaskInvalid;
#endif
}

// Lets the screen rest while the home screen stands still, and wakes it. `callback_link` is SDL's display
// link for the app's callbacks (patches/ios-display-rest.patch), which asks for 80 Hz at least on a
// ProMotion screen, whether a pixel changes or not. Main thread only; cheap when nothing changes.
void nj_ios_rest_display(void *callback_link, bool rest) {
    static bool resting = false;
    static CAFrameRateRange awake;
    CADisplayLink *link = (__bridge CADisplayLink *)callback_link;
    if (!link || rest == resting) {
        return;
    }
    if (rest) {
        awake = link.preferredFrameRateRange;
        // 30 callbacks a second still show a PC that comes online at once.
        link.preferredFrameRateRange = CAFrameRateRangeMake(10.0f, 30.0f, 30.0f);
    } else {
        link.preferredFrameRateRange = awake;
    }
    resting = rest;
}

// iPhone Duo: the window takes the keyboard focus again when a fold left the app in front without it.
// SDL follows the key window's notifications only, so one is sent again where UIKit still counts the
// window as key. Does nothing while the app is not active or another window (an alert) is key.
bool nj_ios_regain_key(void *ui_window) {
    @autoreleasepool {
        UIWindow *win = nj_ios_active_window(ui_window);
        UIWindowScene *scene = win.windowScene;
        if (!scene || scene.activationState != UISceneActivationStateForegroundActive) {
            return false;
        }
        for (UIWindow *other in scene.windows) {
            if (other != win && other.isKeyWindow) {
                return false;
            }
        }
        if (win.isKeyWindow) {
            [[NSNotificationCenter defaultCenter] postNotificationName:UIWindowDidBecomeKeyNotification object:win];
        } else {
            [win makeKeyWindow];
        }
        return true;
    }
}

// iPhone Duo: SDL gives its Metal layer the scale of the screen it was made on and keeps it, while it
// counts the window's pixels with the scale of the screen the window is on now. The two screens differ
// (3 outside, about 2.81 inside), so after a fold the picture missed the edges or ran past them. The
// layer takes the lit screen's scale; true when that changed it.
bool nj_ios_match_screen_scale(void *ui_window) {
    @autoreleasepool {
        UIWindow *win = nj_ios_active_window(ui_window);
        UIView *view = win.rootViewController.view;
        CGFloat scale = win.windowScene.screen.nativeScale;
        if (scale <= 0 || ![view.layer isKindOfClass:[CAMetalLayer class]] || fabs(view.layer.contentsScale - scale) < 0.001) {
            return false;
        }
        view.layer.contentsScale = scale;
        // SDL sets the drawable's size as it lays the view out.
        [view setNeedsLayout];
        [view layoutIfNeeded];
        return true;
    }
}

bool nj_ios_is_foldable(void *ui_window) {
    if (nj_ios_known_foldable()) {
        return true;
    }
#if __IPHONE_OS_VERSION_MAX_ALLOWED >= 270100
    if (@available(iOS 27.1, *)) {
        @autoreleasepool {
            UIWindow *win = nj_ios_active_window(ui_window);
            if (!win) {
                return false;
            }
            UIView *view = win.rootViewController.view ?: win;
            NSArray<UIViewReservedRegion *> *regions =
                [view reservedRegionsOfKind:[UIViewReservedRegionKind divisionRegionKind]
                                    options:UIViewReservedRegionQueryOptionsIncludeInactive];
            g_foldable = regions.count > 0;
        }
    }
#else
    (void)ui_window;
#endif
    return g_foldable;
}

#endif // !TARGET_OS_TV

// SDL's view while a program that reads the screen runs, else NULL.
void *nj_ios_screen_reader_view(void *ui_window) {
    if (!ui_window ||
        !(UIAccessibilityIsVoiceOverRunning() || UIAccessibilityIsSwitchControlRunning() ||
          UIAccessibilityIsSpeakScreenEnabled())) {
        return NULL;
    }
    UIWindow *window = (__bridge UIWindow *)ui_window;
    return (__bridge void *)window.rootViewController.viewIfLoaded;
}

bool nj_ios_reduces_motion(void) {
    @autoreleasepool {
        return UIAccessibilityIsReduceMotionEnabled() ? true : false;
    }
}

#if !TARGET_OS_TV
static bool g_brightness_boosted = false;
static CGFloat g_saved_brightness = -1.0;

void nj_ios_set_hdr_brightness(void *ui_window, bool boost) {
    @autoreleasepool {
        UIScreen *screen = nj_ios_screen_for_window(ui_window);
        if (!screen) {
            return;
        }
        if (boost) {
            if (!g_brightness_boosted) {
                g_saved_brightness = screen.brightness;
                g_brightness_boosted = true;
            }
            screen.brightness = 1.0;
        } else if (g_brightness_boosted) {
            if (g_saved_brightness >= 0.0 && g_saved_brightness <= 1.0) {
                screen.brightness = g_saved_brightness;
            }
            g_brightness_boosted = false;
            g_saved_brightness = -1.0;
        }
    }
}

// iPhone Duo: SDL answers UIKit from its orientation hint, which holds the outer screen only. On the
// inner one iOS turns the window all the same, as on an iPad, unless the view controller asks for its
// orientation to be locked (iOS 26). SDL's has no such answer, so it gets one here.
static bool g_stay_sideways = false;

// The lock holds one landscape, not both: it lets go for as long as a turn to the other one takes.
static bool g_turning_around = false;

static BOOL nj_ios_prefers_lock(UIViewController *controller, SEL selector) {
    (void)selector;
    CGSize size = controller.view.bounds.size;
    // A window still upright has to turn first.
    return g_stay_sideways && !g_turning_around && size.width > size.height;
}

// Whether the hand holds the phone the other way around than the sideways window stands. The outer
// screen is an iPhone's: the device's left is the interface's right. The inner one is built in a
// quarter turn from it, so there the device counts as upright while that screen lies sideways.
static bool nj_ios_is_turned_around(void) {
    UIWindow *window = nj_ios_active_window(NULL);
    UIInterfaceOrientation now = window.windowScene.interfaceOrientation;
    UIDeviceOrientation held = UIDevice.currentDevice.orientation;
    CGSize size = window.bounds.size;
    bool inner = MIN(size.width, size.height) >= 600.0;
    UIDeviceOrientation against_left = inner ? UIDeviceOrientationPortraitUpsideDown : UIDeviceOrientationLandscapeLeft;
    UIDeviceOrientation against_right = inner ? UIDeviceOrientationPortrait : UIDeviceOrientationLandscapeRight;
    return (held == against_left && now == UIInterfaceOrientationLandscapeLeft)
        || (held == against_right && now == UIInterfaceOrientationLandscapeRight);
}

void nj_ios_orientations_changed(void *ui_window, bool stay_sideways);

static void nj_ios_set_turning_around(bool turning) {
    g_turning_around = turning;
    nj_ios_orientations_changed(NULL, true);
}

// Looks every quarter second during a stream whether the hand turned the phone around. Twice in a
// row before it acts: folding and opening the phone report the other landscape for a moment.
static const unsigned kLooksToTurn = 2;
static const unsigned kLooksToHold = 4;

static void nj_ios_watch_the_hand(void) {
    static dispatch_source_t timer;
    static unsigned looks = 0;
    // Nothing to look for while the window may turn, as after a stream.
    if (!g_stay_sideways) {
        if (timer) {
            dispatch_source_cancel(timer);
            timer = nil;
        }
        looks = 0;
        g_turning_around = false;
        return;
    }
    if (timer) {
        return;
    }
    timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 0), 250 * NSEC_PER_MSEC, 50 * NSEC_PER_MSEC);
    dispatch_source_set_event_handler(timer, ^{
        if (g_turning_around) {
            // By then the window has turned, and is held there.
            if (++looks >= kLooksToHold) {
                looks = 0;
                nj_ios_set_turning_around(false);
            }
        } else if (!nj_ios_is_turned_around()) {
            looks = 0;
        } else if (++looks >= kLooksToTurn) {
            looks = 0;
            nj_ios_set_turning_around(true);
        }
    });
    dispatch_resume(timer);
}

// UIKit asks again which ways the window may turn: after SDL's hint changed, and after the window
// took another size.
void nj_ios_orientations_changed(void *ui_window, bool stay_sideways) {
    @autoreleasepool {
        g_stay_sideways = stay_sideways;
        if (@available(iOS 26.0, *)) {
            nj_ios_watch_the_hand();
        }
        UIViewController *controller = nj_ios_active_window(ui_window).rootViewController;
        if (!controller) {
            return;
        }
        if (@available(iOS 26.0, *)) {
            class_addMethod([controller class], @selector(prefersInterfaceOrientationLocked), (IMP)nj_ios_prefers_lock, "B@:");
            // By name, as the iOS 18 SDK does not declare it.
            [controller performSelector:@selector(setNeedsUpdateOfPrefersInterfaceOrientationLocked)];
        }
        [controller setNeedsUpdateOfSupportedInterfaceOrientations];
    }
}

// The window took another size: one that has just turned sideways can be held there.
void nj_ios_window_turned(void *ui_window) {
    if (g_stay_sideways) {
        nj_ios_orientations_changed(ui_window, true);
    }
}

// mode: 0=Auto, 1=Landscape, 2=Portrait, 3=Rotate(All), 4=ReverseLandscape, 5=LandscapeFlip
void nj_ios_request_orientation(void *ui_window, int32_t mode) {
    @autoreleasepool {
        UIWindow *win = nj_ios_active_window(ui_window);
        UIWindowScene *ws = win.windowScene;
        if (!ws) {
            return;
        }
        UIInterfaceOrientationMask mask = UIInterfaceOrientationMaskAll;
        bool isPad = ([UIDevice currentDevice].userInterfaceIdiom == UIUserInterfaceIdiomPad);
        switch (mode) {
            case 0:
                mask = isPad ? UIInterfaceOrientationMaskAll : UIInterfaceOrientationMaskLandscape;
                break;
            case 1:
                mask = UIInterfaceOrientationMaskLandscapeRight;
                break;
            case 2:
                mask = UIInterfaceOrientationMaskPortrait;
                break;
            case 3:
                mask = UIInterfaceOrientationMaskAll;
                break;
            case 4:
                mask = UIInterfaceOrientationMaskLandscapeLeft;
                break;
            case 5:
                mask = UIInterfaceOrientationMaskLandscape;
                break;
            default:
                mask = UIInterfaceOrientationMaskAll;
                break;
        }
        UIWindowSceneGeometryPreferencesIOS *prefs =
            [[UIWindowSceneGeometryPreferencesIOS alloc] initWithInterfaceOrientations:mask];
        [ws requestGeometryUpdateWithPreferences:prefs errorHandler:^(NSError *error) {
            (void)error;
        }];
    }
}

#else
void nj_ios_set_hdr_brightness(void *ui_window, bool boost) {
    (void)ui_window;
    (void)boost;
}

void nj_ios_request_orientation(void *ui_window, int32_t mode) {
    (void)ui_window;
    (void)mode;
}
#endif // !TARGET_OS_TV

// ---------------------------------------------------------------------------
// Apple TV: the HDR display mode
// ---------------------------------------------------------------------------

#if TARGET_OS_TV
// Experimental tvOS port based on lajoerkk/moonlight-120hz (9397c4c).
// Keep private display objects on the main thread. Only publish verified rates to Rust.
#import <stdatomic.h>
#import <objc/message.h>
static _Atomic(float) njVerifiedHz;
// Static strings only. The renderer can read diagnostics without touching UIKit.
static _Atomic(const char *) njStatus = "No 120 Hz request";
const char *nj_tv_mode_status(void) {
    return atomic_load(&njStatus);
}
static NSObject *njOutput, *njSavedMode;
static NSUInteger njGeneration;

float nj_tv_verified_hz(void) {
    return atomic_load(&njVerifiedHz);
}

static BOOL njSameMode(id a, id b) {
    for (NSString *key in @[@"width", @"height", @"hdrMode", @"refreshRate"]) {
        if (![[a valueForKey:key] isEqual:[b valueForKey:key]]) return NO;
    }
    return YES;
}

static void njRestoreMode(void) {
    if (!njSavedMode) return;
    atomic_store(&njVerifiedHz, 0);
    NSUInteger generation = ++njGeneration;
    @try {
        [njOutput setValue:njSavedMode forKey:@"currentMode"];
    } @catch (NSException *e) {
        NSLog(@"Nightjar HDMI restore: %@", e.reason);
    }
    // Retry after the link settles, unless another stream has already started.
    for (NSNumber *delay in @[@0.35, @1.5, @3.0]) {
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(delay.doubleValue * NSEC_PER_SEC)),
                       dispatch_get_main_queue(), ^{
            if (generation != njGeneration || !njSavedMode) return;
            @try {
                if (njSameMode([njOutput valueForKey:@"currentMode"], njSavedMode)) {
                    njOutput = njSavedMode = nil;
                } else {
                    [njOutput setValue:njSavedMode forKey:@"currentMode"];
                }
            } @catch (NSException *e) {
                NSLog(@"Nightjar HDMI retry: %@", e.reason);
            }
        });
    }
}

static BOOL njTryFastMode(UIWindow *window, int w, int h, BOOL hdr) {
    atomic_store(&njStatus, "App in background");
    if (UIApplication.sharedApplication.applicationState == UIApplicationStateBackground) return NO;
    atomic_store(&njStatus, "CADisplay unavailable");
    @try {
        Class cls = NSClassFromString(@"CADisplay");
        SEL displays = NSSelectorFromString(@"displays");
        if (![cls respondsToSelector:displays]) return NO;
        NSArray *outputs = ((id (*)(id, SEL))objc_msgSend)(cls, displays);
        atomic_store(&njStatus, "TVOut unavailable");
        for (NSObject *screen in outputs) {
            if (![[screen valueForKey:@"name"] isEqual:@"TVOut"] ||
                ![screen respondsToSelector:NSSelectorFromString(@"setCurrentMode:")]) continue;
            NSObject *current = [screen valueForKey:@"currentMode"];
            if (!current) continue;
            atomic_store(&njStatus, hdr ? "No matching 120 Hz HDR10 mode" : "No matching 120 Hz SDR mode");
            for (NSObject *mode in [screen valueForKey:@"availableModes"]) {
                double hz = [[mode valueForKey:@"refreshRate"] doubleValue];
                if (!(fabs(hz - 120) < 0.2) ||
                    [[mode valueForKey:@"width"] intValue] != w ||
                    [[mode valueForKey:@"height"] intValue] != h ||
                    ![[[mode valueForKey:@"hdrMode"] description] isEqual:(hdr ? @"HDR10" : @"SDR")]) continue;
                static dispatch_once_t once;
                dispatch_once(&once, ^{
                    for (NSString *name in @[UIApplicationDidEnterBackgroundNotification,
                                             UIApplicationWillTerminateNotification,
                                             UISceneDidEnterBackgroundNotification]) {
                        [NSNotificationCenter.defaultCenter addObserverForName:name object:nil
                            queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
                                njRestoreMode();
                            }];
                    }
                });
                if (!njSavedMode || njOutput != screen) njSavedMode = current;
                njOutput = screen;
                NSUInteger generation = ++njGeneration;
                atomic_store(&njVerifiedHz, 0);
                atomic_store(&njStatus, "Requesting 120 Hz");
                if (window.avDisplayManager.preferredDisplayCriteria)
                    window.avDisplayManager.preferredDisplayCriteria = nil;
                [screen setValue:mode forKey:@"currentMode"];
                for (NSNumber *delay in @[@0.1, @0.6, @2.0, @5.0]) {
                    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(delay.doubleValue * NSEC_PER_SEC)),
                                   dispatch_get_main_queue(), ^{
                        if (generation != njGeneration) return;
                        @try {
                            id actual = [screen valueForKey:@"currentMode"];
                            BOOL ok = njSameMode(actual, mode);
                            atomic_store(&njStatus, ok ? (hdr ? "120 Hz HDR10 verified" : "120 Hz SDR verified")
                                                      : "120 Hz switch not confirmed");
                            atomic_store(&njVerifiedHz, ok ? (float)hz : 0);
                            NSLog(@"Nightjar HDMI %@x%@ @ %@ Hz %@", [actual valueForKey:@"width"],
                                  [actual valueForKey:@"height"], [actual valueForKey:@"refreshRate"],
                                  [actual valueForKey:@"hdrMode"]);
                            if (!ok && delay.doubleValue >= 5) njRestoreMode();
                        } @catch (NSException *e) {
                            atomic_store(&njStatus, "HDMI readback failed");
                            njRestoreMode();
                        }
                    });
                }
                return YES;
            }
        }
    } @catch (NSException *e) {
        atomic_store(&njStatus, "tvOS display API error");
        NSLog(@"Nightjar HDMI request: %@", e.reason);
    }
    return NO;
}

void nj_tv_display(
    void *ui_window, bool *eligible, bool *matching, float *headroom, float *max_fps
) {
    UIWindow *window = (__bridge UIWindow *)ui_window;
    *eligible = AVPlayer.eligibleForHDRPlayback;
    *matching = window.avDisplayManager.isDisplayCriteriaMatchingEnabled;
    *headroom = (float)window.screen.currentEDRHeadroom;
    if (max_fps) {
        *max_fps = (float)window.screen.maximumFramesPerSecond;
    }
}

// Requests a stream-aware display mode (exact dimensions, fractional refresh rate, and SDR Rec.709
// vs HDR10 BT.2020/PQ dynamic range independently), or releases the request (`active == false`) so
// Apple TV returns to its menu mode. tvOS honors it only as its Match Content settings allow.
bool nj_tv_set_display_criteria(
    void *ui_window, bool active, int32_t width, int32_t height, float refresh_hz, bool hdr
) {
    @autoreleasepool {
        UIWindow *window = (__bridge UIWindow *)ui_window;
        if (!window) {
            return false;
        }
        if (active && fabsf(refresh_hz - 120) < 0.2f &&
            ((width == 1920 && height == 1080) || (width == 2560 && height == 1440)) &&
            njTryFastMode(window, width, height, hdr)) return true;
        if (!active || fabsf(refresh_hz - 120) >= 0.2f)
            atomic_store(&njStatus, "No 120 Hz request");
        njRestoreMode();
        if (!active) {
            window.avDisplayManager.preferredDisplayCriteria = nil;
            return true;
        }
        int32_t w = width > 0 ? width : 3840;
        int32_t h = height > 0 ? height : 2160;
        float rate = (refresh_hz >= 1.0f && isfinite(refresh_hz))
            ? refresh_hz
            : (float)window.screen.maximumFramesPerSecond;
        NSDictionary *colour = hdr
            ? @{
                (__bridge id)kCMFormatDescriptionExtension_ColorPrimaries :
                    (__bridge id)kCMFormatDescriptionColorPrimaries_ITU_R_2020,
                (__bridge id)kCMFormatDescriptionExtension_TransferFunction :
                    (__bridge id)kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ,
                (__bridge id)kCMFormatDescriptionExtension_YCbCrMatrix :
                    (__bridge id)kCMFormatDescriptionYCbCrMatrix_ITU_R_2020,
            }
            : @{
                (__bridge id)kCMFormatDescriptionExtension_ColorPrimaries :
                    (__bridge id)kCMFormatDescriptionColorPrimaries_ITU_R_709_2,
                (__bridge id)kCMFormatDescriptionExtension_TransferFunction :
                    (__bridge id)kCMFormatDescriptionTransferFunction_ITU_R_709_2,
                (__bridge id)kCMFormatDescriptionExtension_YCbCrMatrix :
                    (__bridge id)kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2,
            };
        CMVideoFormatDescriptionRef format = NULL;
        OSStatus status = CMVideoFormatDescriptionCreate(
            kCFAllocatorDefault, kCMVideoCodecType_HEVC, w, h,
            (__bridge CFDictionaryRef)colour, &format);
        if (status != noErr) {
            fprintf(stderr, "nightjar: Apple TV display criteria: no format description (%d)\n", (int)status);
            return false;
        }
        AVDisplayCriteria *criteria =
            [[AVDisplayCriteria alloc] initWithRefreshRate:rate formatDescription:format];
        CFRelease(format);
        if (!criteria) {
            return false;
        }
        window.avDisplayManager.preferredDisplayCriteria = criteria;
        return true;
    }
}
#endif // TARGET_OS_TV

// ---------------------------------------------------------------------------
// AVAudioSession, Mic Permission, Interruption & Route Change Tracking
// ---------------------------------------------------------------------------

static _Atomic uint64_t g_audio_route_gen = 1;
static _Atomic bool g_audio_interrupted = false;
static _Atomic bool g_audio_session_wanted = false;
static _Atomic bool g_audio_last_with_mic = false;
static _Atomic bool g_audio_last_allow_bt = false;
// Counts every configuration, the end of the session and its return after an interruption, so an
// older retry stops.
static _Atomic unsigned g_audio_session_gen = 0;

bool nj_ios_audio_configure(bool with_mic, bool allow_bluetooth);
#if !TARGET_OS_TV
// True while the active stream uses the microphone with Bluetooth HFP disabled, so route changes
// and interruption recovery keep the built-in microphone pinned whenever no wired headset or USB
// microphone is connected, while stereo audio stays on A2DP.
static _Atomic bool g_audio_prefer_builtin_mic = false;

static void nj_ios_audio_clear_preferred_input(AVAudioSession *session) {
    if (session.preferredInput != nil) {
        NSError *err = nil;
        if (![session setPreferredInput:nil error:&err]) {
            NSLog(@"Nightjar AVAudioSession setPreferredInput(nil) failed: %@", err);
        }
    }
}

static void nj_ios_audio_apply_preferred_input(
    AVAudioSession *session,
    bool prefer_builtin,
    bool skip_if_preferred
) {
    if (!prefer_builtin) {
        nj_ios_audio_clear_preferred_input(session);
        return;
    }
    AVAudioSessionPortDescription *builtin_mic = nil;
    for (AVAudioSessionPortDescription *port in session.availableInputs) {
        AVAudioSessionPort type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortHeadsetMic] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) {
            // Preserve plugged-in wired headset and USB-C microphones by clearing any built-in
            // override so iOS routes input to the external wired/USB microphone normally.
            nj_ios_audio_clear_preferred_input(session);
            return;
        }
        if (builtin_mic == nil && [type isEqualToString:AVAudioSessionPortBuiltInMic]) {
            builtin_mic = port;
        }
    }
    if (builtin_mic == nil) {
        return;
    }
    bool already_preferred = [session.preferredInput.UID isEqualToString:builtin_mic.UID];
    AVAudioSessionPortDescription *current_input = session.currentRoute.inputs.firstObject;
    bool active_is_builtin =
        [current_input.portType isEqualToString:AVAudioSessionPortBuiltInMic];
    // Avoid re-triggering AVAudioSessionRouteChangeNotification when the built-in mic
    // is already preferred and active (or on our own override notification).
    if (already_preferred && (active_is_builtin || skip_if_preferred)) {
        return;
    }
    NSError *err = nil;
    if (![session setPreferredInput:builtin_mic error:&err]) {
        NSLog(@"Nightjar AVAudioSession setPreferredInput(built-in mic) failed: %@", err);
    }
}
#endif

// A call that goes on refuses the session when the app returns, and its end tells nothing to a
// session that was never active. Asks again every two seconds until the sound is ours or no longer
// wanted. Only activates: setting the category again would reroute sound that plays.
static void nj_ios_audio_ask_again(unsigned gen) {
    dispatch_after(
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)(2 * NSEC_PER_SEC)),
        dispatch_get_global_queue(QOS_CLASS_UTILITY, 0),
        ^{
            if (gen != atomic_load(&g_audio_session_gen) || !atomic_load(&g_audio_session_wanted)) {
                return;
            }
            AVAudioSession *session = [AVAudioSession sharedInstance];
            if (![session setActive:YES error:nil]) {
                nj_ios_audio_ask_again(gen);
            } else if (!atomic_load(&g_audio_session_wanted)) {
                // The stream ended while iOS decided.
                [session setActive:NO
                       withOptions:AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
                             error:nil];
            } else {
#if !TARGET_OS_TV
                if (atomic_load(&g_audio_prefer_builtin_mic)) {
                    nj_ios_audio_apply_preferred_input(session, true, false);
                }
#endif
                atomic_fetch_add(&g_audio_route_gen, 1);
                atomic_store(&g_audio_interrupted, false);
            }
        });
}

static void nj_ios_install_audio_observers(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
        [nc addObserverForName:AVAudioSessionInterruptionNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *note) {
            NSNumber *typeNum = note.userInfo[AVAudioSessionInterruptionTypeKey];
            if (!typeNum) return;
            AVAudioSessionInterruptionType type =
                (AVAudioSessionInterruptionType)typeNum.unsignedIntegerValue;
            if (type == AVAudioSessionInterruptionTypeBegan) {
                atomic_store(&g_audio_interrupted, true);
            } else if (type == AVAudioSessionInterruptionTypeEnded) {
                if (atomic_load(&g_audio_session_wanted)) {
                    // A second interruption can still own the output. Retry just as at launch,
                    // and let the successful activation tell the output when to reopen.
                    unsigned gen = atomic_fetch_add(&g_audio_session_gen, 1) + 1;
                    AVAudioSession *session = [AVAudioSession sharedInstance];
                    if (![session setActive:YES error:nil]) {
                        atomic_store(&g_audio_interrupted, true);
                        nj_ios_audio_ask_again(gen);
                        return;
                    }
#if !TARGET_OS_TV
                    if (atomic_load(&g_audio_prefer_builtin_mic)) {
                        nj_ios_audio_apply_preferred_input(session, true, false);
                    }
#endif
                    atomic_fetch_add(&g_audio_route_gen, 1);
                }
                // Last: setActive can wait, and until then the output has a reason to be silent.
                atomic_store(&g_audio_interrupted, false);
            }
        }];
        [nc addObserverForName:AVAudioSessionMediaServicesWereResetNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *note) {
            (void)note;
            // mediaserverd restarted: AVAudioSession reset its category/mode/buffer/input and
            // invalidated active AudioUnits. Re-apply our last active configuration and bump the
            // route generation so both playback and microphone streams reopen cleanly.
            if (atomic_load(&g_audio_session_wanted)) {
                bool with_mic = atomic_load(&g_audio_last_with_mic);
                bool allow_bt = atomic_load(&g_audio_last_allow_bt);
                nj_ios_audio_configure(with_mic, allow_bt);
                atomic_fetch_add(&g_audio_route_gen, 1);
            }
        }];
        [nc addObserverForName:AVAudioSessionRouteChangeNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *note) {
#if !TARGET_OS_TV
            if (atomic_load(&g_audio_session_wanted) &&
                atomic_load(&g_audio_prefer_builtin_mic)) {
                NSNumber *reasonNum = note.userInfo[AVAudioSessionRouteChangeReasonKey];
                AVAudioSessionRouteChangeReason reason = reasonNum
                    ? (AVAudioSessionRouteChangeReason)reasonNum.unsignedIntegerValue
                    : AVAudioSessionRouteChangeReasonUnknown;
                bool is_override = (reason == AVAudioSessionRouteChangeReasonOverride);
                nj_ios_audio_apply_preferred_input(
                    [AVAudioSession sharedInstance], true, is_override);
            }
#else
            (void)note;
#endif
            atomic_fetch_add(&g_audio_route_gen, 1);
        }];
    });
}

bool nj_ios_audio_configure(bool with_mic, bool allow_bluetooth) {
    @autoreleasepool {
        nj_ios_install_audio_observers();
        AVAudioSession *session = [AVAudioSession sharedInstance];
        NSError *err = nil;
#if TARGET_OS_TV
        // An Apple TV has no microphone to forward: playback only.
        (void)with_mic;
        (void)allow_bluetooth;
        AVAudioSessionCategory category = AVAudioSessionCategoryPlayback;
        AVAudioSessionMode mode = AVAudioSessionModeDefault;
        AVAudioSessionCategoryOptions opts = 0;
#else
        AVAudioSessionCategory category = with_mic
            ? AVAudioSessionCategoryPlayAndRecord
            : AVAudioSessionCategoryPlayback;
        // AVAudioSessionModeVoiceChat implicitly enables AllowBluetooth (HFP), which degrades
        // AirPods/Bluetooth headsets from A2DP stereo to mono call audio even when AllowBluetooth
        // is omitted. Use ModeVoiceChat only when Bluetooth mic routing is explicitly enabled;
        // otherwise keep ModeDefault with AllowBluetoothA2DP and pin the built-in mic.
        AVAudioSessionMode mode = (with_mic && allow_bluetooth)
            ? AVAudioSessionModeVoiceChat
            : AVAudioSessionModeDefault;
        AVAudioSessionCategoryOptions opts = 0;
        if (with_mic) {
            opts |= AVAudioSessionCategoryOptionDefaultToSpeaker;
            opts |= AVAudioSessionCategoryOptionAllowBluetoothA2DP;
            if (allow_bluetooth) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
                opts |= AVAudioSessionCategoryOptionAllowBluetooth;
#pragma clang diagnostic pop
            }
        }
        bool prefer_builtin = with_mic && !allow_bluetooth;
        // Clear before setCategory so any synchronous route-change notification fired while
        // switching away from built-in mic preference does not re-pin it.
        if (!prefer_builtin) {
            atomic_store(&g_audio_prefer_builtin_mic, false);
        }
#endif
        if (![session setCategory:category mode:mode options:opts error:&err]) {
            NSLog(@"Nightjar AVAudioSession setCategory failed: %@", err);
            return false;
        }
#if !TARGET_OS_TV
        atomic_store(&g_audio_prefer_builtin_mic, prefer_builtin);
        nj_ios_audio_apply_preferred_input(session, prefer_builtin, false);
#endif
        [session setPreferredSampleRate:48000.0 error:nil];
        [session setPreferredIOBufferDuration:0.005 error:nil];
        // Wanted even while a call or Siri still holds the sound: the end of the interruption can
        // follow the app's return, and then activates the session and has the output reopened.
        atomic_store(&g_audio_last_with_mic, with_mic);
        atomic_store(&g_audio_last_allow_bt, allow_bluetooth);
        atomic_store(&g_audio_session_wanted, true);
        unsigned gen = atomic_fetch_add(&g_audio_session_gen, 1) + 1;
        if (![session setActive:YES error:&err]) {
            NSLog(@"Nightjar AVAudioSession setActive failed: %@", err);
            // Hold direct CoreAudio / mic reopen until the retry activates the session instead of
            // letting CoreAudio stall out and fall back permanently to SDL.
            atomic_store(&g_audio_interrupted, true);
            nj_ios_audio_ask_again(gen);
            return false;
        }
        atomic_store(&g_audio_interrupted, false);
        return true;
    }
}

void nj_ios_audio_deactivate(void) {
    @autoreleasepool {
        atomic_store(&g_audio_session_wanted, false);
        atomic_store(&g_audio_interrupted, false);
        atomic_fetch_add(&g_audio_session_gen, 1);
        AVAudioSession *session = [AVAudioSession sharedInstance];
#if !TARGET_OS_TV
        atomic_store(&g_audio_prefer_builtin_mic, false);
        nj_ios_audio_apply_preferred_input(session, false, false);
#endif
        NSError *err = nil;
        [session setActive:NO
               withOptions:AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
                     error:&err];
    }
}

uint64_t nj_ios_audio_route_generation(void) {
    return atomic_load(&g_audio_route_gen);
}

// The numbers of `ios_bridge::audio_route`.
int32_t nj_ios_audio_route(void) {
    @autoreleasepool {
        AVAudioSessionPortDescription *port =
            [AVAudioSession sharedInstance].currentRoute.outputs.firstObject;
        if (!port) return 0;
        AVAudioSessionPort type = port.portType;
        if ([type isEqualToString:AVAudioSessionPortHeadphones]) return 1;
        if ([type isEqualToString:AVAudioSessionPortBuiltInSpeaker] ||
            [type isEqualToString:AVAudioSessionPortBuiltInReceiver]) return 2;
        if ([type isEqualToString:AVAudioSessionPortBluetoothA2DP] ||
            [type isEqualToString:AVAudioSessionPortBluetoothLE] ||
            [type isEqualToString:AVAudioSessionPortBluetoothHFP] ||
            [type isEqualToString:AVAudioSessionPortUSBAudio]) return 0;
        return 3;
    }
}

bool nj_ios_audio_is_interrupted(void) {
    return atomic_load(&g_audio_interrupted);
}

#if !TARGET_OS_TV
void nj_ios_request_mic_permission(void) {
    @autoreleasepool {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [[AVAudioSession sharedInstance] requestRecordPermission:^(BOOL granted) {
            (void)granted;
        }];
#pragma clang diagnostic pop
    }
}

#else
void nj_ios_request_mic_permission(void) {
}
#endif // !TARGET_OS_TV

// ---------------------------------------------------------------------------
// DualSense triggers
// ---------------------------------------------------------------------------

// `mode`: 0 off, 1 resistance at each position, 2 a weapon's pull (start, end, strength), 3 vibration
// at each position (gamepad/trigger_modes.rs). `gc_controller` is SDL's GCController or NULL. False when
// the framework has no DualSense there.
bool nj_ios_set_trigger(
    void *gc_controller, bool left, int32_t mode, const float *values, size_t count, float frequency) {
    @autoreleasepool {
        GCController *controller = (__bridge GCController *)gc_controller;
        GCExtendedGamepad *gamepad = controller.extendedGamepad;
        if (![gamepad isKindOfClass:[GCDualSenseGamepad class]]) {
            return false;
        }
        GCDualSenseGamepad *dualsense = (GCDualSenseGamepad *)gamepad;
        GCDualSenseAdaptiveTrigger *trigger = left ? dualsense.leftTrigger : dualsense.rightTrigger;
        if (mode == 1) {
            GCDualSenseAdaptiveTriggerPositionalResistiveStrengths strengths = {0};
            if (count * sizeof(float) == sizeof(strengths.values)) {
                memcpy(strengths.values, values, sizeof(strengths.values));
                [trigger setModeFeedbackWithResistiveStrengths:strengths];
                return true;
            }
        } else if (mode == 2 && count == 3) {
            [trigger setModeWeaponWithStartPosition:values[0] endPosition:values[1] resistiveStrength:values[2]];
            return true;
        } else if (mode == 3) {
            GCDualSenseAdaptiveTriggerPositionalAmplitudes amplitudes = {0};
            if (count * sizeof(float) == sizeof(amplitudes.values)) {
                memcpy(amplitudes.values, values, sizeof(amplitudes.values));
                [trigger setModeVibrationWithAmplitudes:amplitudes frequency:frequency];
                return true;
            }
        }
        [trigger setModeOff];
        return true;
    }
}

// ---------------------------------------------------------------------------
// CoreHaptics (Device Rumble + Audio-to-Haptics + On-Screen Control Taps)
// ---------------------------------------------------------------------------
// All CHHapticEngine / player calls run strictly on a dedicated serial dispatch
// queue without holding os_unfair_lock across CoreHaptics APIs (avoiding XPC /
// callback spinlock deadlocks). Callers coalesce the latest target under a tiny
// lock and schedule a single async drain block.

static os_unfair_lock g_haptics_state_lock = OS_UNFAIR_LOCK_INIT;
static float g_haptics_pending_lo = 0.0f;
static float g_haptics_pending_hi = 0.0f;
static bool g_haptics_pending_update = false;
static bool g_haptics_pending_stop = false;
static bool g_haptics_drain_scheduled = false;

// Accessed strictly on nj_ios_haptics_queue().
static CHHapticEngine *g_haptic_engine = nil;
static id<CHHapticAdvancedPatternPlayer> g_rumble_player = nil;
static bool g_haptic_engine_started = false;
static bool g_rumble_playing = false;

static dispatch_queue_t nj_ios_haptics_queue(void) {
    static dispatch_queue_t q = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        q = dispatch_queue_create("io.github.ramazankara.nightjar.haptics", DISPATCH_QUEUE_SERIAL);
    });
    return q;
}

static bool nj_ios_ensure_haptic_engine_on_queue(void) {
    if (![CHHapticEngine capabilitiesForHardware].supportsHaptics) {
        return false;
    }
    if (!g_haptic_engine) {
        NSError *err = nil;
        CHHapticEngine *engine = [[CHHapticEngine alloc] initAndReturnError:&err];
        if (!engine || err) {
            return false;
        }
        engine.playsHapticsOnly = YES;
        engine.autoShutdownEnabled = YES;
        dispatch_queue_t q = nj_ios_haptics_queue();
        engine.resetHandler = ^{
            dispatch_async(q, ^{
                g_rumble_player = nil;
                g_rumble_playing = false;
                g_haptic_engine_started = false;
            });
        };
        engine.stoppedHandler = ^(CHHapticEngineStoppedReason reason) {
            (void)reason;
            dispatch_async(q, ^{
                g_rumble_playing = false;
                g_haptic_engine_started = false;
            });
        };
        g_haptic_engine = engine;
        g_haptic_engine_started = false;
    }
    if (!g_haptic_engine_started) {
        NSError *err = nil;
        if (![g_haptic_engine startAndReturnError:&err]) {
            return false;
        }
        g_haptic_engine_started = true;
    }
    if (!g_rumble_player) {
        CHHapticEventParameter *intensity = [[CHHapticEventParameter alloc]
            initWithParameterID:CHHapticEventParameterIDHapticIntensity
                          value:0.0f];
        CHHapticEventParameter *sharpness = [[CHHapticEventParameter alloc]
            initWithParameterID:CHHapticEventParameterIDHapticSharpness
                          value:0.35f];
        CHHapticEvent *event = [[CHHapticEvent alloc]
            initWithEventType:CHHapticEventTypeHapticContinuous
                   parameters:@[intensity, sharpness]
                 relativeTime:0.0
                     duration:30.0];
        NSError *err = nil;
        CHHapticPattern *pattern = [[CHHapticPattern alloc]
            initWithEvents:@[event]
                parameters:@[]
                     error:&err];
        if (!pattern || err) {
            return false;
        }
        id<CHHapticAdvancedPatternPlayer> player =
            [g_haptic_engine createAdvancedPlayerWithPattern:pattern error:&err];
        if (!player || err) {
            return false;
        }
        player.loopEnabled = YES;
        g_rumble_player = player;
    }
    return true;
}

static void nj_ios_haptics_drain_on_queue(void) {
    for (;;) {
        bool do_stop = false;
        bool do_update = false;
        float lo = 0.0f;
        float hi = 0.0f;

        os_unfair_lock_lock(&g_haptics_state_lock);
        if (g_haptics_pending_stop) {
            do_stop = true;
            g_haptics_pending_stop = false;
            g_haptics_pending_update = false;
        } else if (g_haptics_pending_update) {
            do_update = true;
            lo = g_haptics_pending_lo;
            hi = g_haptics_pending_hi;
            g_haptics_pending_update = false;
        } else {
            g_haptics_drain_scheduled = false;
            os_unfair_lock_unlock(&g_haptics_state_lock);
            return;
        }
        os_unfair_lock_unlock(&g_haptics_state_lock);

        @autoreleasepool {
            if (do_stop) {
                if (g_rumble_player) {
                    [g_rumble_player stopAtTime:CHHapticTimeImmediate error:nil];
                    g_rumble_playing = false;
                }
                if (g_haptic_engine && g_haptic_engine_started) {
                    [g_haptic_engine stopWithCompletionHandler:nil];
                    g_haptic_engine_started = false;
                }
            } else if (do_update) {
                float combined = lo > hi ? lo : hi;
                float sharpness =
                    (lo + hi > 0.001f) ? (0.15f + 0.75f * (hi / (lo + hi))) : 0.35f;
                if (combined < 0.01f) {
                    if (g_rumble_playing && g_rumble_player) {
                        [g_rumble_player stopAtTime:CHHapticTimeImmediate error:nil];
                        g_rumble_playing = false;
                    }
                    continue;
                }
                if (!nj_ios_ensure_haptic_engine_on_queue()) {
                    continue;
                }
                if (!g_rumble_playing) {
                    if ([g_rumble_player startAtTime:CHHapticTimeImmediate error:nil]) {
                        g_rumble_playing = true;
                    }
                }
                if (g_rumble_playing) {
                    CHHapticDynamicParameter *pInt = [[CHHapticDynamicParameter alloc]
                        initWithParameterID:CHHapticDynamicParameterIDHapticIntensityControl
                                      value:combined
                               relativeTime:0.0];
                    CHHapticDynamicParameter *pSharp = [[CHHapticDynamicParameter alloc]
                        initWithParameterID:CHHapticDynamicParameterIDHapticSharpnessControl
                                      value:sharpness
                               relativeTime:0.0];
                    [g_rumble_player sendParameters:@[pInt, pSharp]
                                             atTime:CHHapticTimeImmediate
                                              error:nil];
                }
            }
        }
    }
}

void nj_ios_haptics_set_rumble(float low_freq, float high_freq) {
    float lo = low_freq < 0.0f ? 0.0f : (low_freq > 1.0f ? 1.0f : low_freq);
    float hi = high_freq < 0.0f ? 0.0f : (high_freq > 1.0f ? 1.0f : high_freq);
    bool schedule = false;
    os_unfair_lock_lock(&g_haptics_state_lock);
    g_haptics_pending_lo = lo;
    g_haptics_pending_hi = hi;
    g_haptics_pending_update = true;
    g_haptics_pending_stop = false;
    if (!g_haptics_drain_scheduled) {
        g_haptics_drain_scheduled = true;
        schedule = true;
    }
    os_unfair_lock_unlock(&g_haptics_state_lock);
    if (schedule) {
        dispatch_async(nj_ios_haptics_queue(), ^{
            nj_ios_haptics_drain_on_queue();
        });
    }
}

void nj_ios_haptics_stop(void) {
    bool schedule = false;
    os_unfair_lock_lock(&g_haptics_state_lock);
    g_haptics_pending_stop = true;
    g_haptics_pending_update = false;
    g_haptics_pending_lo = 0.0f;
    g_haptics_pending_hi = 0.0f;
    if (!g_haptics_drain_scheduled) {
        g_haptics_drain_scheduled = true;
        schedule = true;
    }
    os_unfair_lock_unlock(&g_haptics_state_lock);
    if (schedule) {
        dispatch_async(nj_ios_haptics_queue(), ^{
            nj_ios_haptics_drain_on_queue();
        });
    }
}

#if !TARGET_OS_TV
// style: 0=Light, 1=Medium, 2=Rigid, 3=Error, 4=Heavy
void nj_ios_haptics_tap(int32_t style) {
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            static UIImpactFeedbackGenerator *g_tap_light = nil;
            static UIImpactFeedbackGenerator *g_tap_medium = nil;
            static UIImpactFeedbackGenerator *g_tap_rigid = nil;
            static UIImpactFeedbackGenerator *g_tap_heavy = nil;
            static UINotificationFeedbackGenerator *g_tap_notice = nil;
            static dispatch_once_t onceToken;
            dispatch_once(&onceToken, ^{
                g_tap_light = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleLight];
                g_tap_medium = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleMedium];
                g_tap_rigid = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleRigid];
                g_tap_heavy = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleHeavy];
                g_tap_notice = [[UINotificationFeedbackGenerator alloc] init];
            });
            if (style == 3) {
                [g_tap_notice notificationOccurred:UINotificationFeedbackTypeError];
                return;
            }
            UIImpactFeedbackGenerator *gen = g_tap_light;
            if (style == 1) {
                gen = g_tap_medium;
            } else if (style == 2) {
                gen = g_tap_rigid;
            } else if (style == 4) {
                gen = g_tap_heavy;
            }
            [gen impactOccurred];
        }
    });
}

#else
void nj_ios_haptics_tap(int32_t style) {
    (void)style;
}
#endif // !TARGET_OS_TV

// ---------------------------------------------------------------------------
// CoreMotion (Device Gyro / Accel Fallback for Telescopic Controllers)
// ---------------------------------------------------------------------------

#if !TARGET_OS_TV
static CMMotionManager *g_motion = nil;

void nj_ios_motion_set_enabled(bool enabled) {
    @autoreleasepool {
        if (enabled) {
            if (!g_motion) {
                g_motion = [[CMMotionManager alloc] init];
                g_motion.deviceMotionUpdateInterval = 1.0 / 100.0;
            }
            if (g_motion.isDeviceMotionAvailable && !g_motion.isDeviceMotionActive) {
                [g_motion startDeviceMotionUpdates];
            }
        } else if (g_motion && g_motion.isDeviceMotionActive) {
            [g_motion stopDeviceMotionUpdates];
        }
    }
}

// How far the picture is turned from the axes CoreMotion reports in, in quarter turns as Android's
// Surface.ROTATION_* counts them. An iPhone or iPad held sideways with its top to the left shows
// UIInterfaceOrientationLandscapeRight. iPhone Duo's inner screen is built in a quarter turn from
// the outer one (nj_ios_is_turned_around).
static int32_t nj_ios_picture_rotation(void) {
    UIWindow *window = nj_ios_active_window(NULL);
    int32_t turns = 0;
    switch (window.windowScene.interfaceOrientation) {
    case UIInterfaceOrientationLandscapeRight:
        turns = 1;
        break;
    case UIInterfaceOrientationPortraitUpsideDown:
        turns = 2;
        break;
    case UIInterfaceOrientationLandscapeLeft:
        turns = 3;
        break;
    default:
        break;
    }
    if (nj_ios_known_foldable()) {
        CGSize size = window.bounds.size;
        if (MIN(size.width, size.height) >= 600.0) {
            turns = (turns + 1) % 4;
        }
    }
    return turns;
}

bool nj_ios_motion_read(
    float *gx, float *gy, float *gz,
    float *ax, float *ay, float *az,
    int32_t *rotation
) {
    @autoreleasepool {
        if (!g_motion || !g_motion.isDeviceMotionActive) {
            return false;
        }
        CMDeviceMotion *m = g_motion.deviceMotion;
        if (!m) {
            return false;
        }
        // Rotation rate in rad/s, acceleration in m/s^2. CoreMotion counts gravity as a pull, down
        // from the device; SDL, Android and the PC's controllers count the push that holds it up.
        const float G = -9.80665f;
        if (gx) *gx = (float)m.rotationRate.x;
        if (gy) *gy = (float)m.rotationRate.y;
        if (gz) *gz = (float)m.rotationRate.z;
        if (ax) *ax = (float)((m.gravity.x + m.userAcceleration.x) * G);
        if (ay) *ay = (float)((m.gravity.y + m.userAcceleration.y) * G);
        if (az) *az = (float)((m.gravity.z + m.userAcceleration.z) * G);
        if (rotation) *rotation = nj_ios_picture_rotation();
        return true;
    }
}

#else
void nj_ios_motion_set_enabled(bool enabled) {
    (void)enabled;
}

bool nj_ios_motion_read(
    float *gx, float *gy, float *gz,
    float *ax, float *ay, float *az,
    int32_t *rotation
) {
    (void)gx;
    (void)gy;
    (void)gz;
    (void)ax;
    (void)ay;
    (void)az;
    (void)rotation;
    return false;
}
#endif // !TARGET_OS_TV

// ---------------------------------------------------------------------------
// NWPathMonitor (Live Wi-Fi / Cellular / Wired / Metered Network State)
// ---------------------------------------------------------------------------

static os_unfair_lock g_net_lock = OS_UNFAIR_LOCK_INIT;
static NJIosNetworkInfo g_net_info = {0};
static nw_path_monitor_t g_net_monitor = nil;

void nj_ios_network_start(void) {
    os_unfair_lock_lock(&g_net_lock);
    if (g_net_monitor) {
        os_unfair_lock_unlock(&g_net_lock);
        return;
    }
    nw_path_monitor_t monitor = nw_path_monitor_create();
    g_net_monitor = monitor;
    os_unfair_lock_unlock(&g_net_lock);

    dispatch_queue_t q = dispatch_queue_create("io.github.ramazankara.nightjar.net", DISPATCH_QUEUE_SERIAL);
    nw_path_monitor_set_update_handler(monitor, ^(nw_path_t path) {
        NJIosNetworkInfo info = {0};
        info.satisfied = (nw_path_get_status(path) == nw_path_status_satisfied);
        info.wifi = nw_path_uses_interface_type(path, nw_interface_type_wifi);
        info.cellular = nw_path_uses_interface_type(path, nw_interface_type_cellular);
        info.wired = nw_path_uses_interface_type(path, nw_interface_type_wired);
        info.expensive = nw_path_is_expensive(path);
        info.constrained = nw_path_is_constrained(path);
        os_unfair_lock_lock(&g_net_lock);
        g_net_info = info;
        os_unfair_lock_unlock(&g_net_lock);
    });
    nw_path_monitor_set_queue(monitor, q);
    nw_path_monitor_start(monitor);
}

bool nj_ios_network_read(NJIosNetworkInfo *out) {
    if (!out) {
        return false;
    }
    nj_ios_network_start();
    os_unfair_lock_lock(&g_net_lock);
    *out = g_net_info;
    os_unfair_lock_unlock(&g_net_lock);
    return out->satisfied;
}

// ---------------------------------------------------------------------------
// UIPasteboard (changeCount guard against iOS 16+ paste banners + PNG support)
// ---------------------------------------------------------------------------

#if !TARGET_OS_TV
int64_t nj_ios_pasteboard_change_count(void) {
    @autoreleasepool {
        return (int64_t)[UIPasteboard generalPasteboard].changeCount;
    }
}

bool nj_ios_pasteboard_has_strings(void) {
    @autoreleasepool {
        return [UIPasteboard generalPasteboard].hasStrings ? true : false;
    }
}

bool nj_ios_pasteboard_has_image(void) {
    @autoreleasepool {
        return [UIPasteboard generalPasteboard].hasImages ? true : false;
    }
}

bool nj_ios_pasteboard_read_png(uint8_t **out_data, size_t *out_len) {
    if (!out_data || !out_len) {
        return false;
    }
    *out_data = NULL;
    *out_len = 0;
    @autoreleasepool {
        UIPasteboard *pb = [UIPasteboard generalPasteboard];
        if (!pb.hasImages) {
            return false;
        }
        UIImage *img = pb.image;
        if (!img) {
            return false;
        }
        NSData *png = UIImagePNGRepresentation(img);
        if (!png || png.length == 0) {
            return false;
        }
        uint8_t *copy = (uint8_t *)malloc(png.length);
        if (!copy) {
            return false;
        }
        memcpy(copy, png.bytes, png.length);
        *out_data = copy;
        *out_len = png.length;
        return true;
    }
}

#else
int64_t nj_ios_pasteboard_change_count(void) {
    return 0;
}

bool nj_ios_pasteboard_has_strings(void) {
    return false;
}

bool nj_ios_pasteboard_has_image(void) {
    return false;
}

bool nj_ios_pasteboard_read_png(uint8_t **out_data, size_t *out_len) {
    if (out_data) *out_data = NULL;
    if (out_len) *out_len = 0;
    return false;
}
#endif // !TARGET_OS_TV

void nj_ios_free_buffer(uint8_t *ptr) {
    free(ptr);
}

#if !TARGET_OS_TV
bool nj_ios_pasteboard_write_png(const uint8_t *data, size_t len) {
    if (!data || len == 0) {
        return false;
    }
    @autoreleasepool {
        NSData *nsData = [NSData dataWithBytes:data length:len];
        UIImage *img = [UIImage imageWithData:nsData];
        if (!img) {
            return false;
        }
        [UIPasteboard generalPasteboard].image = img;
        return true;
    }
}

bool nj_ios_pasteboard_write_text_and_png(const char *text, const uint8_t *png, size_t png_len) {
    if (!text || !png || png_len == 0) {
        return false;
    }
    @autoreleasepool {
        NSString *nsText = [NSString stringWithUTF8String:text];
        NSData *nsData = [NSData dataWithBytes:png length:png_len];
        if (!nsText || !nsData || ![UIImage imageWithData:nsData]) {
            return false;
        }
        NSDictionary<NSString *, id> *item = @{
            UTTypeUTF8PlainText.identifier: nsText,
            UTTypePNG.identifier: nsData,
        };
        [UIPasteboard generalPasteboard].items = @[item];
        return true;
    }
}

#else
bool nj_ios_pasteboard_write_png(const uint8_t *data, size_t len) {
    (void)data;
    (void)len;
    return false;
}

bool nj_ios_pasteboard_write_text_and_png(const char *text, const uint8_t *png, size_t png_len) {
    (void)text;
    (void)png;
    (void)png_len;
    return false;
}
#endif // !TARGET_OS_TV

// ---------------------------------------------------------------------------
// Battery, Thermal State, Keyboard Occlusion Height & Share Sheet
// ---------------------------------------------------------------------------

#if !TARGET_OS_TV
int32_t nj_ios_battery_percent(void) {
    @autoreleasepool {
        UIDevice *dev = [UIDevice currentDevice];
        if (!dev.batteryMonitoringEnabled) {
            dev.batteryMonitoringEnabled = YES;
        }
        float level = dev.batteryLevel;
        if (level < 0.0f) {
            return -1;
        }
        int pct = (int)(level * 100.0f + 0.5f);
        return pct > 100 ? 100 : pct;
    }
}

// Whether the device runs from its battery; false while it charges or cannot tell. After
// nj_ios_battery_percent, which turns the monitoring on.
bool nj_ios_on_battery(void) {
    @autoreleasepool {
        return [UIDevice currentDevice].batteryState == UIDeviceBatteryStateUnplugged;
    }
}

#else
int32_t nj_ios_battery_percent(void) {
    return -1;
}

bool nj_ios_on_battery(void) {
    return false;
}
#endif // !TARGET_OS_TV

#if !TARGET_OS_TV
static _Atomic uint32_t g_keyboard_height_bits = 0;

static void nj_ios_store_float(_Atomic uint32_t *slot, float v) {
    uint32_t bits = 0;
    memcpy(&bits, &v, sizeof(bits));
    atomic_store(slot, bits);
}

static float nj_ios_load_float(_Atomic uint32_t *slot) {
    uint32_t bits = atomic_load(slot);
    float v = 0.0f;
    memcpy(&v, &bits, sizeof(v));
    return v;
}

void nj_ios_install_keyboard_observer(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
        [nc addObserverForName:UIKeyboardWillChangeFrameNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(NSNotification *note) {
            NSValue *val = note.userInfo[UIKeyboardFrameEndUserInfoKey];
            if (!val) return;
            CGRect endFrame = val.CGRectValue;
            UIWindow *win = nj_ios_active_window(NULL);
            if (!win) return;
            CGRect local = [win convertRect:endFrame fromCoordinateSpace:win.windowScene.screen.coordinateSpace];
            CGRect covered = CGRectIntersection(win.bounds, local);
            // A floating iPad keyboard does not reserve the bottom of the window. A point to spare:
            // the keyboard's frame is on the screen's pixels, and iPhone Duo's inner screen has
            // about 2.81 of them to a point.
            bool docked = !CGRectIsEmpty(covered) && CGRectGetMaxY(covered) >= CGRectGetMaxY(win.bounds) - 1.0;
            nj_ios_store_float(&g_keyboard_height_bits, docked ? (float)CGRectGetHeight(covered) : 0.0f);
        }];
        [nc addObserverForName:UIKeyboardWillHideNotification
                        object:nil
                         queue:[NSOperationQueue mainQueue]
                    usingBlock:^(NSNotification *note) {
            (void)note;
            nj_ios_store_float(&g_keyboard_height_bits, 0.0f);
        }];
    });
}

float nj_ios_keyboard_height(void) {
    nj_ios_install_keyboard_observer();
    return nj_ios_load_float(&g_keyboard_height_bits);
}

// Whether SDL's text field has the keyboard, wherever that floats. UIKit's hide notification alone
// does not say: it also comes late for the keyboard before, and for one taken off its dock.
bool nj_ios_text_field_editing(void *ui_window) {
    UIView *view = nj_ios_active_window(ui_window).rootViewController.view;
    for (UIView *child in view.subviews) {
        if ([child isKindOfClass:[UITextField class]] && child.isFirstResponder) {
            return true;
        }
    }
    return false;
}

#else
// tvOS shows its keyboard full screen: nothing is covered, so there is no inset.
void nj_ios_install_keyboard_observer(void) {
}

float nj_ios_keyboard_height(void) {
    return 0.0f;
}
#endif // !TARGET_OS_TV

#if !TARGET_OS_TV
static bool nj_ios_share_item(id item) {
    if (!item) return false;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            // Re-query the active UIWindow on the main thread rather than capturing raw void* across async.
            UIWindow *win = nj_ios_active_window(NULL);
            UIViewController *vc = win.rootViewController;
            while (vc.presentedViewController) {
                vc = vc.presentedViewController;
            }
            if (!vc) {
                return;
            }
            UIActivityViewController *activity =
                [[UIActivityViewController alloc] initWithActivityItems:@[item] applicationActivities:nil];
            if (activity.popoverPresentationController) {
                activity.popoverPresentationController.sourceView = vc.view;
                activity.popoverPresentationController.sourceRect =
                    CGRectMake(vc.view.bounds.size.width * 0.5, vc.view.bounds.size.height * 0.5, 1, 1);
            }
            [vc presentViewController:activity animated:YES completion:nil];
        }
    });
    return true;
}

bool nj_ios_share_file(void *ui_window, const char *path) {
    (void)ui_window;
    NSString *file = path ? [NSString stringWithUTF8String:path] : nil;
    return file.length && nj_ios_share_item([NSURL fileURLWithPath:file]);
}

bool nj_ios_share_link(const char *text) {
    // A custom URL as plain text works with Copy, Notes and messaging extensions.
    NSString *link = text ? [NSString stringWithUTF8String:text] : nil;
    return link.length && nj_ios_share_item(link);
}

// ---------------------------------------------------------------------------
// File picker: SDL has no file dialog on iOS
// ---------------------------------------------------------------------------

// Called once, on the main thread: the chosen files (a list without entries when the player closed
// the picker), or NULL when it could not open. The list lives until the call returns.
typedef void (*NJIosFilesPicked)(void *userdata, const char *const *paths, size_t count);

@interface NJFilePicker : NSObject <UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate>
@property (nonatomic, assign) NJIosFilesPicked done;
@property (nonatomic, assign) void *userdata;
@property (nonatomic, weak) UIDocumentPickerViewController *picker;
- (void)finishWith:(NSArray<NSURL *> *)urls;
@end

// UIKit keeps its delegates weakly.
static NJFilePicker *g_file_picker = nil;

@implementation NJFilePicker

- (void)finishWith:(NSArray<NSURL *> *)urls {
    NJIosFilesPicked done = self.done;
    if (!done) {
        return;
    }
    self.done = NULL;
    const char **paths = calloc(urls.count + 1, sizeof(*paths));
    size_t count = 0;
    for (NSURL *url in urls) {
        const char *path = url.isFileURL ? url.path.UTF8String : NULL;
        if (paths && path && path[0] != '\0') {
            // The string belongs to a temporary object: keep a copy for the call.
            char *copy = strdup(path);
            if (copy) {
                paths[count++] = copy;
            }
        }
    }
    done(self.userdata, paths, count);
    for (size_t i = 0; i < count; i++) {
        free((void *)paths[i]);
    }
    free(paths);
    if (g_file_picker == self) {
        g_file_picker = nil;
    }
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller
    didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    (void)controller;
    [self finishWith:urls];
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    (void)controller;
    [self finishWith:@[]];
}

// Swiped away.
- (void)presentationControllerDidDismiss:(UIPresentationController *)presentationController {
    (void)presentationController;
    [self finishWith:@[]];
}

@end

// Shows the system's file picker. `extension` limits it to that kind of file; NULL offers all. The
// picker copies what is chosen into the app's temporary folder, so the paths need no further access.
void nj_ios_pick_files(const char *extension, bool many, NJIosFilesPicked done, void *userdata) {
    NSString *wanted = extension ? [NSString stringWithUTF8String:extension] : nil;
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            NJFilePicker *before = g_file_picker;
            if (before.picker.presentingViewController) {
                done(userdata, NULL, 0);
                return;
            }
            // Gone without a word to its delegate: its asker still gets an answer.
            [before finishWith:@[]];
            UIViewController *vc = nj_ios_active_window(NULL).rootViewController;
            while (vc.presentedViewController) {
                vc = vc.presentedViewController;
            }
            if (!vc) {
                done(userdata, NULL, 0);
                return;
            }
            UTType *type = wanted ? [UTType typeWithFilenameExtension:wanted] : nil;
            // The system may not match a kind of file nobody declared (.cube): offer every file.
            if (!type || type.isDynamic) {
                type = UTTypeData;
            }
            UIDocumentPickerViewController *picker =
                [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[type] asCopy:YES];
            NJFilePicker *owner = [NJFilePicker new];
            owner.done = done;
            owner.userdata = userdata;
            owner.picker = picker;
            g_file_picker = owner;
            picker.allowsMultipleSelection = many;
            picker.delegate = owner;
            picker.presentationController.delegate = owner;
            [vc presentViewController:picker animated:YES completion:nil];
        }
    });
}

// ---------------------------------------------------------------------------
// Games in the device's own search (Spotlight)
// ---------------------------------------------------------------------------

static NSString *const kNJSearchDomain = @"games";
// Which list is the newest: deleting the one of before ends later, on a queue of the system's.
static _Atomic uint64_t g_search_turn = 0;

static os_unfair_lock g_search_lock = OS_UNFAIR_LOCK_INIT;
static NSString *g_search_press = nil;

static CSSearchableIndex *nj_ios_search_index(void) {
    static CSSearchableIndex *index = nil;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        // Readable once the device was unlocked after its start, as the search itself is.
        index = [[CSSearchableIndex alloc]
                 initWithName:@"nightjar-games"
              protectionClass:NSFileProtectionCompleteUntilFirstUserAuthentication];
    });
    return index;
}

// `games`: a JSON array of {"link", "title", "pc"}, in place of what the search holds.
void nj_ios_search_show(const char *games) {
    @autoreleasepool {
        if (!games || !CSSearchableIndex.isIndexingAvailable) {
            return;
        }
        id parsed = [NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:games length:strlen(games)]
                                                    options:0
                                                      error:NULL];
        NSMutableArray<CSSearchableItem *> *items = [NSMutableArray array];
        if ([parsed isKindOfClass:NSArray.class]) {
            for (NSDictionary *game in (NSArray *)parsed) {
                CSSearchableItemAttributeSet *shown =
                    [[CSSearchableItemAttributeSet alloc] initWithContentType:UTTypeItem];
                shown.title = game[@"title"];
                shown.contentDescription = game[@"pc"];
                CSSearchableItem *item = [[CSSearchableItem alloc] initWithUniqueIdentifier:game[@"link"]
                                                                           domainIdentifier:kNJSearchDomain
                                                                               attributeSet:shown];
                // The app takes its games away itself; without this they go after a month.
                item.expirationDate = NSDate.distantFuture;
                [items addObject:item];
            }
        }
        uint64_t mine = atomic_fetch_add(&g_search_turn, 1) + 1;
        CSSearchableIndex *index = nj_ios_search_index();
        [index deleteSearchableItemsWithDomainIdentifiers:@[ kNJSearchDomain ]
                                        completionHandler:^(NSError *error) {
            if (error || items.count == 0 || atomic_load(&g_search_turn) != mine) {
                return;
            }
            [index indexSearchableItems:items completionHandler:nil];
        }];
    }
}

static bool nj_ios_keep_search_press(NSUserActivity *activity) {
    if (![activity.activityType isEqualToString:CSSearchableItemActionType]) {
        return false;
    }
    id link = activity.userInfo[CSSearchableItemActivityIdentifier];
    if (![link isKindOfClass:NSString.class]) {
        return false;
    }
    os_unfair_lock_lock(&g_search_lock);
    g_search_press = [link copy];
    os_unfair_lock_unlock(&g_search_lock);
    return true;
}

size_t nj_ios_search_take_press(char *buf, size_t cap) {
    if (!buf || cap == 0) {
        return 0;
    }
    os_unfair_lock_lock(&g_search_lock);
    NSString *link = g_search_press;
    g_search_press = nil;
    os_unfair_lock_unlock(&g_search_lock);
    const char *text = link.UTF8String;
    size_t len = text ? strlen(text) : 0;
    // Half a link is none.
    if (len == 0 || len >= cap) {
        return 0;
    }
    memcpy(buf, text, len + 1);
    return len;
}

static BOOL nj_ios_app_continue(id self, SEL selector, UIApplication *app, NSUserActivity *activity,
                                void (^restore)(NSArray *)) {
    (void)self;
    (void)selector;
    (void)app;
    (void)restore;
    return nj_ios_keep_search_press(activity);
}

static void nj_ios_scene_continue(id self, SEL selector, UIScene *scene, NSUserActivity *activity) {
    (void)self;
    (void)selector;
    (void)scene;
    nj_ios_keep_search_press(activity);
}

typedef void (*NJSceneConnect)(id, SEL, UIScene *, UISceneSession *, UISceneConnectionOptions *);
static NJSceneConnect g_scene_connect = NULL;

static void nj_ios_scene_connect(id self, SEL selector, UIScene *scene, UISceneSession *session,
                                 UISceneConnectionOptions *options) {
    // A press that starts the app comes along here, and not in scene:continueUserActivity:.
    for (NSUserActivity *activity in options.userActivities) {
        nj_ios_keep_search_press(activity);
    }
    g_scene_connect(self, selector, scene, session, options);
}

// SDL's delegates pass on links and files, but no search press. This runs before main, because
// UIKit asks its delegate what it can do when it gets it. A later SDL that takes them itself keeps
// its own methods: class_addMethod replaces none.
__attribute__((constructor)) static void nj_ios_follow_search(void) {
    Class app = objc_getClass("SDLUIKitDelegate");
    if (app) {
        class_addMethod(app, @selector(application:continueUserActivity:restorationHandler:),
                        (IMP)nj_ios_app_continue, "B@:@@@?");
    }
    Class scene = objc_getClass("SDLUIKitSceneDelegate");
    if (scene) {
        class_addMethod(scene, @selector(scene:continueUserActivity:), (IMP)nj_ios_scene_continue, "v@:@@");
        Method connect = class_getInstanceMethod(scene, @selector(scene:willConnectToSession:options:));
        if (connect) {
            g_scene_connect = (NJSceneConnect)method_getImplementation(connect);
            method_setImplementation(connect, (IMP)nj_ios_scene_connect);
        }
    }
}

// ---------------------------------------------------------------------------
// Apple Pencil Double-Tap Interaction
// ---------------------------------------------------------------------------

static _Atomic uint32_t g_pencil_taps = 0;

@interface NJPencilHandler : NSObject <UIPencilInteractionDelegate>
@end

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-implementations"
@implementation NJPencilHandler
- (void)pencilInteractionDidTap:(UIPencilInteraction *)interaction {
    (void)interaction;
    atomic_fetch_add(&g_pencil_taps, 1);
}
@end
#pragma clang diagnostic pop

static NJPencilHandler *g_pencil_handler = nil;
static UIPencilInteraction *g_pencil_interaction = nil;
static __weak UIView *g_pencil_view = nil;

void nj_ios_install_pencil_interaction(void *ui_window) {
    @autoreleasepool {
        // Taps made in the launcher since the last stream are not this PC's.
        atomic_store(&g_pencil_taps, 0);
        UIWindow *win = nj_ios_active_window(ui_window);
        UIView *view = win.rootViewController.view;
        if (!view) {
            return;
        }
        if (g_pencil_interaction && g_pencil_view == view) {
            return;
        }
        UIView *prevView = g_pencil_view;
        if (g_pencil_interaction && prevView) {
            [prevView removeInteraction:g_pencil_interaction];
        }
        if (!g_pencil_handler) {
            g_pencil_handler = [NJPencilHandler new];
        }
        if (!g_pencil_interaction) {
            g_pencil_interaction = [[UIPencilInteraction alloc] init];
            g_pencil_interaction.delegate = g_pencil_handler;
        }
        [view addInteraction:g_pencil_interaction];
        g_pencil_view = view;
    }
}

uint32_t nj_ios_take_pencil_taps(void) {
    return atomic_exchange(&g_pencil_taps, 0);
}

#else
bool nj_ios_share_file(void *ui_window, const char *path) {
    (void)ui_window;
    (void)path;
    return false;
}

void nj_ios_search_show(const char *games) {
    (void)games;
}

size_t nj_ios_search_take_press(char *buf, size_t cap) {
    (void)buf;
    (void)cap;
    return 0;
}

void nj_ios_install_pencil_interaction(void *ui_window) {
    (void)ui_window;
}

uint32_t nj_ios_take_pencil_taps(void) {
    return 0;
}
#endif // !TARGET_OS_TV

// ---------------------------------------------------------------------------
// Camera QR Code Scanner for rubylight://pair and rubylight://invite
// ---------------------------------------------------------------------------

#if TARGET_OS_TV
// Apple TV has no Scan QR action or camera permission in its bundle.
bool nj_ios_qr_scan_start(const char *cancel) {
    (void)cancel;
    return false;
}

int32_t nj_ios_qr_scan_problem(void) {
    return 0;
}

size_t nj_ios_qr_scan_take(char *buf, size_t cap) {
    (void)buf;
    (void)cap;
    return 0;
}
#else
static os_unfair_lock g_qr_lock = OS_UNFAIR_LOCK_INIT;
static char *g_qr_result = NULL;
// Why the scanner closed without a code: 1 no permission for the camera, 2 no picture from it.
static _Atomic int32_t g_qr_problem = 0;

@interface NJQrScannerVC : UIViewController <AVCaptureMetadataOutputObjectsDelegate>
@property (nonatomic, strong) AVCaptureSession *session;
@property (nonatomic, strong) AVCaptureVideoPreviewLayer *preview;
@property (nonatomic, strong) dispatch_queue_t sessionQueue;
@property (nonatomic, assign) BOOL dismissed;
@property (nonatomic, copy) NSString *cancelTitle;
#if !TARGET_OS_SIMULATOR
- (void)startCaptureSession;
#endif
- (void)placePreview;
- (void)stopCaptureSession;
- (void)dismissScanner;
- (void)onCancel;
@end

@implementation NJQrScannerVC

- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = [UIColor blackColor];
    self.sessionQueue = dispatch_queue_create("io.github.ramazankara.nightjar.qr", DISPATCH_QUEUE_SERIAL);

    UIButton *cancel = [UIButton buttonWithType:UIButtonTypeSystem];
    [cancel setTitle:self.cancelTitle forState:UIControlStateNormal];
    cancel.titleLabel.font = [UIFont preferredFontForTextStyle:UIFontTextStyleHeadline];
    cancel.titleLabel.adjustsFontForContentSizeCategory = YES;
    cancel.titleLabel.numberOfLines = 0;
    [cancel setTitleColor:[UIColor whiteColor] forState:UIControlStateNormal];
    cancel.backgroundColor = [UIColor colorWithWhite:0.1 alpha:0.75];
    cancel.layer.cornerRadius = 12.0;
    cancel.translatesAutoresizingMaskIntoConstraints = NO;
    [cancel addTarget:self action:@selector(onCancel) forControlEvents:UIControlEventTouchUpInside];
    [self.view addSubview:cancel];
    [NSLayoutConstraint activateConstraints:@[
        [cancel.topAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.topAnchor constant:16.0],
        [cancel.trailingAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.trailingAnchor constant:-16.0],
        [cancel.leadingAnchor constraintGreaterThanOrEqualToAnchor:self.view.safeAreaLayoutGuide.leadingAnchor constant:16.0],
        [cancel.widthAnchor constraintGreaterThanOrEqualToConstant:88.0],
        [cancel.heightAnchor constraintGreaterThanOrEqualToConstant:44.0],
    ]];

#if !TARGET_OS_SIMULATOR
    AVAuthorizationStatus status = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo];
    if (status == AVAuthorizationStatusAuthorized) {
        [self startCaptureSession];
    } else if (status == AVAuthorizationStatusNotDetermined) {
        __weak typeof(self) weakSelf = self;
        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL granted) {
            dispatch_async(dispatch_get_main_queue(), ^{
                NJQrScannerVC *strongSelf = weakSelf;
                if (!strongSelf || strongSelf.dismissed) {
                    return;
                }
                if (granted) {
                    [strongSelf startCaptureSession];
                } else {
                    NSLog(@"Nightjar QR scanner: camera permission denied");
                    atomic_store(&g_qr_problem, 1);
                    [strongSelf dismissScanner];
                }
            });
        }];
    } else {
        NSLog(@"Nightjar QR scanner: camera permission restricted or denied (%ld)", (long)status);
        atomic_store(&g_qr_problem, 1);
        __weak typeof(self) weakSelf = self;
        dispatch_async(dispatch_get_main_queue(), ^{
            [weakSelf dismissScanner];
        });
    }
#endif
}

#if !TARGET_OS_SIMULATOR
- (void)startCaptureSession {
    if (self.dismissed || self.session) {
        return;
    }
    AVCaptureDevice *device = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
    NSError *err = nil;
    AVCaptureDeviceInput *input = device ? [AVCaptureDeviceInput deviceInputWithDevice:device error:&err] : nil;
    if (!input) {
        NSLog(@"Nightjar QR scanner: camera unavailable: %@", err);
        atomic_store(&g_qr_problem, 2);
        [self dismissScanner];
        return;
    }
    AVCaptureSession *sess = [[AVCaptureSession alloc] init];
    if ([sess canAddInput:input]) {
        [sess addInput:input];
    }
    AVCaptureMetadataOutput *output = [[AVCaptureMetadataOutput alloc] init];
    if ([sess canAddOutput:output]) {
        [sess addOutput:output];
        [output setMetadataObjectsDelegate:self queue:dispatch_get_main_queue()];
        output.metadataObjectTypes = @[AVMetadataObjectTypeQRCode];
    }
    self.session = sess;
    self.preview = [AVCaptureVideoPreviewLayer layerWithSession:sess];
    self.preview.videoGravity = AVLayerVideoGravityResizeAspectFill;
    [self placePreview];
    [self.view.layer insertSublayer:self.preview atIndex:0];
    dispatch_async(self.sessionQueue, ^{
        if (!sess.isRunning) {
            [sess startRunning];
        }
    });
}
#endif

- (void)stopCaptureSession {
    AVCaptureSession *sess = self.session;
    dispatch_queue_t q = self.sessionQueue;
    if (sess && q) {
        dispatch_async(q, ^{
            if (sess.isRunning) {
                [sess stopRunning];
            }
        });
    }
}

- (void)viewWillDisappear:(BOOL)animated {
    [super viewWillDisappear:animated];
    [self stopCaptureSession];
}

- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    [self placePreview];
}

- (void)placePreview {
    self.preview.frame = self.view.bounds;
    // The camera's picture stays upright only in portrait by itself. Both enumerations number the
    // four orientations alike, by the side the home button is on.
    UIInterfaceOrientation turned = self.view.window.windowScene.interfaceOrientation;
    AVCaptureConnection *connection = self.preview.connection;
    if (turned != UIInterfaceOrientationUnknown && connection.isVideoOrientationSupported) {
        connection.videoOrientation = (AVCaptureVideoOrientation)turned;
    }
}

- (void)dismissScanner {
    if (self.dismissed) {
        return;
    }
    self.dismissed = YES;
    [self stopCaptureSession];
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)onCancel {
    [self dismissScanner];
}

- (void)captureOutput:(AVCaptureOutput *)output
didOutputMetadataObjects:(NSArray<__kindof AVMetadataObject *> *)metadataObjects
       fromConnection:(AVCaptureConnection *)connection {
    (void)output;
    (void)connection;
    if (self.dismissed) {
        return;
    }
    for (AVMetadataObject *obj in metadataObjects) {
        if ([obj isKindOfClass:[AVMetadataMachineReadableCodeObject class]]) {
            NSString *val = ((AVMetadataMachineReadableCodeObject *)obj).stringValue;
            if (val.length > 0) {
                const char *utf8 = val.UTF8String;
                if (utf8) {
                    os_unfair_lock_lock(&g_qr_lock);
                    free(g_qr_result);
                    g_qr_result = strdup(utf8);
                    os_unfair_lock_unlock(&g_qr_lock);
                }
                [self dismissScanner];
                return;
            }
        }
    }
}

@end

bool nj_ios_qr_scan_start(const char *cancel) {
#if TARGET_OS_SIMULATOR
    (void)cancel;
    return false;
#else
    NSString *title = cancel ? [NSString stringWithUTF8String:cancel] : nil;
    atomic_store(&g_qr_problem, 0);
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            // Re-query active UIWindow on main thread rather than capturing raw void* across async.
            UIWindow *win = nj_ios_active_window(NULL);
            UIViewController *vc = win.rootViewController;
            while (vc.presentedViewController) {
                vc = vc.presentedViewController;
            }
            if (!vc) {
                return;
            }
            NJQrScannerVC *scanner = [NJQrScannerVC new];
            scanner.cancelTitle = title ?: @"Cancel";
            scanner.modalPresentationStyle = UIModalPresentationFullScreen;
            [vc presentViewController:scanner animated:YES completion:nil];
        }
    });
    return true;
#endif
}

int32_t nj_ios_qr_scan_problem(void) {
    return atomic_exchange(&g_qr_problem, 0);
}

size_t nj_ios_qr_scan_take(char *buf, size_t cap) {
    if (!buf || cap == 0) {
        return 0;
    }
    os_unfair_lock_lock(&g_qr_lock);
    char *res = g_qr_result;
    g_qr_result = NULL;
    os_unfair_lock_unlock(&g_qr_lock);
    if (!res) {
        return 0;
    }
    size_t len = strlen(res);
    size_t copy = len < (cap - 1) ? len : (cap - 1);
    memcpy(buf, res, copy);
    buf[copy] = '\0';
    free(res);
    return copy;
}

#endif // TARGET_OS_TV

// ---------------------------------------------------------------------------
// NWBrowser (_nvstream._tcp) Bonjour LAN Discovery (no multicast entitlement)
// ---------------------------------------------------------------------------

static os_unfair_lock g_bonjour_lock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray<NSString *> *g_bonjour_pending = nil;

// Accessed strictly on nj_ios_bonjour_queue().
static nw_browser_t g_bonjour_browser = nil;
static NSMutableDictionary<NSString *, nw_connection_t> *g_bonjour_resolving = nil;
static uint64_t g_bonjour_generation = 0;
static bool g_bonjour_ready = false;

static dispatch_queue_t nj_ios_bonjour_queue(void) {
    static dispatch_queue_t q = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        q = dispatch_queue_create("io.github.ramazankara.nightjar.bonjour", DISPATCH_QUEUE_SERIAL);
    });
    return q;
}

static bool nj_ios_format_sockaddr(
    const struct sockaddr *sa,
    char *ip_buf,
    size_t ip_cap,
    uint16_t *out_port
) {
    if (!sa || !ip_buf || ip_cap == 0 || !out_port) {
        return false;
    }
    if (sa->sa_family == AF_INET) {
        const struct sockaddr_in *sin = (const struct sockaddr_in *)sa;
        uint32_t addr_host = ntohl(sin->sin_addr.s_addr);
        if ((addr_host >> 24) == 127) {
            return false;
        }
        if (!inet_ntop(AF_INET, &sin->sin_addr, ip_buf, (socklen_t)ip_cap)) {
            return false;
        }
        *out_port = ntohs(sin->sin_port);
        return *out_port != 0;
    }
    if (sa->sa_family == AF_INET6) {
        const struct sockaddr_in6 *sin6 = (const struct sockaddr_in6 *)sa;
        if (IN6_IS_ADDR_LOOPBACK(&sin6->sin6_addr)) {
            return false;
        }
        if (!inet_ntop(AF_INET6, &sin6->sin6_addr, ip_buf, (socklen_t)ip_cap)) {
            return false;
        }
        if (IN6_IS_ADDR_LINKLOCAL(&sin6->sin6_addr) && sin6->sin6_scope_id != 0) {
            size_t base_len = strlen(ip_buf);
            char ifname[IF_NAMESIZE] = {0};
            int written = 0;
            if (if_indextoname(sin6->sin6_scope_id, ifname) != NULL) {
                written = snprintf(
                    ip_buf + base_len,
                    ip_cap - base_len,
                    "%%%s",
                    ifname
                );
            } else {
                written = snprintf(
                    ip_buf + base_len,
                    ip_cap - base_len,
                    "%%%u",
                    (unsigned)sin6->sin6_scope_id
                );
            }
            if (written < 0 || (size_t)written >= ip_cap - base_len) {
                return false;
            }
        }
        *out_port = ntohs(sin6->sin6_port);
        return *out_port != 0;
    }
    return false;
}

static NSString *nj_ios_sanitize_field(const char *raw) {
    if (!raw || raw[0] == '\0') {
        return nil;
    }
    NSString *s = [NSString stringWithUTF8String:raw];
    if (!s || s.length == 0) {
        return nil;
    }
    s = [s stringByReplacingOccurrencesOfString:@"\t" withString:@" "];
    s = [s stringByReplacingOccurrencesOfString:@"\r" withString:@" "];
    s = [s stringByReplacingOccurrencesOfString:@"\n" withString:@" "];
    return s;
}

static void nj_ios_bonjour_resolve_on_queue(nw_endpoint_t endpoint, uint64_t gen) {
    const char *rawName = nw_endpoint_get_bonjour_service_name(endpoint);
    NSString *name = nj_ios_sanitize_field(rawName);
    if (!name) {
        return;
    }
    if (!g_bonjour_resolving) {
        g_bonjour_resolving = [NSMutableDictionary new];
    }
    if (g_bonjour_resolving[name]) {
        return;
    }
    nw_parameters_t params = nw_parameters_create_secure_tcp(
        NW_PARAMETERS_DISABLE_PROTOCOL,
        NW_PARAMETERS_DEFAULT_CONFIGURATION
    );
    nw_connection_t conn = nw_connection_create(endpoint, params);
    if (!conn) {
        return;
    }
    g_bonjour_resolving[name] = conn;
    dispatch_queue_t q = nj_ios_bonjour_queue();
    nw_connection_set_queue(conn, q);
    nw_connection_set_state_changed_handler(conn, ^(nw_connection_state_t state, nw_error_t error) {
        (void)error;
        if (state == nw_connection_state_ready) {
            nw_path_t path = nw_connection_copy_current_path(conn);
            nw_endpoint_t remote = path ? nw_path_copy_effective_remote_endpoint(path) : nil;
            if (remote && nw_endpoint_get_type(remote) == nw_endpoint_type_address) {
                char ip_buf[INET6_ADDRSTRLEN + IF_NAMESIZE + 2] = {0};
                uint16_t port = 0;
                const struct sockaddr *sa = nw_endpoint_get_address(remote);
                if (gen == g_bonjour_generation &&
                    nj_ios_format_sockaddr(sa, ip_buf, sizeof(ip_buf), &port)) {
                    NSString *line =
                        [NSString stringWithFormat:@"%@\t%s\t%u", name, ip_buf, (unsigned)port];
                    os_unfair_lock_lock(&g_bonjour_lock);
                    if (!g_bonjour_pending) {
                        g_bonjour_pending = [NSMutableArray new];
                    }
                    if (g_bonjour_pending.count < 256) {
                        [g_bonjour_pending addObject:line];
                    }
                    os_unfair_lock_unlock(&g_bonjour_lock);
                }
            }
            if (g_bonjour_resolving[name] == conn) {
                [g_bonjour_resolving removeObjectForKey:name];
            }
            nw_connection_cancel(conn);
        } else if (state == nw_connection_state_failed) {
            if (g_bonjour_resolving[name] == conn) {
                [g_bonjour_resolving removeObjectForKey:name];
            }
            nw_connection_cancel(conn);
        } else if (state == nw_connection_state_cancelled) {
            if (g_bonjour_resolving[name] == conn) {
                [g_bonjour_resolving removeObjectForKey:name];
            }
        }
    });
    nw_connection_start(conn);
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(4 * NSEC_PER_SEC)), q, ^{
        if (g_bonjour_resolving[name] == conn) {
            [g_bonjour_resolving removeObjectForKey:name];
            nw_connection_cancel(conn);
        }
    });
}

bool nj_ios_bonjour_start(void) {
    dispatch_queue_t q = nj_ios_bonjour_queue();
    // Without Local Network the browse waits. Whoever allows it, in the question or in Settings,
    // comes back to the app, and a new browse finds the PCs then.
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        [[NSNotificationCenter defaultCenter] addObserverForName:UIApplicationDidBecomeActiveNotification
                                                          object:nil
                                                           queue:nil
                                                      usingBlock:^(NSNotification *note) {
            (void)note;
            dispatch_async(q, ^{
                if (g_bonjour_browser && !g_bonjour_ready) {
                    nj_ios_bonjour_start();
                }
            });
        }];
    });
    dispatch_async(q, ^{
        @autoreleasepool {
            g_bonjour_generation += 1;
            g_bonjour_ready = false;
            uint64_t gen = g_bonjour_generation;
            if (g_bonjour_browser) {
                nw_browser_cancel(g_bonjour_browser);
                g_bonjour_browser = nil;
            }
            for (NSString *key in [g_bonjour_resolving allKeys]) {
                nw_connection_t conn = g_bonjour_resolving[key];
                if (conn) {
                    nw_connection_cancel(conn);
                }
            }
            [g_bonjour_resolving removeAllObjects];

            nw_browse_descriptor_t desc =
                nw_browse_descriptor_create_bonjour_service("_nvstream._tcp", "local.");
            nw_parameters_t params = nw_parameters_create();
            nw_browser_t browser = nw_browser_create(desc, params);
            if (!browser) {
                return;
            }
            nw_browser_set_queue(browser, q);
            nw_browser_set_browse_results_changed_handler(
                browser,
                ^(nw_browse_result_t old_result, nw_browse_result_t new_result, bool batch_complete) {
                    (void)old_result;
                    (void)batch_complete;
                    if (gen != g_bonjour_generation || !new_result) {
                        return;
                    }
                    nw_endpoint_t ep = nw_browse_result_copy_endpoint(new_result);
                    if (ep && nw_endpoint_get_type(ep) == nw_endpoint_type_bonjour_service) {
                        nj_ios_bonjour_resolve_on_queue(ep, gen);
                    }
                }
            );
            nw_browser_set_state_changed_handler(browser, ^(nw_browser_state_t state, nw_error_t error) {
                (void)error;
                if (gen == g_bonjour_generation) {
                    g_bonjour_ready = state == nw_browser_state_ready;
                }
                // A failed browse never finds a PC again. iOS ends one so when it takes back its
                // connection while the app is suspended, so another starts in its place.
                if (state != nw_browser_state_failed) {
                    return;
                }
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)NSEC_PER_SEC), q, ^{
                    if (gen == g_bonjour_generation) {
                        nj_ios_bonjour_start();
                    }
                });
            });
            g_bonjour_browser = browser;
            nw_browser_start(browser);
        }
    });
    return true;
}

void nj_ios_bonjour_stop(void) {
    dispatch_queue_t q = nj_ios_bonjour_queue();
    dispatch_async(q, ^{
        @autoreleasepool {
            g_bonjour_generation += 1;
            if (g_bonjour_browser) {
                nw_browser_cancel(g_bonjour_browser);
                g_bonjour_browser = nil;
            }
            for (NSString *key in [g_bonjour_resolving allKeys]) {
                nw_connection_t conn = g_bonjour_resolving[key];
                if (conn) {
                    nw_connection_cancel(conn);
                }
            }
            [g_bonjour_resolving removeAllObjects];
        }
    });
    os_unfair_lock_lock(&g_bonjour_lock);
    [g_bonjour_pending removeAllObjects];
    os_unfair_lock_unlock(&g_bonjour_lock);
}

size_t nj_ios_bonjour_poll(char *buf, size_t cap) {
    if (!buf || cap <= 1) {
        return 0;
    }
    @autoreleasepool {
        NSMutableArray<NSString *> *taken = nil;
        os_unfair_lock_lock(&g_bonjour_lock);
        if (g_bonjour_pending.count > 0) {
            taken = g_bonjour_pending;
            g_bonjour_pending = nil;
        }
        os_unfair_lock_unlock(&g_bonjour_lock);
        if (!taken || taken.count == 0) {
            buf[0] = '\0';
            return 0;
        }
        size_t pos = 0;
        NSUInteger idx = 0;
        for (; idx < taken.count; idx++) {
            const char *utf8 = taken[idx].UTF8String;
            if (!utf8) {
                continue;
            }
            size_t len = strlen(utf8);
            size_t needed = len + 1;
            if (pos + needed >= cap) {
                if (pos == 0) {
                    continue;
                }
                break;
            }
            memcpy(buf + pos, utf8, len);
            pos += len;
            buf[pos++] = '\n';
        }
        buf[pos] = '\0';
        if (idx < taken.count) {
            os_unfair_lock_lock(&g_bonjour_lock);
            if (!g_bonjour_pending) {
                g_bonjour_pending = [NSMutableArray new];
            }
            for (NSUInteger j = idx; j < taken.count && g_bonjour_pending.count < 256; j++) {
                [g_bonjour_pending addObject:taken[j]];
            }
            os_unfair_lock_unlock(&g_bonjour_lock);
        }
        return pos;
    }
}

// ---------------------------------------------------------------------------
// Persistent copies of config files: NSUserDefaults and the Keychain
// ---------------------------------------------------------------------------
// tvOS lets an app write files only to Library/Caches, which the system empties when storage runs
// low. Config files the player can't lose (the PC list, settings, the pairing identity) are also
// kept here and put back when they're missing. NSUserDefaults is small on tvOS (a warning at 512 KB,
// termination at 1 MB); secrets go to the Keychain instead.

static NSString *nj_ios_defaults_key(const char *key) {
    NSString *name = key ? [NSString stringWithUTF8String:key] : nil;
    return name ? [@"nightjar.config." stringByAppendingString:name] : nil;
}

static bool nj_ios_copy_out(NSData *data, uint8_t **out_data, size_t *out_len) {
    if (!data || data.length == 0) {
        return false;
    }
    uint8_t *copy = (uint8_t *)malloc(data.length);
    if (!copy) {
        return false;
    }
    memcpy(copy, data.bytes, data.length);
    *out_data = copy;
    *out_len = data.length;
    return true;
}

bool nj_ios_defaults_write(const char *key, const uint8_t *data, size_t len) {
    @autoreleasepool {
        NSString *name = nj_ios_defaults_key(key);
        if (!name || !data) {
            return false;
        }
        [[NSUserDefaults standardUserDefaults] setObject:[NSData dataWithBytes:data length:len] forKey:name];
        return true;
    }
}

bool nj_ios_defaults_read(const char *key, uint8_t **out_data, size_t *out_len) {
    if (!out_data || !out_len) {
        return false;
    }
    *out_data = NULL;
    *out_len = 0;
    @autoreleasepool {
        NSString *name = nj_ios_defaults_key(key);
        if (!name) {
            return false;
        }
        return nj_ios_copy_out([[NSUserDefaults standardUserDefaults] dataForKey:name], out_data, out_len);
    }
}

// A generic password item per key, readable once the device has been unlocked after a restart. On
// tvOS it lives in the keychain every Apple TV user shares, like the NSUserDefaults copies: a
// per-user item would vanish on a user switch while the PC list it belongs to stayed.
static NSMutableDictionary *nj_ios_keychain_query(const char *key) {
    NSString *account = key ? [NSString stringWithUTF8String:key] : nil;
    if (!account) {
        return nil;
    }
    NSMutableDictionary *query = [@{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: @"io.github.ramazankara.nightjar.config",
        (__bridge id)kSecAttrAccount: account,
    } mutableCopy];
#if TARGET_OS_TV
    query[(__bridge id)kSecUseUserIndependentKeychain] = @YES;
#endif
    return query;
}

bool nj_ios_keychain_write(const char *key, const uint8_t *data, size_t len) {
    @autoreleasepool {
        NSMutableDictionary *query = nj_ios_keychain_query(key);
        if (!query || !data) {
            return false;
        }
        NSDictionary *values = @{
            (__bridge id)kSecValueData: [NSData dataWithBytes:data length:len],
            (__bridge id)kSecAttrAccessible: (__bridge id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        };
        OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query, (__bridge CFDictionaryRef)values);
        if (status == errSecItemNotFound) {
            [query addEntriesFromDictionary:values];
            status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
        }
        if (status != errSecSuccess) {
            NSLog(@"Nightjar keychain write of %s failed: %d", key, (int)status);
        }
        return status == errSecSuccess;
    }
}

bool nj_ios_keychain_read(const char *key, uint8_t **out_data, size_t *out_len) {
    if (!out_data || !out_len) {
        return false;
    }
    *out_data = NULL;
    *out_len = 0;
    @autoreleasepool {
        NSMutableDictionary *query = nj_ios_keychain_query(key);
        if (!query) {
            return false;
        }
        query[(__bridge id)kSecReturnData] = @YES;
        query[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
        CFTypeRef result = NULL;
        OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
        // Success with a null buffer means no saved item. Other failures must not
        // cause the app to create a new identity over an inaccessible one.
        if (status == errSecItemNotFound) {
            return true;
        }
        if (status != errSecSuccess) {
            NSLog(@"Nightjar keychain read of %s failed: %d", key, (int)status);
            return false;
        }
        return nj_ios_copy_out((__bridge_transfer NSData *)result, out_data, out_len);
    }
}

// Calls `work` once on the main queue, after what already waits there.
void nj_ios_on_main(void (*work)(void)) {
    dispatch_async(dispatch_get_main_queue(), ^{
        work();
    });
}

// Calls `moved` on the main queue (GCController's default for its handlers) when a button or stick of
// a controller changes. SDL only reads the controllers when asked, so nothing else tells of input. SDL
// does not set this handler itself. The Siri Remote has no extended gamepad and is left out.
void nj_ios_watch_pads(void (*moved)(void)) {
    static id connected = nil;
    if (connected) {
        return;
    }
    void (^watch)(GCController *) = ^(GCController *controller) {
        controller.extendedGamepad.valueChangedHandler = ^(GCExtendedGamepad *gamepad, GCControllerElement *element) {
            (void)gamepad;
            (void)element;
            moved();
        };
    };
    connected = [[NSNotificationCenter defaultCenter] addObserverForName:GCControllerDidConnectNotification
                                                                  object:nil
                                                                   queue:nil
                                                              usingBlock:^(NSNotification *note) {
                                                                  watch((GCController *)note.object);
                                                              }];
    for (GCController *controller in [GCController controllers]) {
        watch(controller);
    }
}

#endif // TARGET_OS_IPHONE
