/**
 * Thin Android mDNS discovery base delegating generation tracking, candidate/answered
 * deduplication, and IPv6 SLAAC/filter ranking to {@link NightjarDiscoveryJni}.
 */
package com.limelight.nvstream.mdns;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.HandleReaper;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarDiscoveryJni;

import java.io.IOException;
import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.Socket;
import java.net.UnknownHostException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;

public abstract class MdnsDiscoveryAgent implements AutoCloseable {
    private static final int DISCOVERY_SETTLE_MS = 3000;
    protected MdnsDiscoveryListener listener;

    private final long handle = NightjarDiscoveryJni.mdnsCreate();
    private final HandleReaper.Token handleToken =
            HandleReaper.register(this, handle, NightjarDiscoveryJni::mdnsDestroy);
    private final ConcurrentHashMap<String, InetAddress> addrCache = new ConcurrentHashMap<>();
    // Identity distinguishes a new announcement at the same address after a goodbye.
    private final Set<MdnsComputer> probing = Collections.newSetFromMap(new IdentityHashMap<>());
    private ScheduledExecutorService retries;

    public MdnsDiscoveryAgent(MdnsDiscoveryListener listener) {
        this.listener = listener;
    }

    @Override
    public void close() {
        synchronized (probing) {
            cancelProbes();
            handleToken.close();
        }
    }

    public abstract void startDiscovery(final int discoveryIntervalMs);

    public abstract void stopDiscovery();

    protected final long resetDiscovery() {
        synchronized (probing) {
            cancelProbes();
            return NightjarDiscoveryJni.mdnsReset(handle);
        }
    }

    private void cancelProbes() {
        probing.clear();
        if (retries != null) {
            retries.shutdownNow();
            retries = null;
        }
    }

    protected final long getDiscoveryGeneration() {
        return NightjarDiscoveryJni.mdnsGeneration(handle);
    }

    protected void reportNewComputer(String name, int port, Inet4Address[] v4Addrs, Inet6Address[] v6Addrs) {
        reportNewComputer(name, port, v4Addrs, v6Addrs, getDiscoveryGeneration());
    }

    protected void reportNewComputer(String name, int port, Inet4Address[] v4Addrs, Inet6Address[] v6Addrs,
                                     long generation) {
        LimeLog.info("mDNS: " + name + " has " + v4Addrs.length + " IPv4 addresses");
        LimeLog.info("mDNS: " + name + " has " + v6Addrs.length + " IPv6 addresses");

        for (Inet4Address v4 : v4Addrs) {
            if (v4 != null) addrCache.put(v4.getHostAddress(), v4);
        }
        for (Inet6Address v6 : v6Addrs) {
            if (v6 != null) addrCache.put(v6.getHostAddress(), v6);
        }

        Inet6Address v6GlobalAddr = getBestIpv6Address(v6Addrs);

        for (Inet4Address v4Addr : v4Addrs) {
            if (!addComputer(new MdnsComputer(name, v4Addr, v6GlobalAddr, port), generation, true)) {
                return;
            }
        }
        if (v4Addrs.length == 0) {
            Inet6Address v6LocalAddr = getLocalAddress(v6Addrs);

            if (v6LocalAddr != null || v6GlobalAddr != null) {
                addComputer(new MdnsComputer(name, v6LocalAddr, v6GlobalAddr, port), generation, true);
            }
        }
    }

    private boolean addComputer(MdnsComputer computer, long generation, boolean announced) {
        synchronized (probing) {
            int decision = NightjarDiscoveryJni.mdnsBeginCandidate(handle, computer.getName(),
                    computer.getPort(), keyOf(computer.getLocalAddress()), keyOf(computer.getIpv6Address()), generation);
            if (decision != 2) return decision != 0;
            probing.add(computer);
        }
        probe(computer, generation, announced);
        return true;
    }

    private void probe(MdnsComputer computer, long generation, boolean mayRetry) {
        // The probe can block on the network, so it runs without any Rust or Java lock held.
        boolean answered = listener.notifyComputerAdded(computer);
        synchronized (probing) {
            if (!probing.contains(computer)) return;
            if (answered || !mayRetry) {
                probing.remove(computer);
                NightjarDiscoveryJni.mdnsFinishCandidate(handle, computer.getName(), computer.getPort(),
                        keyOf(computer.getLocalAddress()), keyOf(computer.getIpv6Address()), generation, answered);
            } else {
                // A waking PC can announce its new lease before /serverinfo starts.
                // NSD may never send another update. Recheck that announcement once.
                retryLater(() -> {
                    synchronized (probing) {
                        if (!probing.contains(computer)) return;
                    }
                    probe(computer, generation, false);
                });
            }
        }
    }

