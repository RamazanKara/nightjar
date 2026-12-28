// Observes the physical Siri Remote without taking over GameController input. tvOS only.
#import <GameController/GameController.h>
#include <stdbool.h>
#include <stdint.h>

bool nj_siri_remote_available(void);
bool nj_siri_remote_arm(uint64_t generation, void (*lost)(uint64_t));
void nj_siri_remote_disarm(void);

static uint64_t gGeneration;
static id gDisconnectObserver;

static bool nj_is_siri_remote(GCController *controller) {
    if (controller.microGamepad == nil || controller.extendedGamepad != nil) {
        return false;
    }
    NSString *category = controller.productCategory;
    return [category isEqualToString:GCProductCategorySiriRemote1stGen] ||
           [category isEqualToString:GCProductCategorySiriRemote2ndGen];
}

static GCController *nj_find_siri_remote(void) {
    if (nj_is_siri_remote(GCController.current)) {
        return GCController.current;
    }
    for (GCController *controller in GCController.controllers) {
        if (nj_is_siri_remote(controller)) {
            return controller;
        }
    }
    return nil;
}

bool nj_siri_remote_available(void) {
    return nj_find_siri_remote() != nil;
}

void nj_siri_remote_disarm(void) {
    if (gDisconnectObserver != nil) {
        [NSNotificationCenter.defaultCenter removeObserver:gDisconnectObserver];
        gDisconnectObserver = nil;
    }
    gGeneration = 0;
}

bool nj_siri_remote_arm(uint64_t generation, void (*lost)(uint64_t)) {
    nj_siri_remote_disarm();
    GCController *remote = nj_find_siri_remote();
    if (remote == nil) {
        return false;
    }
    gGeneration = generation;
    gDisconnectObserver = [NSNotificationCenter.defaultCenter
        addObserverForName:GCControllerDidDisconnectNotification
                    object:remote
                     queue:NSOperationQueue.mainQueue
                usingBlock:^(NSNotification *note) {
                  if (generation == gGeneration) {
                      nj_siri_remote_disarm();
                      lost(generation);
                  }
                }];
    return true;
}
