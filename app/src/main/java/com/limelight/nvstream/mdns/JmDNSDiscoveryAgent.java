package com.limelight.nvstream.mdns;

import android.content.Context;
import android.net.wifi.WifiManager;

import java.io.IOException;
import java.io.UnsupportedEncodingException;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;

import javax.jmdns.JmmDNS;
import javax.jmdns.NetworkTopologyDiscovery;
import javax.jmdns.ServiceEvent;
import javax.jmdns.ServiceInfo;
import javax.jmdns.ServiceListener;
import javax.jmdns.impl.NetworkTopologyDiscoveryImpl;

import com.limelight.LimeLog;

public class JmDNSDiscoveryAgent extends MdnsDiscoveryAgent {
    private static final String SERVICE_TYPE = "_nvstream._tcp.local.";
    static final int MAX_PENDING_RETRIES = 4;
    private WifiManager.MulticastLock multicastLock;
    private Thread discoveryThread;
    private DiscoverySession discoverySession;

    private final class DiscoverySession implements ServiceListener {
        final long generation;
        final HashSet<String> pendingResolution = new HashSet<>();
        final HashMap<String, Integer> pendingRetries = new HashMap<>();

        DiscoverySession(long generation) {
            this.generation = generation;
        }

        @Override public void serviceAdded(ServiceEvent event) {
            handleAddedService(event, this);
        }

        @Override public void serviceRemoved(ServiceEvent event) {
            String name = event.getInfo().getName();
            synchronized (pendingResolution) {
                pendingResolution.remove(name);
                pendingRetries.remove(name);
            }
            LimeLog.info("mDNS: Machine disappeared: " + name);
        }

        @Override public void serviceResolved(ServiceEvent event) {
            // We handle this synchronously.
        }
    }
    
    // The resolver factory's instance member has a static lifetime which
    // means our ref count and listener must be static also.
    private static int resolverRefCount = 0;
    private static HashSet<ServiceListener> listeners = new HashSet<>();
    private static ServiceListener nvstreamListener = new ServiceListener() {
        @Override
        public void serviceAdded(ServiceEvent event) {
            HashSet<ServiceListener> localListeners;
            
            // Copy the listener set into a new set so we can invoke
            // the callbacks without holding the listeners monitor the
            // whole time.
            synchronized (listeners) {
                localListeners = new HashSet<ServiceListener>(listeners);
            }
            
            for (ServiceListener listener : localListeners) {
                listener.serviceAdded(event);
            }
        }

        @Override
        public void serviceRemoved(ServiceEvent event) {
            HashSet<ServiceListener> localListeners;
            
            // Copy the listener set into a new set so we can invoke
            // the callbacks without holding the listeners monitor the
            // whole time.
            synchronized (listeners) {
                localListeners = new HashSet<ServiceListener>(listeners);
            }
            
            for (ServiceListener listener : localListeners) {
                listener.serviceRemoved(event);
            }
        }

        @Override
        public void serviceResolved(ServiceEvent event) {
            HashSet<ServiceListener> localListeners;
            
            // Copy the listener set into a new set so we can invoke
            // the callbacks without holding the listeners monitor the
            // whole time.
            synchronized (listeners) {
                localListeners = new HashSet<ServiceListener>(listeners);
            }
            
            for (ServiceListener listener : localListeners) {
                listener.serviceResolved(event);
            }
        }
    };

    public static class MyNetworkTopologyDiscovery extends NetworkTopologyDiscoveryImpl {
        static boolean shouldUseInterface(boolean up, boolean supportsMulticast,
                                          boolean pointToPoint, boolean loopback) {
            return up && supportsMulticast && !pointToPoint && !loopback;
        }

        @Override
        public boolean useInetAddress(NetworkInterface networkInterface, InetAddress interfaceAddress) {
            // Skip down, loopback, non-multicast, and point-to-point (e.g. tun0/WireGuard)
            // interfaces so mDNS never binds or sends traffic over VPN tunnels (Nightjar #299).
            try {
                if (networkInterface == null) {
                    return false;
                }
                return shouldUseInterface(
                        networkInterface.isUp(),
                        networkInterface.supportsMulticast(),
                        networkInterface.isPointToPoint(),
                        networkInterface.isLoopback());
            } catch (Exception exception) {
                return false;
            }
        }
    }

    static {
        // Override jmDNS's default topology discovery class with ours
        NetworkTopologyDiscovery.Factory.setClassDelegate(new NetworkTopologyDiscovery.Factory.ClassDelegate() {
            @Override
            public NetworkTopologyDiscovery newNetworkTopologyDiscovery() {
                return new MyNetworkTopologyDiscovery();
            }
        });
    }

    private static JmmDNS referenceResolver() {
        synchronized (JmDNSDiscoveryAgent.class) {
            JmmDNS instance = JmmDNS.Factory.getInstance();
            if (++resolverRefCount == 1) {
                // This will cause the listener to be invoked for known hosts immediately.
                // JmDNS only supports one listener per service, so we have to do this here
                // with a static listener.
                instance.addServiceListener(SERVICE_TYPE, nvstreamListener);
            }
            return instance;
        }
    }