    void retryLater(Runnable probe) {
        if (retries == null) {
            retries = Executors.newSingleThreadScheduledExecutor(task -> new Thread(task, "mDNS recheck"));
        }
        retries.schedule(probe, DISCOVERY_SETTLE_MS, TimeUnit.MILLISECONDS);
    }

    protected final void serviceLost(String name, long generation) {
        synchronized (probing) {
            if (generation != getDiscoveryGeneration()) return;
            probing.removeIf(computer -> computer.getName().equals(name));
            NightjarDiscoveryJni.mdnsServiceLost(handle, name, generation);
        }
    }

    // A deleted PC must be able to return the next time discovery finds it.
    public void forgetAnsweredComputers() {
        synchronized (probing) {
            cancelProbes();
            NightjarDiscoveryJni.mdnsForgetAnswered(handle);
        }
    }

    public List<MdnsComputer> getComputerSet() {
        Json.Arr arr = Json.parseArray(NightjarDiscoveryJni.mdnsComputers(handle));
        List<MdnsComputer> out = new ArrayList<>(arr.length());
        for (int i = 0; i < arr.length(); i++) {
            Json.Obj item = arr.getObject(i);
            String name = item.getString("name");
            int port = item.getInt("port");
            InetAddress local = resolveCached(item.isNull("local") ? null : item.optString("local", null));
            InetAddress v6Raw = resolveCached(item.isNull("v6") ? null : item.optString("v6", null));
            Inet6Address v6 = v6Raw instanceof Inet6Address ? (Inet6Address) v6Raw : null;
            out.add(new MdnsComputer(name, local, v6, port));
        }
        return out;
    }

    private static String keyOf(InetAddress addr) {
        return addr == null ? null : addr.getHostAddress();
    }

    private InetAddress resolveCached(String hostAddr) {
        if (hostAddr == null || hostAddr.isEmpty()) {
            return null;
        }
        InetAddress cached = addrCache.get(hostAddr);
        if (cached != null) {
            return cached;
        }
        try {
            return InetAddress.getByName(hostAddr);
        } catch (UnknownHostException e) {
            return null;
        }
    }

    private static String encodeAddrs(Inet6Address[] addresses) {
        Json.Arr arr = Json.arr();
        for (Inet6Address addr : addresses) {
            arr.add(addr == null ? "" : addr.getHostAddress());
        }
        return arr.toString();
    }

    protected static Inet6Address getLocalAddress(Inet6Address[] addresses) {
        if (addresses == null || addresses.length == 0) {
            return null;
        }
        int[] selected = NightjarDiscoveryJni.mdnsSelectIpv6(encodeAddrs(addresses));
        if (selected == null || selected.length < 2) {
            return null;
        }
        int idx = selected[1];
        return idx >= 0 && idx < addresses.length ? addresses[idx] : null;
    }

    protected static Inet6Address getBestIpv6Address(Inet6Address[] addresses) {
        if (addresses == null || addresses.length == 0) {
            return null;
        }
        int[] selected = NightjarDiscoveryJni.mdnsSelectIpv6(encodeAddrs(addresses));
        if (selected == null || selected.length < 1) {
            return null;
        }
        int idx = selected[0];
        return idx >= 0 && idx < addresses.length ? addresses[idx] : null;
    }

    // ---- Unicast fallback -------------------------------------------------
    // Multicast-blocked networks (AP isolation, some guest/VPN setups) lose
    // mDNS entirely, so a new PC never appears. When a discovery session found
    // nothing in its settle window, sweep our own IPv4 subnets once, unicast:
    // /24-or-smaller only (never a wider net), batches of 32 short TCP connects
    // to the serverinfo port, first answer per subnet wins, and the answer is
    // checked once by the same /serverinfo listener, so only a real host
    // becomes a computer. Skip the sweep when mDNS found any computers.
    private static final int FALLBACK_PORT = 47989;
    private static final int FALLBACK_CONNECT_MS = 400;
    private static final int FALLBACK_BATCH = 32;

    protected final void armUnicastFallback(final long generation) {
        Thread probe = new Thread(() -> {
            try {
                Thread.sleep(DISCOVERY_SETTLE_MS);
            } catch (InterruptedException e) {
                return;
            }
            if (generation != getDiscoveryGeneration() || !getComputerSet().isEmpty()) {
                return;
            }
            LimeLog.info("mDNS: nothing found by multicast; probing this network unicast");
            probeLocalSubnets(generation);
        }, "mdns-unicast-probe");
        probe.setDaemon(true);
        probe.start();
    }

