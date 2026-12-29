// "Send system keys" on macOS (system_keys/macos.rs): while the stream holds the keyboard, the
// Mac's own shortcuts go to the PC instead of acting on this Mac.
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.
//
// The menu bar's Command shortcuts (Quit on Command+Q, Close on Command+W, Hide, Minimize) are
// this app's own: SDL puts a key in its queue in -[SDL3Application sendEvent:] before calling
// [super sendEvent:], and a local event monitor runs inside [super sendEvent:], ahead of the
// menu's key equivalents. A monitor that returns nil keeps the press from the menu after the
// stream has it. The monitor is scoped to the stream's own window: it never swallows Command
// keys for another window, a modal dialog, an attached sheet, a local text field or an active
// IME composition.
//
// The others (Command+Tab, Command+Space, Mission Control, Spaces, the screenshot keys, input
// sources) are WindowServer's global hot keys, which never reach an app while they are on.
// CGSSetGlobalHotKeyOperatingMode turns them off for the whole login session, not one window (SDL's
// Cocoa keyboard grab makes the same call, but only when built with SDL_MAC_NO_SANDBOX), and
// WindowServer turns them back on when this process ends. The call is private, so it is looked up
// at run time; without it they stay on. The mode read before disabling is saved and restored, and
// AppKit deactivation/termination observations hand the shortcuts back even if the stream's
// teardown does not run.
//
// That mode has no exception for the mouse buttons a player set to Mission Control, Application
// windows or Show Desktop in System Settings: a press WindowServer would have kept arrives here
// instead. A second monitor takes it from SDL before the window's view gets it, and the Dock is
// asked for what the button opens (system_keys::mac_mouse_action). A press on another app's window
// never comes here, so the shortcuts go back on while the pointer is off the stream
// (system_keys::mac_lends_to_pointer).

#import <AppKit/AppKit.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef bool (*nj_menu_keys_held_fn)(void);
typedef void (*nj_macos_deactivate_fn)(void);
typedef bool (*nj_mouse_pressed_fn)(int32_t button, uint32_t modifiers);
typedef bool (*nj_input_again_fn)(void);

// The stream's window holding the keyboard, main thread only; weak so a deallocated window is
// never touched.
static __weak NSWindow *nj_held_window;
static id nj_menu_key_monitor;
static id nj_mouse_button_monitor;
static id nj_input_again_monitor;
static id nj_resign_active_observer;
static id nj_will_terminate_observer;
static id nj_resign_key_observer;

// Sets or clears the stream's window that the menu-key monitor is scoped to, on the main thread.
void nj_macos_set_held_window(void *ns_window) {
    if (ns_window == NULL) {
        nj_held_window = nil;
    } else {
        nj_held_window = (__bridge NSWindow *)ns_window;
    }
}

// Whether the event belongs to the stream's own window, in front with no dialog or sheet over it.
static bool nj_is_the_streams(NSEvent *event) {
    if (![NSApp isActive] || [NSApp modalWindow] != nil) {
        return false;
    }
    NSWindow *win = nj_held_window;
    return win != nil && event.window == win && [win isKeyWindow] && [win attachedSheet] == nil;
}

// Installs the monitor and AppKit observers once, on the main thread: a key press with Command
// held never reaches the menu bar while `held` says the stream holds the keyboard, the app is
// active and the press belongs to the stream's own key window outside text editing or an IME.
void nj_macos_install_menu_key_monitor(nj_menu_keys_held_fn held, nj_macos_deactivate_fn on_deactivate) {
    if (nj_menu_key_monitor || !held) {
        return;
    }
    nj_menu_key_monitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                                                handler:^NSEvent *(NSEvent *event) {
        if ((event.modifierFlags & NSEventModifierFlagCommand) == 0 || !held()) {
            return event;
        }
        if (!nj_is_the_streams(event)) {
            return event;
        }
        id fr = [event.window firstResponder];
        if (fr != nil && [fr isKindOfClass:[NSText class]]) {
            return event;
        }
        if (fr != nil && [fr conformsToProtocol:@protocol(NSTextInputClient)] &&
            [(id<NSTextInputClient>)fr hasMarkedText]) {
            return event;
        }
        return nil;
    }];

    NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
    nj_resign_active_observer = [center addObserverForName:NSApplicationWillResignActiveNotification
                                                    object:nil
                                                     queue:nil
                                                usingBlock:^(NSNotification *note) {
        (void)note;
        nj_held_window = nil;
        if (on_deactivate) {
            on_deactivate();
        }
    }];
    nj_will_terminate_observer = [center addObserverForName:NSApplicationWillTerminateNotification
                                                     object:nil
                                                      queue:nil
                                                 usingBlock:^(NSNotification *note) {
        (void)note;
        nj_held_window = nil;
        if (on_deactivate) {
            on_deactivate();
        }
    }];
    nj_resign_key_observer = [center addObserverForName:NSWindowDidResignKeyNotification
                                                 object:nil
                                                  queue:nil
                                             usingBlock:^(NSNotification *note) {
        NSWindow *win = nj_held_window;
        if (win != nil && note.object == (id)win) {
            nj_held_window = nil;
            if (on_deactivate) {
                on_deactivate();
            }
        }
    }];
    (void)nj_resign_active_observer;
    (void)nj_will_terminate_observer;
    (void)nj_resign_key_observer;
}

