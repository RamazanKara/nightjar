// Raw mouse motion on macOS through GameController's GCMouse: the device's own counts, not
// affected by the system's tracking speed or pointer acceleration (GCMouseInput.h). NSEvent's
// deltas, which SDL reports, have both applied.
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.

#import <Foundation/Foundation.h>
#import <GameController/GameController.h>
#include <dispatch/dispatch.h>
#include <os/lock.h>
#include <stdint.h>

typedef void (*nj_raw_mouse_moved)(float dx, float dy);
typedef void (*nj_raw_mouse_count)(int32_t mice);

static os_unfair_lock g_raw_mouse_lock = OS_UNFAIR_LOCK_INIT;
static nj_raw_mouse_moved g_moved = NULL;
static nj_raw_mouse_count g_count = NULL;
static dispatch_queue_t g_queue = NULL;
static id g_connect_observer = nil;
static id g_disconnect_observer = nil;

static void nj_raw_mouse_attach(GCMouse *mouse) {
    mouse.handlerQueue = g_queue;
    mouse.mouseInput.mouseMovedHandler = ^(GCMouseInput *input, float dx, float dy) {
        (void)input;
        os_unfair_lock_lock(&g_raw_mouse_lock);
        nj_raw_mouse_moved moved = g_moved;
        // The callback runs under the lock, so nj_raw_mouse_stop returns only after the last one.
        if (moved) {
            // GCMouse reports up as positive; the stream sends down as positive.
            moved(dx, -dy);
        }
        os_unfair_lock_unlock(&g_raw_mouse_lock);
    };
}

static void nj_raw_mouse_report_count(void) {
    os_unfair_lock_lock(&g_raw_mouse_lock);
    nj_raw_mouse_count count = g_count;
    if (count) {
        count((int32_t)GCMouse.mice.count);
    }
    os_unfair_lock_unlock(&g_raw_mouse_lock);
}

// Starts raw motion reports for every mouse, now and as they connect. Call from the main thread.
void nj_raw_mouse_start(nj_raw_mouse_moved moved, nj_raw_mouse_count count) {
    @autoreleasepool {
        os_unfair_lock_lock(&g_raw_mouse_lock);
        g_moved = moved;
        g_count = count;
        os_unfair_lock_unlock(&g_raw_mouse_lock);
        if (!g_queue) {
            dispatch_queue_attr_t attr = dispatch_queue_attr_make_with_qos_class(
                DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0);
            g_queue = dispatch_queue_create("nightjar.raw-mouse", attr);
        }
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        if (g_connect_observer) {
            [center removeObserver:g_connect_observer];
            g_connect_observer = nil;
        }
        if (g_disconnect_observer) {
            [center removeObserver:g_disconnect_observer];
            g_disconnect_observer = nil;
        }
        g_connect_observer = [center addObserverForName:GCMouseDidConnectNotification
                                                 object:nil
                                                  queue:[NSOperationQueue mainQueue]
                                             usingBlock:^(NSNotification *note) {
            GCMouse *mouse = note.object;
            if (mouse) {
                nj_raw_mouse_attach(mouse);
            }
            nj_raw_mouse_report_count();
        }];
        g_disconnect_observer = [center addObserverForName:GCMouseDidDisconnectNotification
                                                    object:nil
                                                     queue:[NSOperationQueue mainQueue]
                                                usingBlock:^(NSNotification *note) {
            GCMouse *mouse = note.object;
            mouse.mouseInput.mouseMovedHandler = nil;
            // The array still lists the leaving mouse during this notification.
            dispatch_async(dispatch_get_main_queue(), ^{
                nj_raw_mouse_report_count();
            });
        }];
        for (GCMouse *mouse in GCMouse.mice) {
            nj_raw_mouse_attach(mouse);
        }
        nj_raw_mouse_report_count();
    }
}

// Stops the reports; no callback runs after this returns. Call from the main thread.
void nj_raw_mouse_stop(void) {
    @autoreleasepool {
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        if (g_connect_observer) {
            [center removeObserver:g_connect_observer];
            g_connect_observer = nil;
        }
        if (g_disconnect_observer) {
            [center removeObserver:g_disconnect_observer];
            g_disconnect_observer = nil;
        }
        for (GCMouse *mouse in GCMouse.mice) {
            mouse.mouseInput.mouseMovedHandler = nil;
        }
        os_unfair_lock_lock(&g_raw_mouse_lock);
        g_moved = NULL;
        g_count = NULL;
        os_unfair_lock_unlock(&g_raw_mouse_lock);
    }
}