    private void probeLocalSubnets(long generation) {
        ExecutorService executor = Executors.newFixedThreadPool(FALLBACK_BATCH);
        try {
            for (Subnet subnet : localSubnets()) {
                List<Inet4Address> candidates = subnet.hosts();
                for (int from = 0; from < candidates.size(); from += FALLBACK_BATCH) {
                    if (generation != getDiscoveryGeneration() || !getComputerSet().isEmpty()) {
                        return;
                    }
                    List<Inet4Address> batch = candidates.subList(from,
                            Math.min(candidates.size(), from + FALLBACK_BATCH));
                    List<Future<Boolean>> futures = new ArrayList<>(batch.size());
                    for (Inet4Address candidate : batch) {
                        futures.add(executor.submit(() -> probeReachable(candidate)));
                    }
                    Inet4Address hit = null;
                    for (int i = 0; i < batch.size(); i++) {
                        try {
                            if (futures.get(i).get()) {
                                hit = batch.get(i);
                                break;
                            }
                        } catch (Exception e) {
                            // One dead probe costs nothing; keep looking.
                        }
                    }
                    if (hit != null) {
                        LimeLog.info("mDNS: unicast probe heard " + hit.getHostAddress());
                        addComputer(new MdnsComputer(hit.getHostAddress(), hit, null, FALLBACK_PORT), generation, false);
                        break; // first success per subnet
                    }
                }
            }
        } finally {
            executor.shutdownNow();
        }
    }

    private static boolean probeReachable(InetAddress address) {
        try (Socket socket = new Socket()) {
            socket.connect(new InetSocketAddress(address, FALLBACK_PORT), FALLBACK_CONNECT_MS);
            return true;
        } catch (IOException e) {
            return false;
        }
    }

    private static final class Subnet {
        private final Inet4Address local;
        private final int prefixLength;

        Subnet(Inet4Address local, int prefixLength) {
            this.local = local;
            this.prefixLength = prefixLength;
        }

        List<Inet4Address> hosts() {
            long mask = prefixLength == 0 ? 0L : (0xFFFF_FFFFL << (32 - prefixLength)) & 0xFFFF_FFFFL;
            long network = (ipToLong(local) & mask);
            long broadcast = network | (~mask & 0xFFFF_FFFFL);
            List<Inet4Address> hosts = new ArrayList<>();
            for (long ip = network + 1; ip < broadcast; ip++) {
                Inet4Address address = longToInet4(ip);
                if (!address.equals(local)) {
                    hosts.add(address);
                }
            }
            return hosts;
        }
    }

    private static long ipToLong(Inet4Address address) {
        byte[] bytes = address.getAddress();
        return ((bytes[0] & 0xFFL) << 24) | ((bytes[1] & 0xFFL) << 16)
                | ((bytes[2] & 0xFFL) << 8) | (bytes[3] & 0xFFL);
    }

    private static Inet4Address longToInet4(long ip) {
        try {
            byte[] bytes = {(byte) (ip >> 24), (byte) (ip >> 16), (byte) (ip >> 8), (byte) ip};
            return (Inet4Address) InetAddress.getByAddress(bytes);
        } catch (UnknownHostException e) {
            throw new IllegalStateException(e);
        }
    }

    /** Whether this device has a network a PC could be on, its own hotspot included. */
    public static boolean hasLocalNetwork() {
        return !localSubnets().isEmpty();
    }

    private static List<Subnet> localSubnets() {
        List<Subnet> subnets = new ArrayList<>();
        Set<Long> seen = new HashSet<>();
        try {
            Enumeration<NetworkInterface> interfaces = NetworkInterface.getNetworkInterfaces();
            if (interfaces == null) {
                return subnets;
            }
            while (interfaces.hasMoreElements()) {
                NetworkInterface iface = interfaces.nextElement();
                try {
                    // Up, multicast-capable, non-loopback, non-point-to-point:
                    // tunnels and PPP links announce no LAN to sweep.
                    if (!iface.isUp() || iface.isLoopback() || iface.isPointToPoint()
                            || !iface.supportsMulticast()) {
                        continue;
                    }
                    for (InterfaceAddress entry : iface.getInterfaceAddresses()) {
                        InetAddress address = entry.getAddress();
                        int prefix = entry.getNetworkPrefixLength();
                        if (!(address instanceof Inet4Address) || prefix < 24 || prefix > 30
                                || address.isLoopbackAddress() || address.isAnyLocalAddress()
                                || address.isLinkLocalAddress()) {
                            continue;
                        }
                        long mask = (0xFFFF_FFFFL << (32 - prefix)) & 0xFFFF_FFFFL;
                        long network = ipToLong((Inet4Address) address) & mask;
                        if (seen.add(network << 8 | prefix)) {
                            subnets.add(new Subnet((Inet4Address) address, prefix));
                        }
                    }
                } catch (Exception ignored) {
                    // Skip an unreadable interface; keep inspecting the rest.
                }
            }
        } catch (Exception ignored) {
            // No interface list available: no probe.
        }
        return subnets;
    }
}
