// Leaves Nightjar for the Home Screen of an iPhone or iPad, as a swipe up does. iOS has no public call
// for it: a later iOS can take this one away, and Apple's App Store refuses it, so build.rs leaves
// this file out with NIGHTJAR_APP_STORE=1.
//
// Main thread only. Compiled with `-fobjc-arc -Wall -Werror`.

#import <UIKit/UIKit.h>
#import <objc/message.h>
#include <stdbool.h>

// False where this iOS has no such call.
bool nj_ios_go_home(void) {
    UIApplication *app = UIApplication.sharedApplication;
    SEL suspend = NSSelectorFromString(@"suspend");
    if (![app respondsToSelector:suspend]) {
        return false;
    }
    ((void (*)(id, SEL))objc_msgSend)(app, suspend);
    return true;
}
