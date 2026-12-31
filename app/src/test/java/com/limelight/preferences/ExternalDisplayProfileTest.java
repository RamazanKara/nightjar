/** Wired display selection in the launcher and at stream start. */
package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.hardware.display.DeviceProductInfo;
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
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.annotation.RealObject;
import org.robolectric.shadows.ShadowDisplay;
import org.robolectric.shadows.ShadowDisplayManager;

import java.util.HashMap;
import java.util.Map;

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
        ProductDisplay.sinks.clear();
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
            android.preference.Preference focused = fragment.findPreference("in_use");
            assertEquals("TV", focused.getSummary());
            ((DisplayManager.DisplayListener) fragment).onDisplayChanged(display);
            assertSame(focused, fragment.findPreference("in_use"));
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

    @Implements(Display.class)
    public static class ProductDisplay extends ShadowDisplay {
        static final Map<Integer, Integer> sinks = new HashMap<>();
        @RealObject private Display display;

        @Implementation(minSdk = 31) protected DeviceProductInfo getDeviceProductInfo() {
            Integer type = sinks.get(display.getDisplayId());
            return type == null ? null : new DeviceProductInfo("Monitor", "ABC", "123", 2024, type);
        }
    }

    private Context onDisplay(int id) {
        return new ContextWrapper(app) {
            @Override public Display getDisplay() {
                return app.getSystemService(DisplayManager.class).getDisplay(id);
            }
        };
    }

    @Test @Config(sdk = {31, 36}, shadows = {ProductDisplay.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class})
    public void publicSinkDataWorksForPresentationsAndDesktopMode() {
        StreamProfiles.setActive(app, local);
        StreamProfiles.setExternal(app, tv);
        ProductDisplay.sinks.put(Display.DEFAULT_DISPLAY, DeviceProductInfo.CONNECTION_TO_SINK_DIRECT);
        ProductDisplay.sinks.put(add(2, Display.FLAG_PRIVATE | Display.FLAG_PRESENTATION),
                DeviceProductInfo.CONNECTION_TO_SINK_DIRECT);
        ProductDisplay.sinks.put(add(1, Display.FLAG_PRESENTATION), DeviceProductInfo.CONNECTION_TO_SINK_BUILT_IN);
        add(3, Display.FLAG_PRESENTATION);
        add(5, Display.FLAG_PRESENTATION);
        assertEquals(local, launch().profileId);
        int desktop = add(2, 0);
        ProductDisplay.sinks.put(desktop, DeviceProductInfo.CONNECTION_TO_SINK_DIRECT);
        assertEquals(Display.INVALID_DISPLAY, ExternalDisplayProfile.connected(app));
        assertEquals(desktop, ExternalDisplayProfile.connected(onDisplay(desktop)));
        int dock = add(2, Display.FLAG_PRESENTATION);
        ProductDisplay.sinks.put(dock, DeviceProductInfo.CONNECTION_TO_SINK_TRANSITIVE);
        assertEquals(dock, ExternalDisplayProfile.connected(app));
        StreamLayers.Result result = launch();
        assertEquals(tv, result.profileId);
        assertEquals(StreamLayers.Reason.EXTERNAL, result.reason);
        assertTrue(StreamLayersText.profile(app, result).contains(app.getString(R.string.profiles_external)));
        ShadowDisplayManager.removeDisplay(dock);
        assertEquals(local, launch().profileId);
    }

    /** A handheld's lower screen: Android gives it a TV's flag, and a name and maker as a monitor has (nightjar#539). */
    @Test @Config(sdk = {31, 33}, shadows = {ProductDisplay.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class})
    public void theDevicesOwnSecondPanelIsNoTv() {
        StreamProfiles.setActive(app, local);
        StreamProfiles.setExternal(app, tv);
        ProductDisplay.sinks.put(add(1, Display.FLAG_PRESENTATION), DeviceProductInfo.CONNECTION_TO_SINK_UNKNOWN);
        assertEquals(Display.INVALID_DISPLAY, ExternalDisplayProfile.connected(app));
        assertEquals(local, launch().profileId);
        assertEquals(StreamScreen.BUILT_IN, StreamScreen.of(app).id);
        // A TV beside it still counts, one a vendor calls internal too: HDMI's own address says it is connected.
        int dock = add(2, Display.FLAG_PRESENTATION);
        Shadows.shadowOf(app.getSystemService(DisplayManager.class).getDisplay(dock)).setName("TV");
        ProductDisplay.sinks.put(dock, DeviceProductInfo.CONNECTION_TO_SINK_DIRECT);
        assertEquals(dock, ExternalDisplayProfile.connected(app));
        assertEquals("external:TV", StreamScreen.of(app).id);
        ShadowDisplayManager.removeDisplay(dock);
        int called = add(1, Display.FLAG_PRESENTATION);
        ProductDisplay.sinks.put(called, DeviceProductInfo.CONNECTION_TO_SINK_DIRECT);
        assertEquals(called, ExternalDisplayProfile.connected(app));
        assertFalse(StreamScreen.ownPanel(app.getSystemService(DisplayManager.class).getDisplay(called)));
    }

    @Test @Config(sdk = 30)
    public void androidElevenRequiresAWiredNameAndAcceptsTheCurrentDesktop() {
        StreamProfiles.setExternal(app, tv);
        DisplayManager manager = app.getSystemService(DisplayManager.class);
        Shadows.shadowOf(manager.getDisplay(add(3, Display.FLAG_PRESENTATION))).setName("Wireless HDMI");
        Shadows.shadowOf(manager.getDisplay(add(5, Display.FLAG_PRESENTATION))).setName("Virtual HDMI");
        Shadows.shadowOf(manager.getDisplay(add(2, Display.FLAG_PRESENTATION | Display.FLAG_PRIVATE))).setName("HDMI");
        int desktop = add(2, 0);
        Shadows.shadowOf(manager.getDisplay(desktop)).setName("Samsung DeX");
        assertNull(launch().profileId);
        assertEquals(desktop, ExternalDisplayProfile.connected(onDisplay(desktop)));
        int dock = add(2, Display.FLAG_PRESENTATION);
        Shadows.shadowOf(manager.getDisplay(dock)).setName("USB-C DisplayPort");
        assertEquals(tv, launch().profileId);
        ShadowDisplayManager.removeDisplay(dock);
        assertNull(launch().profileId);
    }

    @Test public void televisionDevicesHideTheExternalRule() {
        for (String feature : new String[]{android.content.pm.PackageManager.FEATURE_LEANBACK, "amazon.hardware.fire_tv"}) {
            Shadows.shadowOf(app.getPackageManager()).setSystemFeature(feature, true);
            try (var controller = Robolectric.buildActivity(StreamProfilesActivity.class).setup()) {
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                PreferenceFragment fragment = (PreferenceFragment) controller.get().getFragmentManager()
                        .findFragmentById(R.id.page_content);
                assertNull(fragment.findPreference("external"));
                assertNotNull(fragment.findPreference("in_use"));
            } finally {
                Shadows.shadowOf(app.getPackageManager()).setSystemFeature(feature, false);
            }
        }
    }
}
