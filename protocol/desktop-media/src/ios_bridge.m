// Native iOS / iPadOS platform bridge for Nightjar:
// display/ProMotion/EDR/safe-area, orientation, AVAudioSession, CoreHaptics, CoreMotion,
// NWPathMonitor, UIPasteboard (changeCount + PNG), battery/thermal, keyboard inset,
// Apple Pencil interaction, UIActivityViewController share sheet, and QR scanner.
// Compiled with `-fobjc-arc -Wall -Werror -miphoneos-version-min=16.0` (or simulator equivalent).

#import <TargetConditionals.h>
#if TARGET_OS_IPHONE

#import <AVFoundation/AVFoundation.h>
#import <CoreHaptics/CoreHaptics.h>
#import <CoreMotion/CoreMotion.h>
#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#include <arpa/inet.h>
#include <net/if.h>
#include <netinet/in.h>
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

static UIScreen *nj_ios_screen_for_window(void *ui_window) {
    if (ui_window) {
        UIWindow *win = (__bridge UIWindow *)ui_window;
        if (win.windowScene && win.windowScene.screen) {
            return win.windowScene.screen;
        }
        if (win.screen) {
            return win.screen;
        }
    }
    for (UIScene *scene in [UIApplication sharedApplication].connectedScenes) {
        if ([scene isKindOfClass:[UIWindowScene class]]) {
            UIWindowScene *ws = (UIWindowScene *)scene;
            if (ws.activationState == UISceneActivationStateForegroundActive && ws.screen) {
                return ws.screen;
            }
        }
    }
    for (UIScene *scene in [UIApplication sharedApplication].connectedScenes) {
        if ([scene isKindOfClass:[UIWindowScene class]]) {
            UIWindowScene *ws = (UIWindowScene *)scene;
            if (ws.screen) {
                return ws.screen;
            }
        }
    }
    return nil;
}

static UIWindow *nj_ios_active_window(void *ui_window) {
    if (ui_window) {
        return (__bridge UIWindow *)ui_window;
    }
    for (UIScene *scene in [UIApplication sharedApplication].connectedScenes) {
        if ([scene isKindOfClass:[UIWindowScene class]]) {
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

bool nj_ios_reduces_motion(void) {
    @autoreleasepool {
        return UIAccessibilityIsReduceMotionEnabled() ? true : false;
    }
}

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

// ---------------------------------------------------------------------------
// AVAudioSession, Mic Permission, Interruption & Route Change Tracking
// ---------------------------------------------------------------------------

static _Atomic uint64_t g_audio_route_gen = 1;
static _Atomic bool g_audio_interrupted = false;
static _Atomic bool g_audio_session_wanted = false;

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
                atomic_store(&g_audio_interrupted, false);
                if (atomic_load(&g_audio_session_wanted)) {
                    NSError *err = nil;
                    [[AVAudioSession sharedInstance] setActive:YES error:&err];
                    atomic_fetch_add(&g_audio_route_gen, 1);
                }
            }
        }];
        [nc addObserverForName:AVAudioSessionRouteChangeNotification
                        object:nil
                         queue:nil
                    usingBlock:^(NSNotification *note) {
            (void)note;
            atomic_fetch_add(&g_audio_route_gen, 1);
        }];
    });
}

bool nj_ios_audio_configure(bool with_mic, bool allow_bluetooth) {
    @autoreleasepool {
        nj_ios_install_audio_observers();
        AVAudioSession *session = [AVAudioSession sharedInstance];
        NSError *err = nil;
        AVAudioSessionCategory category = with_mic
            ? AVAudioSessionCategoryPlayAndRecord
            : AVAudioSessionCategoryPlayback;
        AVAudioSessionMode mode = with_mic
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
        if (![session setCategory:category mode:mode options:opts error:&err]) {
            NSLog(@"Nightjar AVAudioSession setCategory failed: %@", err);
            return false;
        }
        [session setPreferredSampleRate:48000.0 error:nil];
        [session setPreferredIOBufferDuration:0.005 error:nil];
        if (![session setActive:YES error:&err]) {
            NSLog(@"Nightjar AVAudioSession setActive failed: %@", err);
            return false;
        }
        atomic_store(&g_audio_interrupted, false);
        atomic_store(&g_audio_session_wanted, true);
        return true;
    }
}

void nj_ios_audio_deactivate(void) {
    @autoreleasepool {
        atomic_store(&g_audio_session_wanted, false);
        NSError *err = nil;
        [[AVAudioSession sharedInstance]
            setActive:NO
          withOptions:AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
                error:&err];
    }
}

uint64_t nj_ios_audio_route_generation(void) {
    return atomic_load(&g_audio_route_gen);
}

bool nj_ios_audio_is_interrupted(void) {
    return atomic_load(&g_audio_interrupted);
}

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

// style: 0=Light, 1=Medium, 2=Rigid
void nj_ios_haptics_tap(int32_t style) {
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            static UIImpactFeedbackGenerator *g_tap_light = nil;
            static UIImpactFeedbackGenerator *g_tap_medium = nil;
            static UIImpactFeedbackGenerator *g_tap_rigid = nil;
            static dispatch_once_t onceToken;
            dispatch_once(&onceToken, ^{
                g_tap_light = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleLight];
                g_tap_medium = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleMedium];
                g_tap_rigid = [[UIImpactFeedbackGenerator alloc] initWithStyle:UIImpactFeedbackStyleRigid];
            });
            UIImpactFeedbackGenerator *gen = g_tap_light;
            if (style == 1) {
                gen = g_tap_medium;
            } else if (style == 2) {
                gen = g_tap_rigid;
            }
            [gen impactOccurred];
        }
    });
}

