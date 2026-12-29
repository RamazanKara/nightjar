/** Wired display selection in the launcher and at stream start. */
package com.limelight.preferences;

import android.app.Application;
import android.hardware.display.DisplayManager;
import android.os.Looper;
import android.preference.PreferenceFragment;
import android.view.Display;

import com.limelight.R;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplayManager;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ExternalDisplayProfileTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final String local = StreamProfiles.create(app, "Local", new HostStreamProfile());
    private final String tv = StreamProfiles.create(app, "TV", HostStreamProfile.deserialize("v2;hdr=true"));

    @After public void reset() {
        ExternalDisplayProfile.clear();
        app.getSharedPreferences(StreamProfiles.PREFERENCES, 0).edit().clear().commit();
    }

    private int add(int type, int flags) {
        int id = ShadowDisplayManager.addDisplay("w1920dp-h1080dp", type);
        Display display = app.getSystemService(DisplayManager.class).getDisplay(id);
        Shadows.shadowOf(display).setFlags(flags);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        return id;
    }

    private StreamLayers.Result launch() {
        StreamLayers.Input in = new StreamLayers.Input();
        in.profiles = StreamProfiles.load(app);
        StreamNetwork.fill(app, in);
        return StreamLayers.resolve(in);
    }

    @Test public void alreadyConnectedIsOptInAndDeletingTheBindingRestoresLocal() {
        StreamProfiles.setActive(app, local);
        int display = add(2, Display.FLAG_PRESENTATION);
        assertEquals(local, launch().profileId);
        StreamProfiles.setExternal(app, tv);
        assertEquals(app.getSystemService(DisplayManager.class).getDisplay(display).toString(),
                display, ExternalDisplayProfile.connected(app));
        assertEquals(tv, launch().profileId);
        assertEquals(local, StreamProfiles.load(app).pinned(local).activeId);
        StreamProfiles.delete(app, tv);
        assertNull(StreamProfiles.load(app).externalId);
        assertFalse(app.getSharedPreferences(StreamProfiles.PREFERENCES, 0).contains(StreamProfiles.EXTERNAL));
        assertEquals(local, launch().profileId);
    }

    @Test public void privateWirelessVirtualAndNonPresentationDisplaysDoNotSwitch() {
        StreamProfiles.setExternal(app, tv);
        add(2, Display.FLAG_PRESENTATION | Display.FLAG_PRIVATE);
        add(3, Display.FLAG_PRESENTATION);
        add(5, Display.FLAG_PRESENTATION);
        add(2, 0);
        assertNull(launch().profileId);
    }

    @Test public void disablingExternalRestoresExistingNetworkAndScreenRules() {
        StreamProfiles.setActive(app, local);
        StreamProfiles.setAuto(app, true);
        StreamProfiles.setRule(app, StreamLayers.Network.WIFI, local);
        StreamProfiles.setExternal(app, tv);
        add(2, Display.FLAG_PRESENTATION);
        StreamLayers.Input in = new StreamLayers.Input();
        in.network = StreamLayers.Network.WIFI;
        in.screen = StreamScreen.external("Monitor");
        StreamProfiles.keepForScreen(app, in.screen, local);
        in.profiles = StreamProfiles.load(app);
        assertEquals(tv, StreamLayers.resolve(in).profileId);
        StreamProfiles.setActive(app, null);
        in.profiles = StreamProfiles.load(app);
        assertNull(StreamLayers.resolve(in).profileId);
        StreamProfiles.setExternal(app, null);
        in.profiles = StreamProfiles.load(app);
        assertEquals(local, StreamLayers.resolve(in).profileId);
        assertEquals(StreamLayers.Reason.SCREEN, StreamLayers.resolve(in).reason);
        in.screen = null;
        assertEquals(StreamLayers.Reason.NETWORK, StreamLayers.resolve(in).reason);
    }

    @Test public void visiblePageTracksHotplugAndManualPickSurvivesResumeOnlyUntilUnplug() {
        StreamProfiles.setActive(app, local);
        StreamProfiles.setExternal(app, tv);
        String other = StreamProfiles.create(app, "Other", new HostStreamProfile());
        try (var controller = Robolectric.buildActivity(StreamProfilesActivity.class).setup()) {
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            PreferenceFragment fragment = (PreferenceFragment) controller.get().getFragmentManager()
                    .findFragmentById(R.id.page_content);
            assertEquals("Local", fragment.findPreference("in_use").getSummary());
            int display = add(2, Display.FLAG_PRESENTATION);
            assertEquals("TV", fragment.findPreference("in_use").getSummary());
            StreamLayers.Result running = launch();
            assertEquals(Boolean.TRUE, running.values.hdr);
            StreamProfiles.setActive(app, other);
            controller.pause().resume();
            assertEquals("Other", fragment.findPreference("in_use").getSummary());
            assertEquals(other, launch().profileId);
            StreamProfiles.setActive(app, null);
            assertNull(launch().profileId);
            ShadowDisplayManager.removeDisplay(display);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals("Local", fragment.findPreference("in_use").getSummary());
            assertEquals(local, launch().profileId);
            assertEquals(tv, running.profileId);
            add(2, Display.FLAG_PRESENTATION);
            assertEquals(tv, launch().profileId);
        }
    }
}