// A mouse button's entry in macOS's table of shortcuts (system_keys::MacMouseShortcut).
typedef struct {
    int32_t id;
    uint32_t buttons;
    uint32_t modifiers;
} nj_mouse_shortcut;

// Reads the shortcuts that are set to a mouse button and on, as System Settings saved them
// ({enabled, value: {type: "button", parameters: [button bit, button bit, modifiers]}}). Returns
// how many it wrote to `out`.
int32_t nj_macos_mouse_shortcuts(nj_mouse_shortcut *out, int32_t capacity) {
    @autoreleasepool {
        CFStringRef domain = CFSTR("com.apple.symbolichotkeys");
        CFPreferencesAppSynchronize(domain);
        NSDictionary *table = CFBridgingRelease(CFPreferencesCopyAppValue(CFSTR("AppleSymbolicHotKeys"), domain));
        if (![table isKindOfClass:[NSDictionary class]]) {
            return 0;
        }
        int32_t count = 0;
        for (id key in table) {
            NSDictionary *entry = table[key];
            if (count == capacity || ![key isKindOfClass:[NSString class]] ||
                ![entry isKindOfClass:[NSDictionary class]]) {
                continue;
            }
            id enabled = entry[@"enabled"];
            NSDictionary *value = entry[@"value"];
            if (![enabled isKindOfClass:[NSNumber class]] || ![enabled boolValue] ||
                ![value isKindOfClass:[NSDictionary class]] || ![value[@"type"] isEqual:@"button"]) {
                continue;
            }
            NSArray *parameters = value[@"parameters"];
            if (![parameters isKindOfClass:[NSArray class]] || parameters.count < 3 ||
                ![parameters[0] isKindOfClass:[NSNumber class]] || ![parameters[2] isKindOfClass:[NSNumber class]]) {
                continue;
            }
            out[count++] = (nj_mouse_shortcut){
                .id = [key intValue],
                .buttons = [parameters[0] unsignedIntValue],
                .modifiers = [parameters[2] unsignedIntValue],
            };
        }
        return count;
    }
}

// Installs the mouse-button monitor once, on the main thread. A press on the stream's window that
// `pressed` takes never reaches SDL, nor does its release.
void nj_macos_install_mouse_button_monitor(nj_mouse_pressed_fn pressed) {
    if (nj_mouse_button_monitor || !pressed) {
        return;
    }
    NSEventMask buttons = NSEventMaskRightMouseDown | NSEventMaskRightMouseUp | NSEventMaskOtherMouseDown |
                          NSEventMaskOtherMouseUp;
    __block uint32_t taken = 0;
    nj_mouse_button_monitor = [NSEvent addLocalMonitorForEventsMatchingMask:buttons
                                                                    handler:^NSEvent *(NSEvent *event) {
        NSInteger button = event.buttonNumber;
        if (button < 0 || button > 31) {
            return event;
        }
        uint32_t bit = 1u << button;
        bool was_taken = (taken & bit) != 0;
        taken &= ~bit;
        if (event.type == NSEventTypeRightMouseUp || event.type == NSEventTypeOtherMouseUp) {
            return was_taken ? nil : event;
        }
        if (!nj_is_the_streams(event) || !pressed((int32_t)button, (uint32_t)event.modifierFlags)) {
            return event;
        }
        taken |= bit;
        return nil;
    }];
}

