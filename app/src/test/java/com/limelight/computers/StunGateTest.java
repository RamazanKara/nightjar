package com.limelight.computers;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowConnectivityManager;
import org.robolectric.shadows.ShadowNetwork;
import org.robolectric.shadows.ShadowNetworkCapabilities;
import org.robolectric.shadows.ShadowNetworkInfo;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Verifies Android's VPN-bypass STUN network selector skips VPN and cellular transports while
 * selecting a non-VPN local network for {@link StunClient} socket binding.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class StunGateTest {
    private static NetworkCapabilities capsWithTransport(int transport) {
        NetworkCapabilities caps = ShadowNetworkCapabilities.newInstance();
        Shadows.shadowOf(caps).addTransportType(transport);
        return caps;
    }

    @Test
    public void stunNetworkSkipsVpnAndCellularAndPicksLanNetwork() {
        ConnectivityManager connMgr = (ConnectivityManager) RuntimeEnvironment.getApplication()
                .getSystemService(Context.CONNECTIVITY_SERVICE);
        ShadowConnectivityManager shadow = Shadows.shadowOf(connMgr);
        shadow.clearAllNetworks();

        NetworkInfo info = ShadowNetworkInfo.newInstance(
                NetworkInfo.DetailedState.CONNECTED, ConnectivityManager.TYPE_WIFI, 0, true, NetworkInfo.State.CONNECTED);
        Network vpn = ShadowNetwork.newInstance(10);
        Network cell = ShadowNetwork.newInstance(11);
        shadow.addNetwork(vpn, info);
        shadow.setNetworkCapabilities(vpn, capsWithTransport(NetworkCapabilities.TRANSPORT_VPN));
        shadow.addNetwork(cell, info);
        shadow.setNetworkCapabilities(cell, capsWithTransport(NetworkCapabilities.TRANSPORT_CELLULAR));

        assertNull(ComputerManagerService.stunNetwork(connMgr));

        Network wifi = ShadowNetwork.newInstance(12);
        shadow.addNetwork(wifi, info);
        shadow.setNetworkCapabilities(wifi, capsWithTransport(NetworkCapabilities.TRANSPORT_WIFI));

        assertEquals(wifi, ComputerManagerService.stunNetwork(connMgr));
    }

    @Test
    public void hasActiveVpnDetectsFullAndSplitTunnelVpnAndHonorsExclusion() {
        ConnectivityManager connMgr = (ConnectivityManager) RuntimeEnvironment.getApplication()
                .getSystemService(Context.CONNECTIVITY_SERVICE);
        ShadowConnectivityManager shadow = Shadows.shadowOf(connMgr);
        shadow.clearAllNetworks();

        NetworkInfo info = ShadowNetworkInfo.newInstance(
                NetworkInfo.DetailedState.CONNECTED, ConnectivityManager.TYPE_WIFI, 0, true, NetworkInfo.State.CONNECTED);
        Network wifi = ShadowNetwork.newInstance(20);
        shadow.addNetwork(wifi, info);
        shadow.setNetworkCapabilities(wifi, capsWithTransport(NetworkCapabilities.TRANSPORT_WIFI));
        shadow.setActiveNetworkInfo(info);

        assertFalse(ComputerManagerService.hasActiveVpn(connMgr, null));

        // Split-tunnel WireGuard: VPN network is active alongside Wi-Fi (even when Wi-Fi is default).
        Network wg = ShadowNetwork.newInstance(21);
        shadow.addNetwork(wg, info);
        shadow.setNetworkCapabilities(wg, capsWithTransport(NetworkCapabilities.TRANSPORT_VPN));

        assertTrue(ComputerManagerService.hasActiveVpn(connMgr, null));
        assertFalse(ComputerManagerService.hasActiveVpn(connMgr, wg));
    }

    @Test
    public void activeVpnNetworkSetTracksMultipleVpnsAndInitialSeed() {
        ConnectivityManager connMgr = (ConnectivityManager) RuntimeEnvironment.getApplication()
                .getSystemService(Context.CONNECTIVITY_SERVICE);
        ShadowConnectivityManager shadow = Shadows.shadowOf(connMgr);
        shadow.clearAllNetworks();

        NetworkInfo info = ShadowNetworkInfo.newInstance(
                NetworkInfo.DetailedState.CONNECTED, ConnectivityManager.TYPE_WIFI, 0, true, NetworkInfo.State.CONNECTED);
        Network wg1 = ShadowNetwork.newInstance(30);
        Network wg2 = ShadowNetwork.newInstance(31);
        shadow.addNetwork(wg1, info);
        shadow.setNetworkCapabilities(wg1, capsWithTransport(NetworkCapabilities.TRANSPORT_VPN));

        ComputerManagerService service = new ComputerManagerService();
        service.seedActiveVpnNetworks(connMgr);
        assertTrue("initial seed must detect pre-existing VPN", service.isVpnActive());

        service.onVpnNetworkAvailable(wg2);
        assertTrue(service.isVpnActive());

        // Losing one of two active VPN networks keeps vpnActive true.
        service.onVpnNetworkLost(connMgr, wg1);
        assertTrue(service.isVpnActive());

        // Losing the remaining VPN network clears vpnActive once ConnectivityManager agrees.
        shadow.clearAllNetworks();
        service.onVpnNetworkLost(connMgr, wg2);
        assertFalse(service.isVpnActive());
    }
}
