/** Changing video output reselects the destination's profile even with automatic HDMI switching off. */
package com.limelight;

import android.app.Application;
import android.content.Intent;
import android.hardware.display.DisplayManager;
import android.view.Display;

import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.StreamLayers;
import com.limelight.preferences.StreamProfiles;
import com.limelight.preferences.StreamScreen;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplayManager;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class GameVideoOutputProfileTest {
    private Game launch(Intent intent) {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setIntent(new Intent(intent));
        game.app = new NvApp("Game", 7, false);
        String network = intent.getStringExtra(Game.EXTRA_STREAM_NETWORK);
        game.prefConfig = GameStreamUiSetup.streamPreferences(game, HostCapabilities.UNKNOWN,
                network == null ? null : StreamLayers.Network.valueOf(network));
        return game;
    }

    @Test public void changingOutputSelectsTheTvProfileThenTheHandheldProfileOnResume() {
        Game device = launch(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
        String handheld = StreamProfiles.create(device, "Handheld", new HostStreamProfile());
        String tv = StreamProfiles.create(device, "TV", new HostStreamProfile());
        StreamProfiles.keepForScreen(device, StreamScreen.builtInOf(device), handheld);
        int id = ShadowDisplayManager.addDisplay("w1920dp-h1080dp", 2);
        Display display = device.getSystemService(DisplayManager.class).getDisplay(id);
        Shadows.shadowOf(display).setName("Living room");
        StreamProfiles.keepForScreen(device, StreamScreen.forDisplay(device, display), tv);

        // Start on the handheld with both screens connected and no external display rule.
        device.videoOutput.changeOutputScreen(device.getIntent(), null);
        Game local = launch(device.getIntent());
        assertEquals(handheld, local.prefConfig.layers.profileId);
        local.videoOutput.changeOutputScreen(local.getIntent(), display);
        Game external = launch(local.getIntent());
        assertEquals(tv, external.prefConfig.layers.profileId);
        assertEquals(tv, external.getIntent().getStringExtra(Game.EXTRA_STREAM_PROFILE));

        Intent resume = new Intent(external.getIntent());
        external.videoOutput.changeOutputScreen(resume, null);
        assertFalse(resume.hasExtra(Game.EXTRA_STREAM_PROFILE));
        assertEquals(tv, launch(external.getIntent()).prefConfig.layers.profileId);
        Game returned = launch(resume);
        assertEquals(handheld, returned.prefConfig.layers.profileId);
        assertEquals(local.prefConfig.layers.network, returned.prefConfig.layers.network);
    }
}