// Asks the Dock for Mission Control, Application windows or Show Desktop. The call is private, so
// it is looked up at run time; false when this macOS lacks it.
bool nj_macos_ask_dock(const char *notification) {
    static void (*send)(CFStringRef, int32_t);
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        send = (void (*)(CFStringRef, int32_t))dlsym(RTLD_DEFAULT, "CoreDockSendNotification");
    });
    if (!send) {
        return false;
    }
    @autoreleasepool {
        send((__bridge CFStringRef)[NSString stringWithUTF8String:notification], 0);
    }
    return true;
}

static void nj_remove_input_again_monitor(void) {
    if (nj_input_again_monitor) {
        [NSEvent removeMonitor:nj_input_again_monitor];
        nj_input_again_monitor = nil;
    }
}

// Whether the pointer is over the stream's window, by its frame, and the modifiers held now. On
// the main thread. What lies under the pointer is not asked: that takes WindowServer up to
// several milliseconds. True without a held window.
bool nj_macos_pointer_over_stream(uint32_t *modifiers) {
    *modifiers = (uint32_t)[NSEvent modifierFlags];
    NSWindow *win = nj_held_window;
    return win == nil || NSMouseInRect([NSEvent mouseLocation], win.frame, NO);
}

// Calls `again`, on the main thread, at each input the stream's window gets from `delay` seconds
// on, until it returns true. Until the Dock's animation has started, input can still arrive that
// says nothing about what is on screen.
void nj_macos_when_input_again(nj_input_again_fn again, double delay) {
    nj_remove_input_again_monitor();
    NSTimeInterval from = NSProcessInfo.processInfo.systemUptime + delay;
    NSEventMask input = NSEventMaskMouseMoved | NSEventMaskLeftMouseDown | NSEventMaskScrollWheel |
                        NSEventMaskKeyDown | NSEventMaskFlagsChanged;
    __block bool done = false;
    nj_input_again_monitor = [NSEvent addLocalMonitorForEventsMatchingMask:input
                                                                   handler:^NSEvent *(NSEvent *event) {
        if (!done && event.timestamp >= from && nj_is_the_streams(event) && again()) {
            done = true;
            // Not from inside the monitor's own call.
            id spent = nj_input_again_monitor;
            dispatch_async(dispatch_get_main_queue(), ^{
                if (spent && spent == nj_input_again_monitor) {
                    nj_remove_input_again_monitor();
                }
            });
        }
        return event;
    }];
}

typedef int32_t (*nj_cgs_connection_fn)(void);
typedef int32_t (*nj_cgs_get_mode_fn)(int32_t connection, int32_t *mode);
typedef int32_t (*nj_cgs_set_mode_fn)(int32_t connection, int32_t mode);

static nj_cgs_connection_fn nj_cgs_connection;
static nj_cgs_get_mode_fn nj_cgs_get_mode;
static nj_cgs_set_mode_fn nj_cgs_set_mode;
static dispatch_once_t nj_cgs_once;

static void nj_load_cgs_symbols(void) {
    dispatch_once(&nj_cgs_once, ^{
        nj_cgs_connection = (nj_cgs_connection_fn)dlsym(RTLD_DEFAULT, "_CGSDefaultConnection");
        nj_cgs_get_mode = (nj_cgs_get_mode_fn)dlsym(RTLD_DEFAULT, "CGSGetGlobalHotKeyOperatingMode");
        nj_cgs_set_mode = (nj_cgs_set_mode_fn)dlsym(RTLD_DEFAULT, "CGSSetGlobalHotKeyOperatingMode");
    });
}

// Reads WindowServer's global hot-key mode. Returns 0 when done, -1 when the private calls are
// missing.
int32_t nj_macos_get_global_hotkeys_mode(int32_t *out_mode) {
    if (out_mode == NULL) {
        return -1;
    }
    nj_load_cgs_symbols();
    if (!nj_cgs_connection || !nj_cgs_get_mode) {
        return -1;
    }
    return nj_cgs_get_mode(nj_cgs_connection(), out_mode);
}

// Sets WindowServer's global hot-key mode (CGSGlobalHotKeyEnable is 0, CGSGlobalHotKeyDisable 1),
// from any thread. Returns 0 when done, -1 when this macOS lacks the calls, otherwise
// WindowServer's CGError.
int32_t nj_macos_set_global_hotkeys_mode(int32_t mode) {
    nj_load_cgs_symbols();
    if (!nj_cgs_connection || !nj_cgs_set_mode) {
        return -1;
    }
    return nj_cgs_set_mode(nj_cgs_connection(), mode);
}
