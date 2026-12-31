package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;

import com.limelight.binding.video.CrashAccounting;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.DirectoryStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.List;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class DualScreenTest {
    @Test
    public void theSecondScreenIsTheFirstUsableDisplayBesideTheMainOne() {
        assertEquals(2, DualScreen.pickSecondDisplayId(new int[] {0, 1, 2}, new boolean[] {true, false, true}, 0));
        assertEquals(1, DualScreen.pickSecondDisplayId(new int[] {0, 1, 2}, new boolean[] {true, true, true}, 0));
    }

    @Test
    public void aDeviceWithOneScreenHasNoSecondScreen() {
        assertEquals(-1, DualScreen.pickSecondDisplayId(new int[] {0}, new boolean[] {true}, 0));
        assertEquals(-1, DualScreen.pickSecondDisplayId(new int[] {0, 3}, new boolean[] {true, false}, 0));
        assertEquals(-1, DualScreen.pickSecondDisplayId(new int[0], new boolean[0], 0));
    }

    @Test
    public void anAttachedDisplayNeverTakesTheSecondStream() {
        int presentation = android.view.Display.FLAG_PRESENTATION;
        int priv = android.view.Display.FLAG_PRIVATE;
        // Without built-in data, the flag rules alone decide.
        assertFalse(DualScreen.usableSecondDisplay(presentation, true, false, false));
        assertFalse(DualScreen.usableSecondDisplay(priv, true, false, false));
        assertFalse(DualScreen.usableSecondDisplay(0, false, false, false));
        assertTrue(DualScreen.usableSecondDisplay(0, true, false, false));
        // The device's own panel qualifies even where Android lists it as a presentation display too (nightjar#539).
        assertTrue(DualScreen.usableSecondDisplay(presentation, true, false, true));
        assertFalse(DualScreen.usableSecondDisplay(presentation | priv, true, false, true));
        assertFalse(DualScreen.usableSecondDisplay(presentation, false, false, true));
        // With built-in data, only built-ins qualify, presentation or not.
        assertFalse(DualScreen.usableSecondDisplay(0, true, true, false));
        assertTrue(DualScreen.usableSecondDisplay(0, true, true, true));
        assertTrue(DualScreen.usableSecondDisplay(presentation, true, true, true));
        assertFalse(DualScreen.usableSecondDisplay(presentation, true, true, false));
    }

    private static int attach(int type, int flags) {
        int id = org.robolectric.shadows.ShadowDisplayManager.addDisplay("w1240dp-h1080dp", type);
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getSystemService(android.hardware.display.DisplayManager.class)
                .getDisplay(id)).setFlags(flags);
        return id;
    }

    /** A handheld's lower screen carries the flag of a TV; Android's type for it tells them apart (nightjar#539). */
    @Test
    @Config(sdk = {28, 33, 36})
    public void aPanelOfTheDeviceIsTheSecondScreenAndNothingAttachedEverIs() {
        int presentation = android.view.Display.FLAG_PRESENTATION;
        Context app = RuntimeEnvironment.getApplication();
        // HDMI, Miracast, overlay and virtual, as Display.TYPE_* count them.
        for (int type = 2; type <= 5; type++) attach(type, presentation);
        attach(0, presentation);
        assertNull(DualScreen.secondDisplay(app, 0));
        int lower = attach(1, presentation);
        assertEquals(lower, DualScreen.secondDisplay(app, 0).getDisplayId());
    }

    @Test
    public void aStreamNotOnTheDefaultDisplayLeavesThatOneAsTheOther() {
        assertEquals(0, DualScreen.pickSecondDisplayId(new int[] {0, 1}, new boolean[] {true, true}, 1));
    }

    @Test
    public void theSecondScreenTakesAFixedSizeOrItsOwn() {
        PreferenceConfiguration config = new PreferenceConfiguration();
        assertTrue(config.useResolution("1280x720"));
        assertEquals(1280, config.width);
        assertEquals(720, config.height);
        assertFalse(config.resolutionFollowsScreen);
        assertFalse(config.useResolution(PreferenceConfiguration.SECOND_SCREEN_NATIVE));
        assertFalse(config.useResolution("0x720"));
        assertFalse(config.useResolution(null));
        // Digits alone are no size: a zero or a giant side keeps the screen's own size.
        assertFalse(config.useResolution("00x720"));
        assertFalse(config.useResolution("1280x00"));
        assertFalse(config.useResolution("32x32"));
        assertFalse(config.useResolution("99999x1080"));
        assertEquals(1280, config.width);
        assertEquals(720, config.height);
        assertTrue(config.useResolution("3840x2160"));
        assertEquals(2160, config.height);
    }

    @Test
    public void aSecondFollowsOnlyTheEndOfItsOwnFirst() {
        Intent second = new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true)
                .putExtra(DualScreen.EXTRA_FIRST_STREAM, "a");
        assertTrue(DualScreen.followsEnd(second, new Intent(DualScreen.ACTION_END)
                .putExtra(DualScreen.EXTRA_FIRST_STREAM, "a")));
        // A first that reconnected or switched games started this second again; its old end is not this one's.
        assertFalse(DualScreen.followsEnd(second, new Intent(DualScreen.ACTION_END)
                .putExtra(DualScreen.EXTRA_FIRST_STREAM, "b")));
        assertFalse(DualScreen.followsEnd(second, new Intent(DualScreen.ACTION_END)));
        assertFalse(DualScreen.followsEnd(new Intent().putExtra(DualScreen.EXTRA_FIRST_STREAM, "a"),
                new Intent(DualScreen.ACTION_END).putExtra(DualScreen.EXTRA_FIRST_STREAM, "a")));
    }

    @Test
    public void aFirstThatGoesWithoutFinishingStillEndsItsSecond() {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.dualScreenStarted = true;
        game.dualScreenFirst = "a";
        assertFalse(game.isFinishing());
        DualScreen.end(game);
        List<Intent> sent = Shadows.shadowOf(RuntimeEnvironment.getApplication()).getBroadcastIntents();
        assertEquals(1, sent.size());
        assertEquals(DualScreen.ACTION_END, sent.get(0).getAction());
        assertEquals("a", sent.get(0).getStringExtra(DualScreen.EXTRA_FIRST_STREAM));
    }

    /** The second starts in a process of its own while the first's marker says that it is streaming. */
    @Test
    public void theFirstStreamIsNoCrashToTheSecond() {
        SharedPreferences first = DualScreen.crashRecord(Robolectric.buildActivity(Game.class).get());
        SharedPreferences second = DualScreen.crashRecord(Robolectric.buildActivity(Game.class,
                new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true)).get());
        CrashAccounting.markStreamActive(first, "pc", 100);
        assertFalse(CrashAccounting.promoteUncleanStreamExit(second, 200));
        assertEquals("its decoder keeps every feature", 0, second.getInt("CrashCount", 0));
        CrashAccounting.markStreamActive(second, "pc", 200);
        CrashAccounting.clearStreamActive(second);
        assertTrue("a crash of the first still counts", CrashAccounting.promoteUncleanStreamExit(first, 300));

        CrashAccounting.markStreamActive(second, "pc", 200);
        assertTrue("and so does one of the second", CrashAccounting.promoteUncleanStreamExit(second, 400));
    }

    /** Home and a side that starts look at a record while the other side streams from its own process. */
    @Test
    public void aRunningSplitSideIsNoCrashToTheOtherSideOrToHome() {
        SharedPreferences first = DualScreen.crashRecord(Robolectric.buildActivity(Game.class,
                new Intent().putExtra(SplitScreen.EXTRA_SIDE, 0)).get());
        SharedPreferences second = DualScreen.crashRecord(Robolectric.buildActivity(Game.class,
                new Intent().putExtra(SplitScreen.EXTRA_SIDE, 1)).get());
        SharedPreferences home = RuntimeEnvironment.getApplication().getSharedPreferences("DecoderTombstone", 0);
        CrashAccounting.markStreamActive(first, "pc", 100);
        assertFalse(CrashAccounting.promoteUncleanStreamExit(second, 200));
        assertFalse(CrashAccounting.promoteUncleanStreamExit(home, 300));
        assertEquals("its decoder keeps every feature", 0, second.getInt("CrashCount", 0));
        assertTrue("a crash of the side itself still counts", CrashAccounting.promoteUncleanStreamExit(first, 400));
    }

    @Test
    public void theSecondEndsNothingWhenItGoes() {
        Game game = Robolectric.buildActivity(Game.class,
                new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true)).get();
        game.dualScreenStarted = true;
        DualScreen.end(game);
        assertTrue(Shadows.shadowOf(RuntimeEnvironment.getApplication()).getBroadcastIntents().isEmpty());
    }

    /** The magnifier is open on the screen it was opened on, also after that screen's stream reconnected. */
    @Test
    public void theSecondScreenTakesNeitherTheFirstOnesMagnifierNorItsLeaveToStartTheGame() {
        Application app = RuntimeEnvironment.getApplication();
        String uuid = "dual-host";
        com.limelight.computers.HostCapabilityCache.save(app, uuid,
                com.limelight.nvstream.http.TestHosts.fixture("rubylight-30-serverinfo.xml"));
        int displayId = org.robolectric.shadows.ShadowDisplayManager.addDisplay("w1920dp-h1080dp");
        Intent intent = new Intent(app, Game.class).putExtra(Game.EXTRA_PC_UUID, uuid)
                .putExtra(Game.EXTRA_APP_ID, 73).putExtra(Game.EXTRA_MAGNIFIER_OPEN, true)
                .putExtra(GameRecovery.EXTRA_RECOVERY_RELAUNCH, true);
        try {
            Game game = Robolectric.buildActivity(Game.class, intent).get();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.dualScreen = true;
            ReflectionHelpers.setField(game, "prefConfig", prefs);
            ReflectionHelpers.setField(game, "app", new com.limelight.nvstream.http.NvApp("Game", 73, false));
            // Android gives an app its own permission, Robolectric does not.
            Shadows.shadowOf(app).grantPermissions(game.getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION");

            game.stageComplete("launch");
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

            Intent second = Shadows.shadowOf(game).getNextStartedActivity();
            assertNotNull("the second stream starts", second);
            assertTrue(DualScreen.isSecond(second));
            assertFalse(second.hasExtra(Game.EXTRA_MAGNIFIER_OPEN));
            assertFalse(second.hasExtra(GameRecovery.EXTRA_RECOVERY_RELAUNCH));
            assertTrue("the first keeps its own", game.getIntent().hasExtra(Game.EXTRA_MAGNIFIER_OPEN));
            assertTrue(game.getIntent().hasExtra(GameRecovery.EXTRA_RECOVERY_RELAUNCH));
        } finally {
            org.robolectric.shadows.ShadowDisplayManager.removeDisplay(displayId);
        }
    }

    @Test
    public void leavingAsTheLaunchCompletesStartsNoSecondStream() {
        Application app = RuntimeEnvironment.getApplication();
        String uuid = "dual-host";
        com.limelight.computers.HostCapabilityCache.save(app, uuid,
                com.limelight.nvstream.http.TestHosts.fixture("rubylight-30-serverinfo.xml"));
        int displayId = org.robolectric.shadows.ShadowDisplayManager.addDisplay("w1920dp-h1080dp");
        Intent intent = new Intent(app, Game.class).putExtra(Game.EXTRA_PC_UUID, uuid)
                .putExtra(Game.EXTRA_APP_ID, 73);
        try {
            Game game = Robolectric.buildActivity(Game.class, intent).get();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.dualScreen = true;
            ReflectionHelpers.setField(game, "prefConfig", prefs);
            ReflectionHelpers.setField(game, "app", new com.limelight.nvstream.http.NvApp("Game", 73, false));

            // The user backs out just as the host accepts the launch.
            game.finish();
            game.stageComplete("launch");
            Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

            // DualScreen.start sets both before launch() declines a finishing activity, so the test
            // fails without the guard in Game.stageComplete, not just without the launch guard.
            assertNull("no second-screen link is kept", game.dualScreenLink);
            assertFalse("no second stream was started", game.dualScreenStarted);
            assertNull("a stream that is ending starts no second one",
                    Shadows.shadowOf(game).getNextStartedActivity());
        } finally {
            org.robolectric.shadows.ShadowDisplayManager.removeDisplay(displayId);
        }
    }

    @Test
    public void theSecondProcessEndsOnlyAfterItsStreamStopped() {
        assertEquals(GameSecondary.ProcessEnd.STAY, GameSecondary.processEnd(1, false, 60_000));
        assertEquals(GameSecondary.ProcessEnd.WAIT, GameSecondary.processEnd(0, false, 1000));
        assertEquals(GameSecondary.ProcessEnd.END, GameSecondary.processEnd(0, false, GameSecondary.PROCESS_LINGER_MS));
        // The stop still tells the host the stream is over; the process waits for it.
        assertEquals(GameSecondary.ProcessEnd.WAIT, GameSecondary.processEnd(0, true, GameSecondary.PROCESS_LINGER_MS));
        assertEquals(GameSecondary.ProcessEnd.END, GameSecondary.processEnd(0, true, GameConnection.STOP_REPORT_MS));
    }

    /** A stream menu change on the first screen is never undone by the second screen's old copy of the settings. */
    @Test
    public void theSecondScreenSavesNoSettings() {
        SharedPreferences prefs = RuntimeEnvironment.getApplication().getSharedPreferences("dual", Context.MODE_PRIVATE);
        Intent second = new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true);
        assertFalse(DualScreen.saveSettings(prefs, second, editor -> editor.putBoolean("overlay", true)));
        assertFalse(prefs.contains("overlay"));
        assertTrue(DualScreen.saveSettings(prefs, new Intent(), editor -> editor.putBoolean("overlay", true)));
        assertTrue(prefs.getBoolean("overlay", false));
    }

    /** Every settings write of the stream's parts goes through {@link DualScreen#saveSettings}. */
    @Test
    public void theStreamWritesSettingsOnlyThroughTheGuard() throws IOException {
        Path sources = Paths.get("src/main/java/com/limelight");
        // Check the call itself so a receiver such as store() cannot escape the guard.
        Pattern edit = Pattern.compile("\\.\\s*edit\\s*\\(\\s*\\)");
        Pattern crashRecord = Pattern.compile("\\btombstonePrefs\\s*$");
        int files = 0;
        try (DirectoryStream<Path> stream = Files.newDirectoryStream(sources, "Game*.java")) {
            for (Path file : stream) {
                files++;
                String text = new String(Files.readAllBytes(file), StandardCharsets.UTF_8);
                Matcher m = edit.matcher(text);
                while (m.find()) {
                    // The crash counter is the process's own bookkeeping, not a setting.
                    assertTrue(file + " writes settings past DualScreen.saveSettings at " + m.start(),
                            crashRecord.matcher(text).region(0, m.start()).find());
                }
            }
        }
        assertTrue(files > 5);
    }

    /** No other app can end a stream or change its touch mode: the link takes broadcasts from this app only. */
    @Test
    public void theLinkTakesBroadcastsFromThisAppOnly() {
        Game game = Robolectric.buildActivity(Game.class).get();
        // Declared by androidx core in the merged manifest and held by this app; Robolectric grants nothing itself.
        String permission = game.getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION";
        Shadows.shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(permission);
        DualScreen.link(game);
        boolean found = false;
        for (org.robolectric.shadows.ShadowApplication.Wrapper wrapper
                : Shadows.shadowOf(RuntimeEnvironment.getApplication()).getRegisteredReceivers()) {
            if (wrapper.broadcastReceiver == game.dualScreenLink) {
                found = true;
                // Below Android 13 ContextCompat guards it with a permission only this app holds.
                assertEquals(permission, wrapper.broadcastPermission);
            }
        }
        assertTrue(found);
    }

    /** The second screen trusts its intent (and asks for no PIN) because only this app can start it. */
    @Test
    public void onlyThisAppCanStartTheSecondScreen() throws PackageManager.NameNotFoundException {
        Application app = RuntimeEnvironment.getApplication();
        ActivityInfo info = app.getPackageManager().getActivityInfo(new ComponentName(app, GameSecondary.class), 0);
        assertFalse(info.exported);
    }

    @Test
    public void onlyAnIntentMarkedAsTheSecondStreamIsOne() {
        assertFalse(DualScreen.isSecond(null));
        assertFalse(DualScreen.isSecond(new Intent()));
        assertTrue(DualScreen.isSecond(new Intent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, true)));
    }
}
