package com.limelight;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;

import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.shadows.ShadowConnectivityManager;
import org.robolectric.shadows.ShadowNetwork;
import org.robolectric.shadows.ShadowNetworkCapabilities;
import org.robolectric.shadows.ShadowNetworkInfo;

import java.util.function.BooleanSupplier;

/** The networks the device under test is on, for a page that says which one is missing. */
public final class TestNetwork {
    private static final BooleanSupplier OWN = FirstRunWords.ownNetwork;

    private TestNetwork() {
    }

    /** Exactly these, one for each of {@code NetworkCapabilities.TRANSPORT_*}; the computer the test runs on has no say. */
    public static void only(int... transports) {
        FirstRunWords.ownNetwork = () -> false;
        ConnectivityManager manager = (ConnectivityManager)
                RuntimeEnvironment.getApplication().getSystemService(Context.CONNECTIVITY_SERVICE);
        ShadowConnectivityManager connectivity = Shadows.shadowOf(manager);
        for (Network network : manager.getAllNetworks()) {
            for (ConnectivityManager.NetworkCallback told : connectivity.getNetworkCallbacks()) told.onLost(network);
        }
        connectivity.clearAllNetworks();
        NetworkInfo connected = ShadowNetworkInfo.newInstance(
                NetworkInfo.DetailedState.CONNECTED, ConnectivityManager.TYPE_WIFI, 0, true, NetworkInfo.State.CONNECTED);
        for (int i = 0; i < transports.length; i++) {
            Network network = ShadowNetwork.newInstance(40 + i);
            NetworkCapabilities has = ShadowNetworkCapabilities.newInstance();
            Shadows.shadowOf(has).addTransportType(transports[i]);
            connectivity.addNetwork(network, connected);
            connectivity.setNetworkCapabilities(network, has);
            for (ConnectivityManager.NetworkCallback told : connectivity.getNetworkCallbacks()) told.onCapabilitiesChanged(network, has);
        }
    }

    /** As it was: a hotspot is looked for on the computer the test runs on. */
    public static void reset() {
        FirstRunWords.ownNetwork = OWN;
    }
}
