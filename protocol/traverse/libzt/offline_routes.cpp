// SPDX-License-Identifier: GPL-3.0-only
// Exercise the pinned ZeroTier Sockets SDK offline, with two managed networks.
#ifdef NDEBUG
#error Compile the route test with assertions enabled
#endif
#include "NodeService.hpp"
#include "VirtualTap.hpp"
#include <cassert>
#include <atomic>
#include <fstream>
#include <string>

using namespace ZeroTier;
namespace ZeroTier { extern NodeService* zts_service; }
extern "C" int rubylight_zt_interface(uint64_t);
extern "C" int rubylight_zt_prefix(uint64_t, uint32_t);
extern "C" int rubylight_zt_bind(int, unsigned int);

// Observe ARP for each advertised next hop, without sending to a real network.
static std::atomic<int> arps[3] = {};
static void observe(void*, void*, uint64_t id, const MAC&, const MAC&, unsigned int type,
                    unsigned int, const void* data, unsigned int len)
{
    if (type == 0x806 && len >= 28) {
        assert(id == 1 || id == 2);
        const auto* arp = static_cast<const unsigned char*>(data);
        if (arp[24] == 10 && arp[25] == id && arp[26] == 0 && arp[27] == 1) ++arps[id];
    }
}
static void set(sockaddr_storage& target, const char* text)
{
    InetAddress ip(text);
    memcpy(&target, &ip, sizeof(target));
}
static int join(VirtualTap& tap, uint64_t id, const char* ip, const char* router)
{
    NodeService::NetworkState n;
    n.tap = &tap;
    n.config = {};
    n.config.assignedAddressCount = 1;
    set(n.config.assignedAddresses[0], ip);
    n.config.routeCount = 5;
    set(n.config.routes[0].target, "0.0.0.0/0");
    set(n.config.routes[1].target, "::/0");
    set(n.config.routes[2].target, "203.0.0.0/16");
    set(n.config.routes[3].target, "203.0.113.0/24");
    set(n.config.routes[4].target, "10.0.0.0/8");
    for (unsigned int i = 0; i < n.config.routeCount; ++i) set(n.config.routes[i].via, router);
    zts_service->syncManagedStuff(n);
    assert(tap.routes4.size() == 3);
    int index = rubylight_zt_interface(id);
    assert(index > 0);
    int fd = zts_bsd_socket(ZTS_AF_INET, ZTS_SOCK_DGRAM, 0);
    assert(fd >= 0);
    assert(rubylight_zt_bind(fd, index) == 0);
    return fd;
}
int main()
{
    std::ifstream net("/proc/net/dev");
    std::string line;
    assert(getline(net, line) && getline(net, line) && getline(net, line));
    assert(line.find("lo:") != std::string::npos && !getline(net, line));
    assert(zts_init_allow_tcp_relay(0) == 0);
    assert(zts_node_start() == 0);
    while (!zts_node_get_id() || zts_node_get_id() > 0xffffffffffULL) zts_util_delay(10);
    {
        VirtualTap a("", MAC(0x020000000001ULL), 1500, 0, 1, observe, nullptr);
        VirtualTap b("", MAC(0x020000000002ULL), 1500, 0, 2, observe, nullptr);
        int fd1 = join(a, 1, "10.1.0.2/24", "10.1.0.1");
        int fd2 = join(b, 2, "10.2.0.2/24", "10.2.0.1");
        for (auto id : {1, 2}) {
            assert(rubylight_zt_prefix(id, inet_addr("203.0.113.7")) == 24);
            assert(rubylight_zt_prefix(id, inet_addr("203.0.114.7")) == 16);
            assert(rubylight_zt_prefix(id, inet_addr("192.0.2.1")) == 0);
            assert(rubylight_zt_prefix(id, inet_addr("10.2.0.7")) == 0);
            assert(rubylight_zt_prefix(id, inet_addr("10.1.0.7")) == 0);
        }
        zts_sockaddr_in addr = {};
        addr.sin_family = ZTS_AF_INET;
        addr.sin_port = htons(47998);
        addr.sin_addr.s_addr = inet_addr("203.0.113.7");
        // The same remote prefix is reachable through two different gateways.
        // Each socket must ARP on its own interface, never the default netif.
        for (auto fd : {fd1, fd2}) {
            assert(zts_bsd_sendto(fd, "probe", 5, 0, (zts_sockaddr*)&addr, sizeof(addr)) == 5);
            assert(zts_bsd_close(fd) == 0);
        }
        for (int i = 0; i < 100 && (!arps[1] || !arps[2]); ++i) zts_util_delay(10);
        assert(arps[1] && arps[2]);
    }
    assert(zts_node_stop() == 0);
    puts("PASS two bound interfaces, next hops, assigned subnets, longest match, no IPv4 or IPv6 default");
}
