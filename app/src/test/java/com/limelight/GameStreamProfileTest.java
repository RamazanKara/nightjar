/** A stream owns its profile across HDMI transitions, including in the second-screen process. */
package com.limelight;

import android.app.Application;
import android.content.Intent;
import android.hardware.display.DisplayManager;
import android.view.Display;

import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StartBitrate;
import com.limelight.preferences.StreamLayers;
import com.limelight.preferences.StreamProfiles;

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
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class GameStreamProfileTest {
    private final Application app = RuntimeEnvironment.getApplication();

    private Game start(String active) {
        app.getSharedPreferences("StreamProfiles", 0).edit().clear()
                .putString("order", "1,2").putString("name.1", "Local").putString("name.2", "TV")
                .putString("values.1", "v2;bitrate=10000").putString("values.2", "v2;bitrate=30000")
                .putString("active", active).putString("rule.external", "2").commit();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
        game.app = new NvApp("Game", 7, false);
        game.prefConfig = GameStreamUiSetup.streamPreferences(game, HostCapabilities.UNKNOWN, null);
        return game;
    }

    private int plug() {
        int id = ShadowDisplayManager.addDisplay("w1920dp-h1080dp", 2);
        Shadows.shadowOf(app.getSystemService(DisplayManager.class).getDisplay(id)).setFlags(Display.FLAG_PRESENTATION);
        return id;
    }

    private PreferenceConfiguration restart(Game game, Game original) {
        game.setIntent(new Intent(original.getIntent()));
        game.app = original.app;
        StreamLayers.Network network = StreamLayers.Network.valueOf(game.getIntent().getStringExtra(Game.EXTRA_STREAM_NETWORK));
        return GameStreamUiSetup.streamPreferences(game, HostCapabilities.UNKNOWN, network);
    }

    @Test public void plugDoesNotRedirectReconnectOrKeptBitrate() {
        Game game = start("1");
        plug();
        assertEquals("2", StreamProfiles.load(app).activeId);
        assertEquals("1", restart(Robolectric.buildActivity(Game.class).get(), game).layers.profileId);
        PreferenceConfiguration next = game.adaptation.nextStart();
        assertEquals("1", next.layers.profileId);
        StartBitrate.keep(game, next, "pc", game.app, 22000);
        assertEquals(22000, game.adaptation.nextStart().bitrate);
        assertEquals(30000, PreferenceConfiguration.readPreferences(game, "pc").bitrate);
    }

    @Test public void unplugKeepsExternalAndAnExplicitMainChoiceSurvivesAPlug() {
        int display = plug();
        Game game = start("1");
        assertEquals("2", game.prefConfig.layers.profileId);
        ShadowDisplayManager.removeDisplay(display);
        assertEquals("2", restart(Robolectric.buildActivity(Game.class).get(), game).layers.profileId);
        assertEquals("2", game.adaptation.nextStart().layers.profileId);
        Game main = start(null);
        assertEquals("", main.getIntent().getStringExtra(Game.EXTRA_STREAM_PROFILE));
        plug();
        assertNull(restart(Robolectric.buildActivity(Game.class).get(), main).layers.profileId);
        assertNull(main.adaptation.nextStart().layers.profileId);
    }

    @Test public void secondScreenCopiesManualChoiceEvenWhenItsProcessHasNoOverride() {
        plug();
        Game game = start(null);
        StreamProfiles.setActive(app, "1");
        game.prefConfig = GameStreamUiSetup.streamPreferences(game, HostCapabilities.UNKNOWN, null);
        assertEquals("1", game.prefConfig.layers.profileId);
        // Model the other process, where the primary process's manual pick is not in memory.
        StreamProfiles.setActive(app, "2");
        assertEquals("2", StreamProfiles.load(app).activeId);
        assertEquals("1", restart(Robolectric.buildActivity(GameSecondary.class).get(), game).layers.profileId);
    }
}
