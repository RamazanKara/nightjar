package com.limelight.computers;

import android.app.Application;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;

import org.robolectric.Shadows;
import org.robolectric.shadows.ShadowNetworkCapabilities;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.File;

import static org.junit.Assert.*;

/** Where a PC's streams settled, from one stream to the next (nightjar#513). */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class HostSoundMemoryTest {
    private final Context context = RuntimeEnvironment.getApplication();

    @After
    public void tearDown() throws Exception {
        HostSoundMemory.awaitWritten();
        HostMetaStores.resetForTests();
    }

    private HostSoundMemory stream(String pc) {
        return new HostSoundMemory(context, pc, 40);
    }

    private static void minute(HostSoundMemory stream, int levelMs, boolean longPauses) {
        for (int s = 0; s < 60; s++) stream.second(levelMs, longPauses && s % 10 == 0);
    }

    @Test
    public void theNextStreamStartsWhereTheLastOneSettled() throws Exception {
        HostSoundMemory first = stream("pc");
        assertEquals(0, first.levelMs("speaker"));
        minute(first, 74, true);
        first.close();
        HostSoundMemory.awaitWritten();
        HostMetaStores.closeForTests(context);

        HostSoundMemory next = stream("pc");
        assertEquals("another output", 0, next.levelMs("bluetooth-a2dp"));
        assertEquals(74, next.levelMs("speaker"));
        assertEquals("another PC", 0, stream("other").levelMs("speaker"));

        // The network is fine today.
        minute(next, 14, false);
        next.close();
        HostSoundMemory.awaitWritten();
        assertEquals(0, stream("pc").levelMs("speaker"));
    }

    @Test
    public void aChangeOfRouteCannotTeachTheOpeningNetwork() throws Exception {
        ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
        NetworkCapabilities wifi = ShadowNetworkCapabilities.newInstance();
        Shadows.shadowOf(wifi).addTransportType(NetworkCapabilities.TRANSPORT_WIFI);
        Shadows.shadowOf(manager).setNetworkCapabilities(manager.getActiveNetwork(), wifi);
        HostSoundMemory first = stream("pc");
        first.levelMs("speaker");
        NetworkCapabilities mobile = ShadowNetworkCapabilities.newInstance();
        Shadows.shadowOf(mobile).addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR);
        Shadows.shadowOf(manager).setNetworkCapabilities(manager.getActiveNetwork(), mobile);
        minute(first, 74, true);
        first.close();
        HostSoundMemory.awaitWritten();
        Shadows.shadowOf(manager).setNetworkCapabilities(manager.getActiveNetwork(), wifi);
        HostSoundMemory next = stream("pc");
        assertEquals(0, next.levelMs("speaker"));
        next.close();
    }

    @Test
    public void aFineNetworkWritesNothing() throws Exception {
        File meta = new File(context.getFilesDir(), "host_meta.json");
        long before = meta.lastModified();
        HostSoundMemory stream = stream("pc");
        stream.levelMs("speaker");
        for (int m = 0; m < 5; m++) minute(stream, 14, false);
        stream.close();
        HostSoundMemory.awaitWritten();
        assertEquals(before, meta.lastModified());
        // Without a PC or an output that is known there is nothing to keep it under.
        HostSoundMemory unknown = stream(null);
        assertEquals(0, unknown.levelMs("speaker"));
        minute(unknown, 74, true);
        unknown.close();
        HostSoundMemory nowhere = stream("pc");
        assertEquals(0, nowhere.levelMs(""));
        minute(nowhere, 74, true);
        nowhere.close();
        HostSoundMemory.awaitWritten();
        assertEquals(before, meta.lastModified());
    }
}
