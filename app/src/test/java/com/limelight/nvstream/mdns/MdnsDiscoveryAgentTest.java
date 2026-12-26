package com.limelight.nvstream.mdns;

import org.junit.Test;

import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

public class MdnsDiscoveryAgentTest {
    @Test
    public void blockingHostProbeDoesNotLockTheDiscoveredComputerSet() throws Exception {
        CountDownLatch probing = new CountDownLatch(1);
        CountDownLatch finish = new CountDownLatch(1);
        MdnsDiscoveryAgent agent = new MdnsDiscoveryAgent(new MdnsDiscoveryListener() {
            public boolean notifyComputerAdded(MdnsComputer computer) {
                probing.countDown();
                try { finish.await(); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                return true;
            }
            public void notifyDiscoveryFailure(Exception e) { throw new AssertionError(e); }
        }) {
            public void startDiscovery(int interval) { }
            public void stopDiscovery() { }
        };
        Inet4Address address = (Inet4Address) InetAddress.getByName("127.0.0.1");
        ExecutorService workers = Executors.newFixedThreadPool(2);
        try {
            Future<?> probe = workers.submit(() -> agent.reportNewComputer("PC", 47989,
                    new Inet4Address[] {address}, new Inet6Address[0]));
            assertTrue(probing.await(2, TimeUnit.SECONDS));
            assertEquals(1, workers.submit(agent::getComputerSet).get(2, TimeUnit.SECONDS).size());
            finish.countDown();
            probe.get(2, TimeUnit.SECONDS);
        } finally {
            finish.countDown();
            workers.shutdownNow();
        }
    }

    @Test
    public void aHostThatMovesBackToAnEarlierAddressIsProbedThere() throws Exception {
        List<String> probes = new ArrayList<>();
        MdnsDiscoveryAgent agent = new MdnsDiscoveryAgent(new MdnsDiscoveryListener() {
            public boolean notifyComputerAdded(MdnsComputer computer) {
                probes.add(computer.getName() + " " + computer.getLocalAddress().getHostAddress());
                return true;
            }
            public void notifyDiscoveryFailure(Exception e) { throw new AssertionError(e); }
        }) {
            public void startDiscovery(int interval) { resetDiscovery(); }
            public void stopDiscovery() { resetDiscovery(); }
        };
        String[][] sessions = {
                {"PC", "192.0.2.10"}, // answers at A
                {"PC", "192.0.2.20"}, // moves to B; the probe there points polling at B
                {"PC", "192.0.2.10"}, // back at A, which polling no longer tries
                {"PC", "192.0.2.10"}, // answered at A again, no new probe
        };
        for (String[] session : sessions) {
            agent.startDiscovery(1000);
            announce(agent, session[0], session[1]);
            announce(agent, "Other", "192.0.2.30");
            agent.stopDiscovery();
        }
        assertEquals(Arrays.asList("PC 192.0.2.10", "Other 192.0.2.30", "PC 192.0.2.20", "PC 192.0.2.10"), probes);
    }

    private static void announce(MdnsDiscoveryAgent agent, String name, String address) throws Exception {
        agent.reportNewComputer(name, 47989, new Inet4Address[] {(Inet4Address) InetAddress.getByName(address)},
                new Inet6Address[0]);
    }

    private static class WakingPc implements MdnsDiscoveryListener {
        final List<Runnable> retries = new ArrayList<>();
        final List<String> probes = new ArrayList<>();
        boolean ready;

        @Override public boolean notifyComputerAdded(MdnsComputer computer) {
            probes.add(computer.getName());
            return ready;
        }

        @Override public void notifyDiscoveryFailure(Exception e) { throw new AssertionError(e); }

        MdnsDiscoveryAgent agent() {
            return new MdnsDiscoveryAgent(this) {
                public void startDiscovery(int interval) { resetDiscovery(); }
                public void stopDiscovery() { resetDiscovery(); }
                @Override void retryLater(Runnable probe) { retries.add(probe); }
            };
        }
    }

    @Test
    public void anAnnouncementBeforeServerInfoIsReadyGetsOneRecheck() throws Exception {
        WakingPc pc = new WakingPc();
        try (MdnsDiscoveryAgent agent = pc.agent()) {
            agent.startDiscovery(1000);
            announce(agent, "PC", "127.0.0.2");
            announce(agent, "PC", "127.0.0.2");
            assertEquals(1, pc.probes.size());
            assertEquals(1, pc.retries.size());
            pc.ready = true;
            pc.retries.remove(0).run();
            agent.stopDiscovery();
            agent.startDiscovery(1000);
            announce(agent, "PC", "127.0.0.2");
            assertEquals("The retry's answer is remembered", 2, pc.probes.size());

            pc.ready = false;
            announce(agent, "Offline", "127.0.0.3");
            pc.retries.remove(0).run();
            assertEquals(Arrays.asList("PC", "PC", "Offline", "Offline"), pc.probes);
            assertTrue("No repeated probes of an unreachable PC", pc.retries.isEmpty());
        }
    }

    @Test
    public void aLaterAnnouncementCanRecoverAfterBothAttemptsFail() throws Exception {
        WakingPc pc = new WakingPc();
        try (MdnsDiscoveryAgent agent = pc.agent()) {
            agent.startDiscovery(1000);
            pc.ready = true;
            announce(agent, "PC", "127.0.0.1");
            pc.ready = false;
            announce(agent, "PC", "127.0.0.2");
            for (int i = 0; i < 10; i++) announce(agent, "PC", "127.0.0.2");
            assertEquals(1, pc.retries.size());
            pc.retries.remove(0).run();
            assertEquals(3, pc.probes.size());
            assertTrue(pc.retries.isEmpty());

            pc.ready = true;
            announce(agent, "PC", "127.0.0.1");
            assertEquals("The working interface is still remembered", 3, pc.probes.size());
            announce(agent, "PC", "127.0.0.2");
            announce(agent, "PC", "127.0.0.2");
            assertEquals("A later update can reach the new lease without a goodbye", 4, pc.probes.size());
            assertTrue(pc.retries.isEmpty());
        }
    }

    @Test
    public void aDeferredProbeCannotOutliveItsAnnouncement() throws Exception {
        WakingPc pc = new WakingPc();
        try (MdnsDiscoveryAgent agent = pc.agent()) {
            agent.startDiscovery(1000);
            announce(agent, "PC", "127.0.0.2");
            announce(agent, "Other", "127.0.0.3");
            agent.serviceLost("PC", agent.getDiscoveryGeneration());
            announce(agent, "PC", "127.0.0.2");
            pc.retries.get(0).run();
            pc.retries.get(1).run();
            assertEquals(Arrays.asList("PC", "Other", "PC", "Other"), pc.probes);

            agent.stopDiscovery();
            agent.startDiscovery(1000);
            announce(agent, "PC", "127.0.0.2");
            pc.retries.get(2).run();
            agent.forgetAnsweredComputers();
            pc.retries.get(3).run();
            assertEquals("Stale timers cannot add a PC back", 5, pc.probes.size());
            pc.ready = true;
            announce(agent, "PC", "127.0.0.2");
            assertEquals("A fresh announcement can bring it back", 6, pc.probes.size());
        }
    }

    @Test
    public void unspecifiedAndMulticastAddressesAreNotGlobalHosts() throws Exception {
        assertNull(MdnsDiscoveryAgent.getBestIpv6Address(new Inet6Address[] {
                (Inet6Address) InetAddress.getByName("::"), (Inet6Address) InetAddress.getByName("ff02::1")}));
    }

}
