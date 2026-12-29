package com.limelight;

import android.app.Application;
import android.content.ClipboardManager;
import android.content.Context;
import android.preference.PreferenceManager;
import android.view.Gravity;
import android.widget.TextView;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.PerformanceHudConfig;
import com.limelight.binding.video.PerformanceHudConfigTest;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.OverlayPlacement;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GamePerformanceOverlayTest {
    private Game game() {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setContentView(R.layout.activity_game);
        ReflectionHelpers.setField(game, "performanceOverlayView", game.findViewById(R.id.performanceOverlay));
        android.view.View scroll = game.findViewById(R.id.performanceOverlayScroll);
        scroll.setVisibility(android.view.View.VISIBLE);
        ReflectionHelpers.setField(game, "performanceOverlayScroll", scroll);
        ReflectionHelpers.setField(game.overlays, "statisticsPerformanceText", "1920 × 1080 · AV1 · HDR\nDisplayed: 60.0 fps\nVideo payload: 10.0 Mbps\nNetwork RTT: 8 ms\nHost processing: — ms\nDecode: 4.0 ms");
        ReflectionHelpers.setField(game.overlays, "debugPerformanceText", "Video\nAV1\n\nDecode\nDriver fallback\np95/p99: 5/6 ms");
        return game;
    }

    private static void setMode(Game game, String mode) {
        ReflectionHelpers.callInstanceMethod(game.overlays, "setPerformanceOverlayMode",
                ReflectionHelpers.ClassParameter.from(String.class, mode));
    }

    private Game laidOutTv(boolean touchscreen, String debugText) {
        Game game = game();
        org.robolectric.Shadows.shadowOf(game.getPackageManager()).setSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN, touchscreen);
        org.robolectric.Shadows.shadowOf(game.getPackageManager()).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, !touchscreen);
        ReflectionHelpers.setField(game.overlays, "debugPerformanceText", debugText);
        android.view.View root = (android.view.View) ((android.view.View) game.findViewById(R.id.performanceOverlayScroll)).getParent();
        root.measure(android.view.View.MeasureSpec.makeMeasureSpec(1920, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY));
        root.layout(0, 0, 1920, 1080);
        setMode(game, "debug");
        return game;
    }

    private static String manyLines() {
        StringBuilder text = new StringBuilder("Line 0");
        for (int i = 1; i < 120; i++) text.append("\nLine ").append(i);
        return text.toString();
    }

    @Test
    public void aDeviceWithoutATouchscreenFitsTheWholeOverlayOnScreen() {
        Game game = laidOutTv(false, manyLines());
        TextView first = game.findViewById(R.id.performanceOverlay);
        TextView second = game.findViewById(R.id.performanceOverlayColumn2);
        assertEquals(android.view.View.VISIBLE, second.getVisibility());
        assertTrue(first.getText().toString().startsWith("Line 0\n"));
        assertTrue(second.getText().toString().endsWith("Line 119"));
    }

    @Test
    public void aTouchscreenStillScrollsTheOverlay() {
        Game game = laidOutTv(true, manyLines());
        TextView first = game.findViewById(R.id.performanceOverlay);
        assertEquals(android.view.View.GONE, ((TextView) game.findViewById(R.id.performanceOverlayColumn2)).getVisibility());
        assertTrue(first.getText().toString().endsWith("Line 119"));
    }

    @Test
    public void compactIsTheDefaultOneLineWithItsDotInWords() {
        Game game = game();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        assertEquals("● Waiting for video", overlay.getText().toString());
        ReflectionHelpers.setField(game.overlays, "compactPerformanceText", com.limelight.binding.video.PerformanceOverlay
                .compactText(game, 119.94f, 120, 8, 0.14f, 4.6f));
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss", overlay.getText().toString());
        assertEquals("Stream good: 119.9 fps · 8 ms RTT · 0.1% loss", overlay.getContentDescription().toString());
    }

    /** Automatic is smaller than the full text size; a size chosen in the Control Center shows at once and is stored. */
    @Test
    public void theOverlaysSizeIsSmallByItselfAndFollowsTheChoiceAtOnce() {
        Game game = game();
        game.prefConfig = new PreferenceConfiguration();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        float sp = game.getResources().getDisplayMetrics().scaledDensity;
        setMode(game, "statistics");
        assertEquals("Automatic", 10.2f * sp, overlay.getTextSize(), 0.01f);
        Object[][] sizes = {{100, 12f, "100"}, {150, 18f, "150"}, {75, 9f, "75"}, {0, 10.2f, "auto"}};
        for (Object[] size : sizes) {
            game.overlays.setPerformanceOverlaySize((Integer) size[0]);
            assertEquals(size[2] + " in Statistics", (Float) size[1] * sp, overlay.getTextSize(), 0.01f);
            assertEquals(size[2], PreferenceManager.getDefaultSharedPreferences(game).getString("performance_overlay_size", ""));
        }
        setMode(game, "compact");
        assertEquals(11.05f * sp, overlay.getTextSize(), 0.01f);
        setMode(game, "micro");
        assertEquals("never under what can be read", 9f * sp, overlay.getTextSize(), 0.01f);
    }

    @Test
    public void switchingModesKeepsAllLinesAndPersistsTheNamedMode() {
        Game game = game();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        setMode(game, "statistics");
        assertEquals(6, overlay.getText().toString().split("\n").length);
        assertNotEquals(1, overlay.getMaxLines());
        assertNull(overlay.getEllipsize());
        assertNull(overlay.getContentDescription());
        assertEquals("statistics", PreferenceManager.getDefaultSharedPreferences(game).getString("performance_overlay_mode", ""));
        setMode(game, "debug");
        assertTrue(overlay.getText().toString().contains("Driver fallback"));
        assertEquals("debug", PreferenceManager.getDefaultSharedPreferences(game).getString("performance_overlay_mode", ""));
        setMode(game, "compact");
        assertEquals("compact", PreferenceManager.getDefaultSharedPreferences(game).getString("performance_overlay_mode", ""));
        assertFalse(overlay.getText().toString().contains("\n"));
    }

    @Test
    public void aLoweredBitrateShowsInEveryModeUntilTheHostIsBackAtFullRate() {
        Game game = game();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        String notice = "PC lowered the bitrate to 38 Mbps: network";
        ReflectionHelpers.setField(game.overlays, "compactPerformanceText", com.limelight.binding.video.PerformanceOverlay
                .compactText(game, 119.94f, 120, 8, 0.14f, 4.6f));
        game.linkNotice(1, 150_000, 37_500);
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss\n" + notice, overlay.getText().toString());
        assertEquals("Stream good: 119.9 fps · 8 ms RTT · 0.1% loss. " + notice,
                overlay.getContentDescription().toString());
        setMode(game, "statistics");
        assertTrue(overlay.getText().toString().endsWith("Decode: 4.0 ms\n" + notice));
        setMode(game, "debug");
        assertTrue(overlay.getText().toString().endsWith("p95/p99: 5/6 ms\n" + notice));
        // The copied report is the measurements, not the notice.
        ReflectionHelpers.callInstanceMethod(game.overlays, "copyPerformanceStats");
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        assertEquals("Video\nAV1\n\nDecode\nDriver fallback\np95/p99: 5/6 ms",
                clipboard.getPrimaryClip().getItemAt(0).getText().toString());
        game.linkNotice(0, 150_000, 150_000);
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        assertTrue(overlay.getText().toString().endsWith("p95/p99: 5/6 ms"));
        setMode(game, "compact");
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss", overlay.getText().toString());
        assertEquals("Stream good: 119.9 fps · 8 ms RTT · 0.1% loss", overlay.getContentDescription().toString());
    }

    @Test
    public void copyingFromStatisticsKeepsTheFullMultilineDebugReport() {
        Game game = game();
        ReflectionHelpers.callInstanceMethod(game.overlays, "copyPerformanceStats");
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        assertEquals("Video\nAV1\n\nDecode\nDriver fallback\np95/p99: 5/6 ms", clipboard.getPrimaryClip().getItemAt(0).getText().toString());
    }

    @Test
    public void statisticsKeepTheStreamsLastingFactsInAStatusLine() {
        Game game = game();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        com.limelight.ui.StreamMessages messages = ReflectionHelpers.getField(game, "messages");
        messages.note("This screen can’t show HDR, so the stream is in SDR.");
        setMode(game, "statistics");
        String text = overlay.getText().toString();
        assertTrue(text.startsWith("1920 × 1080"));
        assertTrue(text.endsWith("\nThis screen can’t show HDR, so the stream is in SDR."));
        setMode(game, "compact");
        assertFalse("The compact line stays one line", overlay.getText().toString().contains("HDR"));
    }

    // A shown overlay in a laid-out 2400x1080 stream, so placing has sizes to work with.
    private Game laidOut() {
        Game game = game();
        ReflectionHelpers.setField(game, "prefConfig", new PreferenceConfiguration());
        ReflectionHelpers.setField(game, "app", new NvApp("Game", 73, false));
        android.view.View scroll = game.findViewById(R.id.performanceOverlayScroll);
        scroll.setVisibility(android.view.View.VISIBLE);
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        android.view.ViewGroup parent = (android.view.ViewGroup) scroll.getParent();
        parent.measure(android.view.View.MeasureSpec.makeMeasureSpec(2400, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(1080, android.view.View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 2400, 1080);
        return game;
    }

    private static void setPosition(Game game, OverlayPlacement.Corner corner) {
        ReflectionHelpers.callInstanceMethod(game.overlays, "setPerformanceOverlayPosition",
                ReflectionHelpers.ClassParameter.from(OverlayPlacement.Corner.class, corner));
    }

    @Test
    public void choosingACornerPersistsItAndMovesTheOverlayAndAlignsItsTextToThatSide() {
        Game game = laidOut();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        android.widget.FrameLayout.LayoutParams params =
                (android.widget.FrameLayout.LayoutParams) game.findViewById(R.id.performanceOverlayScroll).getLayoutParams();
        for (String mode : new String[] {"compact", "statistics", "debug"}) {
            setMode(game, mode);
            setPosition(game, OverlayPlacement.Corner.BOTTOM_RIGHT);
            assertEquals(mode, "bottom_right", PreferenceManager.getDefaultSharedPreferences(game)
                    .getString("performance_overlay_position", ""));
            assertEquals(mode, Gravity.BOTTOM | Gravity.END, params.gravity);
            assertEquals(mode, Gravity.END, overlay.getGravity() & Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK);
            setPosition(game, OverlayPlacement.Corner.TOP_RIGHT);
            assertEquals(mode, Gravity.TOP | Gravity.END, params.gravity);
            assertEquals(mode, Gravity.END, overlay.getGravity() & Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK);
            setPosition(game, OverlayPlacement.Corner.BOTTOM_LEFT);
            assertEquals(mode, Gravity.BOTTOM | Gravity.START, params.gravity);
            assertEquals(mode, Gravity.START, overlay.getGravity() & Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK);
            setPosition(game, OverlayPlacement.Corner.TOP_LEFT);
            assertEquals(mode, Gravity.TOP | Gravity.START, params.gravity);
        }
        assertEquals("top_left", PreferenceManager.getDefaultSharedPreferences(game)
                .getString("performance_overlay_position", ""));
        assertEquals("top_left", ((PreferenceConfiguration) ReflectionHelpers.getField(game, "prefConfig")).overlayPosition);
    }

    @Test
    public void theLayoutPassKeepsTheChosenCornerAndAlignsTheTextAfterAModeChange() {
        Game game = laidOut();
        android.view.View scroll = game.findViewById(R.id.performanceOverlayScroll);
        android.view.ViewGroup parent = (android.view.ViewGroup) scroll.getParent();
        ReflectionHelpers.callInstanceMethod(game.overlays, "attachOverlayPlacement",
                ReflectionHelpers.ClassParameter.from(android.view.ViewGroup.class, parent));
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        ReflectionHelpers.setField(game, "overlayCorner", OverlayPlacement.Corner.TOP_RIGHT);
        setMode(game, "statistics");
        parent.getViewTreeObserver().dispatchOnGlobalLayout();
        android.widget.FrameLayout.LayoutParams params = (android.widget.FrameLayout.LayoutParams) scroll.getLayoutParams();
        assertEquals(Gravity.TOP | Gravity.END, params.gravity);
        assertEquals(Gravity.END, overlay.getGravity() & Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK);
    }

    @Test
    public void choosingOffHidesTheOverlayAndKeepsTheModeAndPosition() {
        Game game = laidOut();
        setMode(game, "debug");
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.enablePerfOverlay = true;
        setPosition(game, OverlayPlacement.Corner.BOTTOM_LEFT);
        ReflectionHelpers.callInstanceMethod(game.overlays, "hidePerformanceOverlay");
        assertFalse(prefs.enablePerfOverlay);
        assertEquals(android.view.View.GONE, game.findViewById(R.id.performanceOverlayScroll).getVisibility());
        android.content.SharedPreferences stored = PreferenceManager.getDefaultSharedPreferences(game);
        assertFalse(stored.getBoolean("checkbox_enable_perf_overlay", true));
        assertEquals("debug", stored.getString("performance_overlay_mode", ""));
        assertEquals("bottom_left", stored.getString("performance_overlay_position", ""));
        // Off again changes nothing.
        ReflectionHelpers.callInstanceMethod(game.overlays, "hidePerformanceOverlay");
        assertFalse(prefs.enablePerfOverlay);
    }

    @Test
    public void compactOverlayIncludesBatteryAndClockOnlyWhenEnabled() {
        Game game = game();
        android.content.Intent stickyBattery = new android.content.Intent(android.content.Intent.ACTION_BATTERY_CHANGED)
                .putExtra(android.os.BatteryManager.EXTRA_PRESENT, true)
                .putExtra(android.os.BatteryManager.EXTRA_LEVEL, 84)
                .putExtra(android.os.BatteryManager.EXTRA_SCALE, 100);
        game.sendStickyBroadcast(stickyBattery);
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

        ReflectionHelpers.setField(game.overlays, "compactPerformanceText", com.limelight.binding.video.PerformanceOverlay
                .compactText(game, 119.94f, 120, 8, 0.14f, 4.6f));
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.compactOverlayDeviceInfo = false;
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");

        TextView overlay = game.findViewById(R.id.performanceOverlay);
        assertEquals("● 119.9 fps · 8 ms RTT · 0.1% loss", overlay.getText().toString());

        prefs.compactOverlayDeviceInfo = true;
        // While not yet in foreground (e.g. onCreate / PiP), sticky battery is read without registering a persistent receiver.
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        assertFalse((Boolean) ReflectionHelpers.getField(game.overlays, "batteryReceiverRegistered"));
        String shown = overlay.getText().toString();
        assertTrue(shown, shown.startsWith("● 119.9 fps · 8 ms RTT · 0.1% loss · 84% · "));
        assertTrue(overlay.getContentDescription().toString().contains("· 84% · "));

        // Once in foreground, the BroadcastReceiver caches battery updates without per-tick IPC, and pause/destroy unregisters it.
        ReflectionHelpers.setField(game, "foreground", true);
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        assertTrue((Boolean) ReflectionHelpers.getField(game.overlays, "batteryReceiverRegistered"));

        // Mains-powered TV with no battery omits the percentage but still shows the clock.
        game.sendStickyBroadcast(new android.content.Intent(android.content.Intent.ACTION_BATTERY_CHANGED)
                .putExtra(android.os.BatteryManager.EXTRA_PRESENT, false));
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        String clockOnly = overlay.getText().toString();
        assertFalse(clockOnly, clockOnly.contains("84%"));
        assertTrue(clockOnly, clockOnly.startsWith("● 119.9 fps · 8 ms RTT · 0.1% loss · "));

        // Pausing into PiP unregisters the receiver, and a subsequent 1 Hz tick while paused does not re-register it.
        ReflectionHelpers.setField(game, "foreground", false);
        game.overlays.unregisterBatteryReceiver();
        assertFalse((Boolean) ReflectionHelpers.getField(game.overlays, "batteryReceiverRegistered"));
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");
        assertFalse((Boolean) ReflectionHelpers.getField(game.overlays, "batteryReceiverRegistered"));
    }

    @Test
    @Config(qualifiers = "en")
    public void quickPipExitClearsTheDisplayedP99BeforeAnotherTick() {
        Game game = game();
        game.prefConfig = new PreferenceConfiguration();
        game.prefConfig.enablePerfOverlay = true;
        game.connected = true;
        ReflectionHelpers.setField(game.overlays, "hudConfig", PerformanceHudConfig.defaults()
                .withStyle(PerformanceHudConfig.Style.DETAILED).withMetric(PerformanceHudConfig.METRIC_HOST_HW, false));
        float[] interval = {12.5f};
        game.overlays.onPerfSnapshot(PerformanceHudConfigTest.liveSnapshot(() -> interval[0]));
        game.overlays.updatePerformanceOverlay();
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        assertTrue(overlay.getText().toString().contains("(P99): 12.50 ms"));
        game.overlays.setPerformanceOverlayVisible(false);
        interval[0] = -1; // The measurement window was reset while in PiP.
        game.overlays.setPerformanceOverlayVisible(true);
        game.overlays.reapplyCustomOverlayPosition();
        assertTrue("PiP revealed the previous P99", overlay.getText().toString().contains("(P99): — ms"));
    }

    @Test
    public void hiddenPerformanceOverlaySkipsBinderIpcsAndTextUpdatesUntilVisible() {
        Game game = game();
        android.view.View scroll = game.findViewById(R.id.performanceOverlayScroll);
        TextView overlay = game.findViewById(R.id.performanceOverlay);
        scroll.setVisibility(android.view.View.GONE);
        overlay.setText("");
        overlay.setContentDescription("");

        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.enablePerfOverlay = false;
        prefs.compactOverlayDeviceInfo = true;
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        ReflectionHelpers.setField(game, "foreground", true);
        ReflectionHelpers.setField(game, "connected", true);
        ReflectionHelpers.setField(game.overlays, "compactPerformanceText", "");
        ReflectionHelpers.setField(game.overlays, "statisticsPerformanceText", "");
        ReflectionHelpers.setField(game.overlays, "debugPerformanceText", "");

        CharSequence compact = com.limelight.binding.video.PerformanceOverlay
                .compactText(game, 120.0f, 120, 4, 0.0f, 2.0f);
        // Trigger both background-thread onPerfUpdate while hidden (no UI wakeup, no View read)
        // and enabled-in-PiP hidden UI guard (View.GONE).
        Thread bg = new Thread(() -> game.overlays.onPerfUpdate(
                "120 fps video", "8 ms net", "2 ms dec", "120 fps stats", compact, "120 fps"));
        bg.start();
        try {
            bg.join(2000);
        } catch (InterruptedException e) {
            throw new AssertionError(e);
        }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        prefs.enablePerfOverlay = true;
        game.overlays.onPerfUpdate("120 fps video", "8 ms net", "2 ms dec", "120 fps stats", compact, "120 fps");
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
        ReflectionHelpers.callInstanceMethod(game.overlays, "updatePerformanceOverlay");

        assertEquals("hidden overlay must not mutate TextView", "", overlay.getText().toString());
        assertEquals("", overlay.getContentDescription().toString());
        assertNull("hidden overlay must not call DateFormat.getTimeFormat",
                ReflectionHelpers.getField(game.overlays, "cachedTimeFormat"));
        assertFalse("hidden overlay must not register battery receiver",
                (Boolean) ReflectionHelpers.getField(game.overlays, "batteryReceiverRegistered"));
        assertTrue("hidden tick marks cached overlay dirty for reveal",
                (Boolean) ReflectionHelpers.getField(game.overlays, "perfOverlayDirtyWhileHidden"));

        // Hidden HUD still materializes Copy Performance Stats and Stream Diagnostics lazily on demand.
        ReflectionHelpers.callInstanceMethod(game.overlays, "copyPerformanceStats");
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        String copied = clipboard.getPrimaryClip().getItemAt(0).getText().toString();
        assertTrue("copyPerformanceStats must include video telemetry even when HUD is off: " + copied,
                copied.contains("120 fps video") && copied.contains("8 ms net") && copied.contains("2 ms dec"));
        String diagnostics = game.overlays.buildStreamDiagnosticsText();
        assertTrue("Stream diagnostics must include Stream telemetry even when HUD is off: " + diagnostics,
                diagnostics.contains("120 fps video") && diagnostics.contains("2 ms dec"));

        // Revealing on PiP exit / custom layout materializes and renders the cached snapshot immediately.
        scroll.setVisibility(android.view.View.VISIBLE);
        game.overlays.reapplyCustomOverlayPosition();
        assertFalse((Boolean) ReflectionHelpers.getField(game.overlays, "perfOverlayDirtyWhileHidden"));
        assertTrue(overlay.getText().toString(),
                overlay.getText().toString().startsWith("● 120.0 fps · 4 ms RTT · 0.0% loss · "));
        assertNotNull("visible compact overlay resolves clock format",
                ReflectionHelpers.getField(game.overlays, "cachedTimeFormat"));
    }

    @Test
    public void backgroundPerfUpdateWhileHiddenDoesNotDereferencePerformanceOverlayScroll() throws Exception {
        Game game = game();
        ReflectionHelpers.setField(game, "prefConfig", new PreferenceConfiguration());
        ReflectionHelpers.setField(game, "connected", true);
        ReflectionHelpers.setField(game, "app", new NvApp("Game", 73, false));
        // Even if performanceOverlayScroll is null/rebound concurrently, background thread reads volatile perfOverlayVisible only.
        game.overlays.setPerformanceOverlayVisible(false);
        ReflectionHelpers.setField(game, "performanceOverlayScroll", null);
        ReflectionHelpers.setField(game.overlays, "debugPerformanceText", "");
        ReflectionHelpers.setField(game.overlays, "statisticsPerformanceText", "");

        Thread bg = new Thread(() -> game.overlays.onPerfUpdate(
                "1920x1080 HEVC", "4 ms RTT", "1.5 ms decode", "stats line", "compact line", "micro line"));
        bg.start();
        bg.join(2000);
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();

        ReflectionHelpers.callInstanceMethod(game.overlays, "copyPerformanceStats");
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        assertTrue(clipboard.getPrimaryClip().getItemAt(0).getText().toString().contains("1920x1080 HEVC"));
    }

    @Test
    public void pictureCheckReadsTheStreamItselfWhenTheOverlayIsOff() throws Exception {
        Game game = game();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.packed444 = true;
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        ReflectionHelpers.setField(game, "connected", true);
        ReflectionHelpers.setField(game, "app", new NvApp("Game", 73, false));
        ReflectionHelpers.setField(game, "renderView", new com.limelight.ui.StreamView(game));
        ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", true);
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(game, prefs, null, 0, false, false, "", null);
        ReflectionHelpers.setField(game, "decoderRenderer", renderer);
        ReflectionHelpers.setField(renderer, "activeDecoderName", "c2.test.hevc");
        ReflectionHelpers.setField(renderer, "lastVideoFrameTimeMs", android.os.SystemClock.uptimeMillis());
        Object telemetry = ReflectionHelpers.getField(renderer, "telemetry");
        ReflectionHelpers.setField(telemetry, "receivedVideoMbps", 12.5f);
        Object window = ReflectionHelpers.callConstructor(Class.forName("com.limelight.binding.video.VideoStatsFps"));
        ReflectionHelpers.setField(window, "receivedFps", 48f);
        ReflectionHelpers.setField(telemetry, "overlayFps", window);
        assertEquals(0, renderer.setChromaPacking(1, 1366, 766, 0, 0));
        game.videoOutput.launchWidth = 1366;
        game.videoOutput.launchHeight = 766;
        // GameVideoReconfigure starts it with the decoder's size, the coded one of a packed stream.
        game.reconfigureRequester.start(1408, 1536, 59_940, 1408, 1536, 59_940);
        // Left from when the overlay was last on.
        game.overlays.onPerfUpdate("old video row", "old network row", "old decode row", "", "", "");

        String report = game.overlays.buildStreamDiagnosticsText();

        assertTrue(report, report.contains("Size: requested 1366 × 766, received 1366 × 766\n"));
        assertTrue(report, report.contains("Transport: packed 4:4:4 travels as 1408 × 1536."));
        assertTrue(report, report.contains("Frame rate: requested 59.9, received 48.0."));
        assertTrue(report, report.contains("video received 12.5 Mbps\n"));
        assertTrue(report, report.contains("Decoder: c2.test.hevc · 4:4:4"));
        assertFalse(report, report.contains("old video") || report.contains("old network") || report.contains("old decode"));
    }
}
