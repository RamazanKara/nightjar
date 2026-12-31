package com.limelight;

import android.app.Application;
import android.view.View;
import android.widget.TextView;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMenuHint;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameStreamMenuHintTest {
    private static Game streamingGame(boolean disableWarnings) {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(R.layout.activity_game);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.disableWarnings = disableWarnings;
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        NvApp app = new NvApp("Game", 73, false);
        ReflectionHelpers.setField(game, "app", app);
        ReflectionHelpers.setField(game, "foreground", true);
        ReflectionHelpers.setField(game, "connected", true);
        ReflectionHelpers.setField(game, "performanceOverlayView", game.findViewById(R.id.performanceOverlay));
        ReflectionHelpers.setField(game, "performanceOverlayScroll", game.findViewById(R.id.performanceOverlayScroll));
        ReflectionHelpers.setField(game, "streamMenuHint", game.findViewById(R.id.streamMenuHint));
        NvConnection connection = new NvConnection(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984,
                "test", new StreamConfiguration.Builder().setApp(app).build(), null, null) {
            @Override public void stop() {}
        };
        ReflectionHelpers.setField(connection, "hostDetails", TestHosts.details("rubylight-serverinfo.xml"));
        ReflectionHelpers.setField(game, "conn", connection);
        return game;
    }

    private static Game streamingGame() {
        return streamingGame(false);
    }

    private static TextView hint(Game game) {
        return game.findViewById(R.id.streamMenuHint);
    }

    private static void show(Game game) {
        ReflectionHelpers.callInstanceMethod(game.overlays, "showStreamMenuHint");
    }

    /** Hiding warnings, as the default does, hides no way out of the first game. It is said there once, and never again. */
    @Test
    public void withDefaultSettingsOnlyTheFirstGameSaysIt() {
        Game game = streamingGame(new PreferenceConfiguration().disableWarnings);
        assertTrue(game.prefConfig.disableWarnings);
        show(game);
        assertEquals(View.VISIBLE, hint(game).getVisibility());
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMenuHint.SHOW_MS + 1));
        assertEquals(View.GONE, hint(game).getVisibility());
        Game next = streamingGame(true);
        show(next);
        assertEquals(View.GONE, hint(next).getVisibility());
    }

    /** The first full-screen game is also where Android puts its own words over the picture, until they are tapped away. */
    @Test
    public void whatStandsOverTheGameDoesNotUseUpTheLine() {
        Game game = streamingGame(true);
        game.lifecycle.onWindowFocusChanged(false);
        show(game);
        assertEquals("nobody could read it", View.GONE, hint(game).getVisibility());
        game.lifecycle.onWindowFocusChanged(true);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofSeconds(2));
        assertEquals(View.VISIBLE, hint(game).getVisibility());
        game.lifecycle.onWindowFocusChanged(false);
        assertEquals("covered again", View.GONE, hint(game).getVisibility());
        assertTrue("it was not there long enough", StreamMenuHint.due(game));
    }

    @Test
    public void itNamesTheWayInTheHandAlone() {
        Game game = streamingGame(true);
        game.prefConfig.sendControllers = true;
        game.setPhysicalControllerConnected(true);
        com.limelight.ui.InputSource.remember(com.limelight.ui.InputSource.NONE);
        show(game);
        assertFalse("started with a finger", hint(game).getText().toString().contains("controller"));
        ReflectionHelpers.callInstanceMethod(game.overlays, "dismissStreamMenuHint",
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        com.limelight.ui.InputSource.remember(com.limelight.ui.InputSource.PAD);
        show(game);
        String text = hint(game).getText().toString();
        assertTrue(text, text.startsWith("For the menu or to leave, press ") && text.endsWith(" on the controller."));
        assertFalse(text, text.contains("swipe"));
        game.prefConfig.sendControllers = false;
        assertFalse("Controllers is Off", game.overlays.streamMenuHintText().contains("controller"));
    }

    @Test
    public void theFirstStreamSaysHowToOpenTheMenuOnceAndATapClosesIt() {
        Game game = streamingGame();
        show(game);
        assertEquals(View.VISIBLE, hint(game).getVisibility());
        assertTrue(hint(game).getText().toString().startsWith("For the menu or to leave, "));
        assertTrue(hint(game).getContentDescription().toString().endsWith("Tap to close"));
        hint(game).performClick();
        assertEquals(View.GONE, hint(game).getVisibility());
        assertTrue(StreamMenuHint.seen(game));

        Game next = streamingGame();
        show(next);
        assertEquals("Shown once", View.GONE, hint(next).getVisibility());
    }

    @Test
    public void unreadItGoesAfterAWhileAndOnlyTheConnectingScreenGoesOn() {
        Game game = streamingGame();
        show(game);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(StreamMenuHint.SHOW_MS + 1));
        assertEquals(View.GONE, hint(game).getVisibility());
        assertFalse(StreamMenuHint.due(game));
        assertFalse("nobody opened the menu yet", StreamMenuHint.seen(game));
        assertEquals(View.VISIBLE, connectingHint(game).getVisibility());
        game.spinner.dismiss();
    }

    @Test
    public void openingTheMenuRetiresTheHint() {
        Game game = streamingGame();
        show(game);
        game.showStreamMenu();
        assertEquals(View.GONE, hint(game).getVisibility());
        assertTrue(StreamMenuHint.seen(game));
        android.app.Dialog menu = ReflectionHelpers.getField(game, "streamMenu");
        menu.dismiss();
    }

    @Test
    public void leavingBeforeItWasReadShowsItAgainNextTime() {
        int[] seconds = {1, 3, 0}, shown = {View.VISIBLE, View.VISIBLE, View.GONE};
        for (int i = 0; i < seconds.length; i++) {
            Game game = streamingGame();
            show(game);
            assertEquals("start " + (i + 1), shown[i], hint(game).getVisibility());
            shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofSeconds(seconds[i]));
            game.overlays.dismissStreamMenuHint(false);
            assertEquals(View.GONE, hint(game).getVisibility());
            assertFalse(StreamMenuHint.seen(game));
        }
    }

    private static TextView connectingHint(Game game) {
        game.spinner = game.streamConnection.showConnecting("Connecting");
        game.streamConnection.showMenuHint(game.spinner);
        return game.spinner.dialog().findViewById(R.id.conn_menu_hint);
    }

    @Test
    public void theConnectingScreenSaysHowToOpenTheMenuUntilItWasOpenedOnce() {
        Game game = streamingGame(true);
        TextView line = connectingHint(game);
        assertEquals(View.VISIBLE, line.getVisibility());
        assertTrue(line.getText().toString().startsWith("In the game: For the menu or to leave, "));
        // It steps aside while the launch curtain asks the player something.
        game.spinner.showCurtain(null, "Windows is asking something on the PC", null, null);
        assertEquals(View.GONE, line.getVisibility());
        game.spinner.showCurtain(null, null, null, null);
        assertEquals(View.VISIBLE, line.getVisibility());
        assertFalse("shown is not opened", StreamMenuHint.seen(game));

        Game reconnected = streamingGame(true);
        reconnected.setIntent(new android.content.Intent().putExtra("Reconnect", true));
        assertEquals("not on a reconnect", View.GONE, connectingHint(reconnected).getVisibility());
        Game retried = streamingGame(true);
        retried.setIntent(new android.content.Intent().putExtra("RecoveryAttempts", 1));
        assertEquals("nor on an automatic attempt", View.GONE, connectingHint(retried).getVisibility());

        game.spinner.dismiss();
        game.showStreamMenu();
        ReflectionHelpers.<android.app.Dialog>getField(game, "streamMenu").dismiss();
        assertEquals("never again once opened", View.GONE, connectingHint(streamingGame(true)).getVisibility());
    }

    @Test
    @Config(qualifiers = "television")
    public void aTvSaysWhileConnectingThatNoControllerIsConnected() {
        String missing = "No controller is connected.";
        Game game = streamingGame(true);
        game.prefConfig.sendControllers = true;
        ReflectionHelpers.setField(game, "connected", false);
        ReflectionHelpers.setField(game, "connecting", true);
        TextView line = connectingHint(game);
        assertTrue(line.getText().toString(), line.getText().toString().startsWith(missing));
        assertTrue("the way to the menu follows", line.getText().toString().contains("\nIn the game: "));

        // Every start says it, also once the Control Center is known.
        StreamMenuHint.markSeen(game);
        game.setPhysicalControllerConnected(true);
        assertEquals("the stream took a controller", View.GONE, line.getVisibility());
        game.setPhysicalControllerConnected(false);
        assertEquals(View.VISIBLE, line.getVisibility());
        assertFalse(line.getText().toString().contains("In the game: "));

        game.prefConfig.sendControllers = false;
        game.setPhysicalControllerConnected(false);
        assertEquals("Controllers is Off on purpose", View.GONE, line.getVisibility());
        game.spinner.dismiss();
    }

    @Test
    @Config(qualifiers = "television")
    public void aTvSaysThatTheLastControllerWentInTheGame() {
        Game game = streamingGame(true);
        game.prefConfig.sendControllers = true;
        String lost = game.getString(R.string.stream_controller_lost);
        // Away for a moment while the USB driver takes it over.
        game.setPhysicalControllerConnected(false);
        game.setPhysicalControllerConnected(true);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofSeconds(2));
        assertNotEquals(lost, org.robolectric.shadows.ShadowToast.getTextOfLatestToast());

        game.setPhysicalControllerConnected(false);
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofSeconds(2));
        assertEquals(lost, org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void aPhoneSaysNothingOfAMissingController() {
        Game game = streamingGame(true);
        game.prefConfig.sendControllers = true;
        assertTrue(connectingHint(game).getText().toString().startsWith("In the game: "));
        game.spinner.dismiss();
    }

    private static int topMargin(TextView hint) {
        return ((android.widget.FrameLayout.LayoutParams) hint.getLayoutParams()).topMargin;
    }

    /** The performance overlay owns the top corner: the hint steps under it, follows it, and returns to the top. */
    @Test
    public void theHintStepsBelowThePerformanceOverlayAndFollowsIt() {
        Game game = streamingGame();
        TextView hint = hint(game);
        View overlay = game.findViewById(R.id.performanceOverlayScroll);
        game.overlays.attachOverlayPlacement((android.view.ViewGroup) overlay.getParent());
        show(game);
        int alone = topMargin(hint);

        overlay.setVisibility(View.VISIBLE);
        overlay.measure(View.MeasureSpec.makeMeasureSpec(480, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(120, View.MeasureSpec.EXACTLY));
        overlay.layout(0, 0, 480, 120);
        int belowOverlay = topMargin(hint);
        assertTrue("the hint stands below the overlay", belowOverlay > alone);
        android.widget.FrameLayout.LayoutParams overlayParams =
                (android.widget.FrameLayout.LayoutParams) overlay.getLayoutParams();
        assertTrue("below its foot", belowOverlay >= overlayParams.topMargin + overlay.getHeight());

        // Longer statistics make the overlay taller; the hint follows its new foot.
        overlay.measure(View.MeasureSpec.makeMeasureSpec(480, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(260, View.MeasureSpec.EXACTLY));
        overlay.layout(0, 0, 480, 260);
        assertTrue("the hint follows the overlay's height", topMargin(hint) > belowOverlay);

        // Hidden from the menu, the overlay leaves the top to the hint again.
        game.prefConfig.enablePerfOverlay = true;
        game.overlays.hidePerformanceOverlay();
        assertEquals(View.GONE, overlay.getVisibility());
        assertEquals(alone, topMargin(hint));
    }
}
