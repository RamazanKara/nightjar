// Shared by macOS, iOS and tvOS. Each NWPath change starts a new local generation.
#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <os/lock.h>
#include <net/if.h>
#include <string.h>

typedef struct {
    bool satisfied;
    bool wifi;
    bool cellular;
    bool wired;
    bool expensive;
    bool constrained;
    uint64_t generation;
    char adapter[IFNAMSIZ];
} NJIosNetworkInfo;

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
        __block NJIosNetworkInfo info = {0};
        info.satisfied = (nw_path_get_status(path) == nw_path_status_satisfied);
        info.wifi = nw_path_uses_interface_type(path, nw_interface_type_wifi);
        info.cellular = nw_path_uses_interface_type(path, nw_interface_type_cellular);
        info.wired = nw_path_uses_interface_type(path, nw_interface_type_wired);
        info.expensive = nw_path_is_expensive(path);
        info.constrained = nw_path_is_constrained(path);
        nw_path_enumerate_interfaces(path, ^bool(nw_interface_t interface) {
            nw_interface_type_t type = nw_interface_get_type(interface);
            if ((type == nw_interface_type_wifi && info.wifi) || (type == nw_interface_type_wired && info.wired)) {
                const char *name = nw_interface_get_name(interface);
                if (name) strlcpy(info.adapter, name, sizeof(info.adapter));
                return false;
            }
            return true;
        });
        os_unfair_lock_lock(&g_net_lock);
        info.generation = g_net_info.generation + 1;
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