    private static void dereferenceResolver() {
        synchronized (JmDNSDiscoveryAgent.class) {
            if (--resolverRefCount == 0) {
                try {
                    JmmDNS.Factory.close();
                } catch (IOException e) {}
            }
        }
    }

    public JmDNSDiscoveryAgent(Context context, MdnsDiscoveryListener listener) {
        super(listener);

        // Create the multicast lock required to receive mDNS traffic
        WifiManager wifiMgr = (WifiManager) context.getSystemService(Context.WIFI_SERVICE);
        if (wifiMgr != null) {
            multicastLock = wifiMgr.createMulticastLock("Limelight mDNS");
            multicastLock.setReferenceCounted(false);
        }
    }

    private void handleResolvedServiceInfo(ServiceInfo info, DiscoverySession session) {
        synchronized (session.pendingResolution) {
            session.pendingResolution.remove(info.getName());
            session.pendingRetries.remove(info.getName());
        }

        try {
            handleServiceInfo(info, session.generation);
        } catch (UnsupportedEncodingException e) {
            // Invalid DNS response
            LimeLog.info("mDNS: Invalid response for machine: "+info.getName());
            return;
        }
    }

    private void handleServiceInfo(ServiceInfo info, long generation) throws UnsupportedEncodingException {
        reportNewComputer(info.getName(), info.getPort(), info.getInet4Addresses(), info.getInet6Addresses(), generation);
    }
    
    public synchronized void startDiscovery(final int discoveryIntervalMs) {
        // Kill any existing discovery before starting a new one
        stopDiscovery();
        final DiscoverySession session = new DiscoverySession(resetDiscovery());
        discoverySession = session;

        // Acquire the multicast lock to start receiving mDNS traffic
        if (multicastLock != null) {
            try {
                multicastLock.acquire();
            } catch (SecurityException e) {
                listener.notifyDiscoveryFailure(e);
            }
        }
        
        // Add our listener to the set
        synchronized (listeners) {
            listeners.add(session);
        }
        
        discoveryThread = new Thread() {
            @Override
            public void run() {
                // This may result in listener callbacks so we must register
                // our listener first.
                JmmDNS resolver = referenceResolver();
                
                try {
                    while (!Thread.interrupted()) {
                        // Start an mDNS request
                        resolver.requestServiceInfo(SERVICE_TYPE, null, discoveryIntervalMs);
                        
                        // Run service resolution again for pending machines
                        ArrayList<String> pendingNames;
                        synchronized (session.pendingResolution) {
                            pendingNames = new ArrayList<String>(session.pendingResolution);
                        }
                        for (String name : pendingNames) {
                            LimeLog.info("mDNS: Retrying service resolution for machine: "+name);
                            ServiceInfo[] infos = resolver.getServiceInfos(SERVICE_TYPE, name, 500);
                            if (infos != null && infos.length != 0) {
                                LimeLog.info("mDNS: Resolved (retry) with "+infos.length+" service entries");
                                for (ServiceInfo svcinfo : infos) {
                                    handleResolvedServiceInfo(svcinfo, session);
                                }
                            } else {
                                synchronized (session.pendingResolution) {
                                    if (session.pendingResolution.contains(name)) {
                                        Integer prev = session.pendingRetries.get(name);
                                        int next = (prev == null ? 0 : prev) + 1;
                                        if (next >= MAX_PENDING_RETRIES) {
                                            session.pendingResolution.remove(name);
                                            session.pendingRetries.remove(name);
                                        } else {
                                            session.pendingRetries.put(name, next);
                                        }
                                    }
                                }
                            }
                        }
                        
                        // Wait for the next polling interval
                        try {
                            Thread.sleep(discoveryIntervalMs);
                        } catch (InterruptedException e) {
                            break;
                        }
                    }
                }
                finally {
                    // Dereference the resolver
                    dereferenceResolver();
                }
            }
        };
        discoveryThread.setName("mDNS Discovery Thread");
        discoveryThread.start();

        // If multicast hears nothing, fall back to a bounded unicast sweep.
        armUnicastFallback(session.generation);
    }
    
    public synchronized void stopDiscovery() {
        resetDiscovery();
        // Release the multicast lock to stop receiving mDNS traffic
        if (multicastLock != null && multicastLock.isHeld()) {
            multicastLock.release();
        }

        // Remove our listener from the set
        synchronized (listeners) {
            listeners.remove(discoverySession);
        }
        discoverySession = null;
        
        // If there's already a running thread, interrupt it
        if (discoveryThread != null) {
            discoveryThread.interrupt();
            discoveryThread = null;
        }
    }

    private void handleAddedService(ServiceEvent event, DiscoverySession session) {
        if (session.generation != getDiscoveryGeneration()) return;
        LimeLog.info("mDNS: Machine appeared: "+event.getInfo().getName());

        ServiceInfo info = event.getDNS().getServiceInfo(SERVICE_TYPE, event.getInfo().getName(), 500);
        if (info == null) {
            // This machine is pending resolution
            synchronized (session.pendingResolution) {
                session.pendingResolution.add(event.getInfo().getName());
                session.pendingRetries.remove(event.getInfo().getName());
            }
            return;
        }
        
        LimeLog.info("mDNS: Resolved (blocking)");
        handleResolvedServiceInfo(info, session);
    }
}
