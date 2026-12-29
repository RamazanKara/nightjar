// Leave trackpad swipes to the PC only while Nightjar's stream has the mouse.
// The tap lives on AppKit's run loop. It sees only Dock control events, never keys,
// pointer movement, clicks, scrolls or the underlying finger contacts SDL receives.
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>

// These Quartz event numbers are undocumented. Only consume a recognized hardware
// swipe, and only from its beginning. New event types and phases pass through.
static const CGEventType dockEvent = (CGEventType)30;
static const CGEventField gestureKind = (CGEventField)110;
static const CGEventField gesturePhase = (CGEventField)132;
enum { NJDockSwipe = 23, NJSwipeBegan = 1, NJSwipeChanged = 2, NJSwipeEnded = 4, NJSwipeCancelled = 8 };

@interface NJMacSwipes : NSObject
@property(nonatomic, weak) NSWindow *window;
@property(nonatomic) CFMachPortRef tap;
@property(nonatomic) BOOL ownsSwipe;
@property(atomic) BOOL disabled;
@end

@implementation NJMacSwipes
- (void)dealloc {
    if (_tap) {
        CFMachPortInvalidate(_tap);
        CFRelease(_tap);
    }
}
@end

static CGEventRef swipe(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *owner) {
    NJMacSwipes *capture = (__bridge NJMacSwipes *)owner;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        // Never re-enable a tap the user or system disabled.
        capture.disabled = YES;
        return event;
    }
    if (type != dockEvent || !event || capture.disabled ||
        CGEventGetIntegerValueField(event, kCGEventSourceUnixProcessID) != 0 ||
        CGEventGetIntegerValueField(event, gestureKind) != NJDockSwipe) {
        return event;
    }
    NSWindow *window = capture.window;
    if (!window.isKeyWindow || !NSApp.isActive || NSApp.modalWindow || window.attachedSheet) {
        capture.ownsSwipe = NO;
        return event;
    }
    switch (CGEventGetIntegerValueField(event, gesturePhase)) {
        case NJSwipeBegan:
            capture.ownsSwipe = YES;
            return NULL;
        case NJSwipeChanged:
            return capture.ownsSwipe ? NULL : event;
        case NJSwipeEnded:
        case NJSwipeCancelled:
            if (capture.ownsSwipe) {
                capture.ownsSwipe = NO;
                return NULL;
            }
            break;
        default:
            capture.ownsSwipe = NO;
            break;
    }
    return event;
}

void *nj_mac_swipes_start(void *window) {
    if (!window || !NSThread.isMainThread) return NULL;
    NJMacSwipes *capture = [NJMacSwipes new];
    capture.window = (__bridge NSWindow *)window;
    capture.tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap,
                                   kCGEventTapOptionDefault, CGEventMaskBit(dockEvent),
                                   swipe, (__bridge void *)capture);
    if (!capture.tap || !CGEventTapIsEnabled(capture.tap)) return NULL;
    CFRunLoopSourceRef source = CFMachPortCreateRunLoopSource(NULL, capture.tap, 0);
    if (!source) return NULL;
    CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
    CFRelease(source);
    return (__bridge_retained void *)capture;
}

bool nj_mac_swipes_disabled(void *handle) {
    return ((__bridge NJMacSwipes *)handle).disabled;
}

void nj_mac_swipes_stop(void *handle) {
    if (!handle) {
        return;
    }
    NJMacSwipes *capture = (__bridge_transfer NJMacSwipes *)handle;
    capture.disabled = YES;
    // Keep the tap's callback context alive until the main thread has retired the source.
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (capture.tap) {
                CFMachPortInvalidate(capture.tap);
            }
        });
    }
}