// ---------------------------------------------------------------------------
// CoreMotion (Device Gyro / Accel Fallback for Telescopic Controllers)
// ---------------------------------------------------------------------------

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

bool nj_ios_motion_read(
    float *gx, float *gy, float *gz,
    float *ax, float *ay, float *az
) {
    @autoreleasepool {
        if (!g_motion || !g_motion.isDeviceMotionActive) {
            return false;
        }
        CMDeviceMotion *m = g_motion.deviceMotion;
        if (!m) {
            return false;
        }
        // Rotation rate in rad/s, acceleration in m/s^2 (matching SDL3 / Moonlight conventions).
        const float G = 9.80665f;
        if (gx) *gx = (float)m.rotationRate.x;
        if (gy) *gy = (float)m.rotationRate.y;
        if (gz) *gz = (float)m.rotationRate.z;
        if (ax) *ax = (float)((m.gravity.x + m.userAcceleration.x) * G);
        if (ay) *ay = (float)((m.gravity.y + m.userAcceleration.y) * G);
        if (az) *az = (float)((m.gravity.z + m.userAcceleration.z) * G);
        return true;
    }
}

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

void nj_ios_free_buffer(uint8_t *ptr) {
    free(ptr);
}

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

// ---------------------------------------------------------------------------
// Battery, Thermal State, Keyboard Occlusion Height & Share Sheet
// ---------------------------------------------------------------------------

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

int32_t nj_ios_thermal_state(void) {
    @autoreleasepool {
        return (int32_t)[NSProcessInfo processInfo].thermalState;
    }
}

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
            CGRect local = [win convertRect:endFrame fromWindow:nil];
            CGFloat overlap = win.bounds.size.height - local.origin.y;
            nj_ios_store_float(&g_keyboard_height_bits, overlap > 0.0 ? (float)overlap : 0.0f);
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

bool nj_ios_share_file(void *ui_window, const char *path) {
    (void)ui_window;
    if (!path || path[0] == '\0') {
        return false;
    }
    NSString *nsPath = [NSString stringWithUTF8String:path];
    if (!nsPath) {
        return false;
    }
    NSURL *url = [NSURL fileURLWithPath:nsPath];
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
                [[UIActivityViewController alloc] initWithActivityItems:@[url] applicationActivities:nil];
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

// ---------------------------------------------------------------------------
// Camera QR Code Scanner for rubylight://pair and rubylight://invite
// ---------------------------------------------------------------------------

static os_unfair_lock g_qr_lock = OS_UNFAIR_LOCK_INIT;
static char *g_qr_result = NULL;

@interface NJQrScannerVC : UIViewController <AVCaptureMetadataOutputObjectsDelegate>
@property (nonatomic, strong) AVCaptureSession *session;
@property (nonatomic, strong) AVCaptureVideoPreviewLayer *preview;
@property (nonatomic, strong) dispatch_queue_t sessionQueue;
@property (nonatomic, assign) BOOL dismissed;
#if !TARGET_OS_SIMULATOR
- (void)startCaptureSession;
#endif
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
    [cancel setTitle:@"Cancel" forState:UIControlStateNormal];
    cancel.titleLabel.font = [UIFont boldSystemFontOfSize:17.0];
    [cancel setTitleColor:[UIColor whiteColor] forState:UIControlStateNormal];
    cancel.backgroundColor = [UIColor colorWithWhite:0.1 alpha:0.75];
    cancel.layer.cornerRadius = 12.0;
    cancel.translatesAutoresizingMaskIntoConstraints = NO;
    [cancel addTarget:self action:@selector(onCancel) forControlEvents:UIControlEventTouchUpInside];
    [self.view addSubview:cancel];
    [NSLayoutConstraint activateConstraints:@[
        [cancel.topAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.topAnchor constant:16.0],
        [cancel.trailingAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.trailingAnchor constant:-16.0],
        [cancel.widthAnchor constraintGreaterThanOrEqualToConstant:88.0],
        [cancel.heightAnchor constraintEqualToConstant:44.0],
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
                    [strongSelf dismissScanner];
                }
            });
        }];
    } else {
        NSLog(@"Nightjar QR scanner: camera permission restricted or denied (%ld)", (long)status);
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
    self.preview.frame = self.view.bounds;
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
    self.preview.frame = self.view.bounds;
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

bool nj_ios_qr_scan_start(void *ui_window) {
    (void)ui_window;
#if TARGET_OS_SIMULATOR
    return false;
#else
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
            scanner.modalPresentationStyle = UIModalPresentationFullScreen;
            [vc presentViewController:scanner animated:YES completion:nil];
        }
    });
    return true;
#endif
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

// ---------------------------------------------------------------------------
// NWBrowser (_nvstream._tcp) Bonjour LAN Discovery (no multicast entitlement)
// ---------------------------------------------------------------------------

static os_unfair_lock g_bonjour_lock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray<NSString *> *g_bonjour_pending = nil;

// Accessed strictly on nj_ios_bonjour_queue().
static nw_browser_t g_bonjour_browser = nil;
static NSMutableDictionary<NSString *, nw_connection_t> *g_bonjour_resolving = nil;
static uint64_t g_bonjour_generation = 0;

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
    dispatch_async(q, ^{
        @autoreleasepool {
            g_bonjour_generation += 1;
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
                (void)state;
                (void)error;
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

#endif // TARGET_OS_IPHONE
