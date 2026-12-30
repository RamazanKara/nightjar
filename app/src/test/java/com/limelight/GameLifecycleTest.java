package com.limelight;

import android.app.Application;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.media.AudioManager;
import android.net.wifi.WifiManager;
import android.os.Looper;
import android.view.SurfaceHolder;
import android.view.View;
import android.view.WindowManager;

import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.preferences.AutoBitrateChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamView;
import com.limelight.ui.VideoScaling;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameLifecycleTest {
    @Test
    public void muteInBackgroundSilencesOnlyWhileAnotherAppIsInFront() {
        Game activity = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        GameLifecycle lifecycle = ReflectionHelpers.getField(activity, "lifecycle");

        lifecycle.followFocusForAudio(false);
        assertFalse("off: the sound stays", ReflectionHelpers.<Boolean>getField(lifecycle, "backgroundMuted"));

        prefs.muteOnFocusLoss = true;
        lifecycle.followFocusForAudio(false);
        assertTrue(ReflectionHelpers.<Boolean>getField(lifecycle, "backgroundMuted"));
        assertTrue("the controller speaker too", controllerSpeakerMuted());
        activity.onTopResumedActivityChanged(true);
        assertFalse("back in front", ReflectionHelpers.<Boolean>getField(lifecycle, "backgroundMuted"));
        assertFalse(controllerSpeakerMuted());
        activity.onTopResumedActivityChanged(false);
        assertTrue(ReflectionHelpers.<Boolean>getField(lifecycle, "backgroundMuted"));
        prefs.muteOnFocusLoss = false;
        lifecycle.followFocusForAudio(false);
        assertFalse("turned off: the sound comes back", ReflectionHelpers.<Boolean>getField(lifecycle, "backgroundMuted"));
    }

    private static boolean controllerSpeakerMuted() {
        return ReflectionHelpers.<Boolean>getStaticField(
                com.limelight.binding.input.driver.DualSenseController.class, "streamMuted");
    }

    // A Vibepollo host's controller speaker plays past the audio renderer, which has these mutes.
    @Test
    public void theControllerSpeakerIsSilentWheneverTheStreamsSoundIs() {
        Game activity = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        GameLifecycle lifecycle = ReflectionHelpers.getField(activity, "lifecycle");
        GameMenuActions menu = new GameMenuActions(activity);
        lifecycle.followFocusForAudio(true);
        assertFalse(controllerSpeakerMuted());

        menu.toggleLocalStreamMute();
        assertTrue("muted in the Control Center", controllerSpeakerMuted());
        lifecycle.followFocusForAudio(true);
        assertTrue("coming to the front leaves that mute", controllerSpeakerMuted());
        menu.setLocalStreamVolume(40);
        assertFalse("a volume ends the mute", controllerSpeakerMuted());
        menu.setLocalStreamVolume(0);
        assertTrue(controllerSpeakerMuted());
        menu.setLocalStreamVolume(100);
        assertFalse(controllerSpeakerMuted());

        // The stream's own setting, which a PC, game or profile can set.
        prefs.muteAudio = true;
        lifecycle.silenceControllerSpeaker();
        assertTrue(controllerSpeakerMuted());
        prefs.muteAudio = false;
        lifecycle.silenceControllerSpeaker();
        assertFalse(controllerSpeakerMuted());
    }

    @Test
    public void invalidBitrateStaysInTheDialogForCorrection() {
        Game activity = Robolectric.buildActivity(Game.class).get();
        activity.setTheme(com.limelight.R.style.AppTheme);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.bitrate = 10000;
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        ReflectionHelpers.callInstanceMethod(activity.adaptation, "showBitrateDialog");
        androidx.appcompat.app.AlertDialog dialog = ReflectionHelpers.getField(activity, "streamMenu");
        try {
            java.util.ArrayDeque<View> views = new java.util.ArrayDeque<>();
            views.add(dialog.getWindow().getDecorView());
            com.google.android.material.textfield.TextInputLayout field = null;
            while (!views.isEmpty()) {
                View view = views.remove();
                if (view instanceof com.google.android.material.textfield.TextInputLayout) {
                    field = (com.google.android.material.textfield.TextInputLayout) view;
                    break;
                }
                if (view instanceof android.view.ViewGroup) {
                    android.view.ViewGroup group = (android.view.ViewGroup) view;
                    for (int i = 0; i < group.getChildCount(); i++) views.add(group.getChildAt(i));
                }
            }
            assertNotNull(field);
            field.getEditText().setText("0.1");
            dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            assertTrue(dialog.isShowing());
            assertEquals(activity.getString(com.limelight.R.string.stream_bitrate_invalid, 2000), field.getError().toString());
        } finally {
            dialog.dismiss();
        }
    }

    @Test
    public void overlayTouchReachesTheStreamWithTranslatedCoordinates() {
        TouchGame activity = Robolectric.buildActivity(TouchGame.class).get();
        StreamView stream = new StreamView(activity);
        stream.setX(100);
        stream.setY(20);
        View overlay = new View(activity);
        overlay.setX(8);
        overlay.setY(8);
        ReflectionHelpers.setField(activity, "streamView", stream);
        android.view.MotionEvent event = android.view.MotionEvent.obtain(0, 0,
                android.view.MotionEvent.ACTION_DOWN, 200, 100, 0);
        try {
            assertTrue(ReflectionHelpers.callInstanceMethod(activity.touchInput, "onOverlayTouch",
                    ReflectionHelpers.ClassParameter.from(View.class, overlay),
                    ReflectionHelpers.ClassParameter.from(android.view.MotionEvent.class, event)));
            assertSame(stream, activity.touchView);
            assertEquals(108, activity.touchX, 0);
            assertEquals(88, activity.touchY, 0);
            assertEquals(200, event.getX(), 0);
        } finally {
            event.recycle();
        }
    }

    public static class TouchGame extends Game {
        View touchView;
        float touchX, touchY;
        @Override public boolean onTouch(View view, android.view.MotionEvent event) {
            touchView = view;
            touchX = event.getX();
            touchY = event.getY();
            return true;
        }
    }

    @Test
    public void bitrateFailureRetainsTheEnabledControllerAndCanRetry() throws Exception {
        Game activity = Robolectric.buildActivity(Game.class).get();
        com.limelight.nvstream.AdaptiveBitrateController controller =
                new com.limelight.nvstream.AdaptiveBitrateController(10000, 8000, 60, 0);
        RetryConnection connection = new RetryConnection();
        ReflectionHelpers.setField(activity, "adaptiveBitrate", controller);
        ReflectionHelpers.setField(activity, "conn", connection);
        ReflectionHelpers.setField(activity, "connected", true);
        activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).edit().putBoolean("pc", true).commit();
        ReflectionHelpers.callInstanceMethod(activity.adaptation, "applyAdaptiveBitrate",
                ReflectionHelpers.ClassParameter.from(int.class, 6400));
        awaitBitrateRequest(activity);
        assertSame(controller, ReflectionHelpers.getField(activity, "adaptiveBitrate"));
        assertTrue(activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).getBoolean("pc", false));
        assertTrue((long) ReflectionHelpers.getField(activity, "adaptiveBitrateRetryAt") > 0);
        connection.fail = false;
        ReflectionHelpers.callInstanceMethod(activity.adaptation, "applyAdaptiveBitrate",
                ReflectionHelpers.ClassParameter.from(int.class, 6400));
        awaitBitrateRequest(activity);
        assertEquals(6400, (int) ReflectionHelpers.getField(activity, "currentBitrate"));
        assertEquals(0, (long) ReflectionHelpers.getField(activity, "adaptiveBitrateRetryAt"));
    }

    private static void awaitBitrateRequest(Game activity) throws InterruptedException {
        long deadline = System.nanoTime() + 2_000_000_000L;
        while ((boolean) ReflectionHelpers.getField(activity, "hostActionInProgress") && System.nanoTime() < deadline) {
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            Thread.sleep(5);
        }
        assertFalse(ReflectionHelpers.getField(activity, "hostActionInProgress"));
    }

    @Test
    public void autoBitrateRequiresMetadataSupportButNotAnActiveStream() {
        Game activity = Robolectric.buildActivity(Game.class).get();
        RetryConnection connection = new RetryConnection();
        com.limelight.nvstream.http.ComputerDetails details = connection.getHostDetails();
        details.caps = com.limelight.nvstream.http.TestHosts.rubylight();
        details.permission = com.limelight.nvstream.http.ComputerDetails.PERMISSION_VIEW;
        ReflectionHelpers.setField(activity, "app", new com.limelight.nvstream.http.NvApp());
        ReflectionHelpers.setField(activity, "conn", connection);
        activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).edit().putBoolean("pc", true).commit();
        assertFalse(ReflectionHelpers.callInstanceMethod(activity.adaptation, "supportsAdaptiveBitrate"));
        assertTrue(activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).getBoolean("pc", false));
        details.encoderBitrateSupported = true;
        assertEquals(0, details.encoderBitrateKbps);
        assertEquals(0, details.initialEncoderBitrateKbps);
        assertTrue(ReflectionHelpers.callInstanceMethod(activity.adaptation, "supportsAdaptiveBitrate"));
        details.permission = 0;
        assertFalse(ReflectionHelpers.callInstanceMethod(activity.adaptation, "supportsAdaptiveBitrate"));
    }

    @Test
    public void enablingAutoBitrateClaimsTheCurrentEncoderBudgetWithoutIncreasingIt() throws Exception {
        for (int format : new int[] {com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H264,
                com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_PYROWAVE}) {
            Game activity = Robolectric.buildActivity(Game.class).get();
            activity.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            prefs.bitrate = 50000;
            prefs.fps = 60;
            ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", true);
            com.limelight.binding.video.MediaCodecDecoderRenderer renderer =
                    new com.limelight.binding.video.MediaCodecDecoderRenderer(activity, prefs, null, 0,
                            false, false, "", null);
            ReflectionHelpers.setField(renderer, "videoFormat", format);
            RetryConnection connection = new RetryConnection();
            connection.fail = false;
            connection.details.encoderBitrateKbps = 38988;
            connection.details.initialEncoderBitrateKbps = 38988;
            ReflectionHelpers.setField(activity, "decoderRenderer", renderer);
            ReflectionHelpers.setField(activity, "prefConfig", prefs);
            ReflectionHelpers.setField(activity, "streamFps", 60);
            ReflectionHelpers.setField(activity, "currentBitrate", 50000);
            ReflectionHelpers.setField(activity, "conn", connection);
            ReflectionHelpers.setField(activity, "connected", true);
            try {
                ReflectionHelpers.callInstanceMethod(activity.adaptation, "setAdaptiveBitrateEnabled",
                        ReflectionHelpers.ClassParameter.from(boolean.class, true),
                        ReflectionHelpers.ClassParameter.from(boolean.class, true));
                awaitBitrateRequest(activity);
                assertEquals(1, connection.writes);
                assertEquals(38988, connection.lastWrite);
                assertEquals(38988, (int) ReflectionHelpers.getField(activity, "currentBitrate"));
                com.limelight.nvstream.AdaptiveBitrateController controller = ReflectionHelpers.getField(activity, "adaptiveBitrate");
                com.limelight.nvstream.PyroWaveBitrateController pyro = ReflectionHelpers.getField(activity, "pyroWaveBitrate");
                for (long time : new long[] {30000, 60000, 90000}) {
                    int target = controller != null ? controller.sample(time, true, false, 0, 2, 0, 0) :
                            pyro.sample(time, true, false, 0, 0, 2, 0);
                    assertEquals(0, target);
                }
                if (controller != null) controller.applied(30000, 30000, 90000);
                else pyro.applied(30000, 30000, 90000);
                int current = 30000;
                for (long time = 120000; time <= 1800000; time += 30000) {
                    int target = controller != null ? controller.sample(time, true, false, 0, 2, 0, 0) :
                            pyro.sample(time, true, false, 0, 0, 2, 0);
                    if (target != 0) {
                        assertTrue(target <= 38988);
                        current = target;
                        if (controller != null) controller.applied(target, target, time);
                        else pyro.applied(target, target, time);
                    }
                }
                assertEquals(38988, current);
            } finally {
                ReflectionHelpers.callInstanceMethod(activity.adaptation, "setAdaptiveBitrateEnabled",
                        ReflectionHelpers.ClassParameter.from(boolean.class, false),
                        ReflectionHelpers.ClassParameter.from(boolean.class, true));
            }
        }
    }

    @Test
    public void missingEncoderBudgetRetriesWithoutChangingTheHost() throws Exception {
        Game activity = Robolectric.buildActivity(Game.class).get();
        com.limelight.nvstream.AdaptiveBitrateController waiting =
                new com.limelight.nvstream.AdaptiveBitrateController(0, 0, 60, 0);
        RetryConnection connection = new RetryConnection();
        connection.fail = false;
        connection.details.encoderBitrateSupported = true;
        ReflectionHelpers.setField(activity, "adaptiveBitrate", waiting);
        ReflectionHelpers.setField(activity, "prefConfig", new PreferenceConfiguration());
        ReflectionHelpers.setField(activity, "streamFps", 60);
        ReflectionHelpers.setField(activity, "conn", connection);
        ReflectionHelpers.setField(activity, "connected", true);
        ReflectionHelpers.callInstanceMethod(activity.adaptation, "applyAdaptiveBitrate",
                ReflectionHelpers.ClassParameter.from(int.class, 0));
        awaitBitrateRequest(activity);
        assertSame(waiting, ReflectionHelpers.getField(activity, "adaptiveBitrate"));
        assertTrue((long) ReflectionHelpers.getField(activity, "adaptiveBitrateRetryAt") > 0);
        assertEquals(0, connection.writes);
        connection.details.encoderBitrateKbps = 45000;
        connection.details.initialEncoderBitrateKbps = 38988;
        long retryAt = ReflectionHelpers.getField(activity, "adaptiveBitrateRetryAt");
        android.os.Handler handler = ReflectionHelpers.getField(activity, "bitrateHandler");
        Runnable update = ReflectionHelpers.getField(activity, "updateBitrate");
        handler.postAtTime(update, retryAt);
        try {
            org.robolectric.Shadows.shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(
                    retryAt - android.os.SystemClock.uptimeMillis() - 1));
            assertSame(waiting, ReflectionHelpers.getField(activity, "adaptiveBitrate"));
            assertEquals(1, connection.reads);
            org.robolectric.Shadows.shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(1));
            awaitBitrateRequest(activity);
            assertEquals(45000, (int) ReflectionHelpers.getField(activity, "currentBitrate"));
            assertEquals(0, (long) ReflectionHelpers.getField(activity, "adaptiveBitrateRetryAt"));
            com.limelight.nvstream.AdaptiveBitrateController controller = ReflectionHelpers.getField(activity, "adaptiveBitrate");
            assertNotSame(waiting, controller);
            assertEquals(45000, controller.ceilingKbps());
            assertEquals(2, connection.reads);
            assertEquals(1, connection.writes);
            assertEquals(45000, connection.lastWrite);
        } finally {
            handler.removeCallbacks(update);
        }
    }

    @Test
    public void theStreamsBitrateIsTheCeilingAndTheBuiltInFloorApplies() throws Exception {
        Game activity = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        RetryConnection connection = new RetryConnection();
        connection.fail = false;
        connection.details.encoderBitrateSupported = true;
        connection.details.encoderBitrateKbps = 38988;
        connection.details.initialEncoderBitrateKbps = 38988;
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        ReflectionHelpers.setField(activity, "adaptiveBitrate",
                new com.limelight.nvstream.AdaptiveBitrateController(0, 0, 60, 0));
        ReflectionHelpers.setField(activity, "streamFps", 60);
        ReflectionHelpers.setField(activity, "conn", connection);
        ReflectionHelpers.setField(activity, "connected", true);
        ReflectionHelpers.callInstanceMethod(activity.adaptation, "applyAdaptiveBitrate",
                ReflectionHelpers.ClassParameter.from(int.class, 0));
        awaitBitrateRequest(activity);
        com.limelight.nvstream.AdaptiveBitrateController controller = ReflectionHelpers.getField(activity, "adaptiveBitrate");
        // No minimum or maximum any more: the bitrate the stream started at is the ceiling, the floor the built-in one.
        assertEquals(38988, controller.ceilingKbps());
        assertEquals(com.limelight.nvstream.AdaptiveBitrateController.DEFAULT_FLOOR_KBPS,
                controller.floorKbps());
    }

    @Test
    public void theStreamMenuToggleAndTheSettingsSwitchShareOneChoicePerPc() throws Exception {
        for (boolean pyroWave : new boolean[] {false, true}) {
            Game activity = Robolectric.buildActivity(Game.class).get();
            activity.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", true);
            com.limelight.binding.video.MediaCodecDecoderRenderer renderer =
                    new com.limelight.binding.video.MediaCodecDecoderRenderer(activity, prefs, null, 0,
                            false, false, "", null);
            ReflectionHelpers.setField(renderer, "videoFormat", pyroWave ?
                    com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_PYROWAVE :
                    com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H264);
            RetryConnection connection = new RetryConnection();
            connection.fail = false;
            connection.details.encoderBitrateKbps = 20000;
            connection.details.initialEncoderBitrateKbps = 20000;
            ReflectionHelpers.setField(activity, "decoderRenderer", renderer);
            ReflectionHelpers.setField(activity, "prefConfig", prefs);
            ReflectionHelpers.setField(activity, "streamFps", 60);
            ReflectionHelpers.setField(activity, "conn", connection);
            ReflectionHelpers.setField(activity, "connected", true);
            android.preference.PreferenceManager.getDefaultSharedPreferences(activity).edit()
                    .putString(com.limelight.preferences.AutoBitrateChoice.SETTINGS_KEY, com.limelight.preferences.AutoBitrateChoice.SOONER).commit();
            // The Settings value is the default; the menu's toggle then chooses for this PC alone, for every codec.
            assertTrue(AutoBitrateChoice.isOn(activity, "pc"));
            try {
                ReflectionHelpers.callInstanceMethod(activity.adaptation, "setAdaptiveBitrateEnabled",
                        ReflectionHelpers.ClassParameter.from(boolean.class, false),
                        ReflectionHelpers.ClassParameter.from(boolean.class, true));
                assertFalse(AutoBitrateChoice.isOn(activity, "pc"));
                assertEquals(com.limelight.preferences.AutoBitrateChoice.PC, AutoBitrateChoice.forPc(activity, "pc"));
                assertTrue(AutoBitrateChoice.isOn(activity, "other"));
                ReflectionHelpers.callInstanceMethod(activity.adaptation, "setAdaptiveBitrateEnabled",
                        ReflectionHelpers.ClassParameter.from(boolean.class, true),
                        ReflectionHelpers.ClassParameter.from(boolean.class, true));
                awaitBitrateRequest(activity);
                assertTrue(AutoBitrateChoice.isOn(activity, "pc"));
            } finally {
                ReflectionHelpers.callInstanceMethod(activity.adaptation, "setAdaptiveBitrateEnabled",
                        ReflectionHelpers.ClassParameter.from(boolean.class, false),
                        ReflectionHelpers.ClassParameter.from(boolean.class, false));
                android.preference.PreferenceManager.getDefaultSharedPreferences(activity).edit().clear().commit();
                activity.getSharedPreferences(com.limelight.preferences.AutoBitrateChoice.PC_STORE, Context.MODE_PRIVATE).edit().clear().commit();
            }
        }
    }

    @Test
    public void theStreamStartsWithAutomaticBitrateFromThisPcsChoiceElseTheSettingsSwitch() {
        for (boolean pyroWave : new boolean[] {false, true}) {
            Game activity = Robolectric.buildActivity(Game.class).get();
            activity.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", true);
            com.limelight.binding.video.MediaCodecDecoderRenderer renderer =
                    new com.limelight.binding.video.MediaCodecDecoderRenderer(activity, prefs, null, 0,
                            false, false, "", null);
            ReflectionHelpers.setField(renderer, "videoFormat", pyroWave ?
                    com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_PYROWAVE :
                    com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H264);
            RetryConnection connection = new RetryConnection();
            com.limelight.nvstream.http.ComputerDetails details = connection.getHostDetails();
            details.caps = com.limelight.nvstream.http.TestHosts.rubylight();
            details.permission = com.limelight.nvstream.http.ComputerDetails.PERMISSION_VIEW |
                    com.limelight.nvstream.http.ComputerDetails.PERMISSION_LAUNCH;
            details.encoderBitrateSupported = true;
            ReflectionHelpers.setField(activity, "app", new com.limelight.nvstream.http.NvApp());
            ReflectionHelpers.setField(activity, "conn", connection);
            ReflectionHelpers.setField(activity, "decoderRenderer", renderer);
            android.content.SharedPreferences own =
                    activity.getSharedPreferences(com.limelight.preferences.AutoBitrateChoice.PC_STORE, Context.MODE_PRIVATE);
            android.content.SharedPreferences settings =
                    android.preference.PreferenceManager.getDefaultSharedPreferences(activity);
            try {
                assertFalse("off by default", activity.adaptation.autoBitrateAtStart());
                settings.edit().putString(com.limelight.preferences.AutoBitrateChoice.SETTINGS_KEY, com.limelight.preferences.AutoBitrateChoice.SOONER).commit();
                assertTrue("the Settings value is the default", activity.adaptation.autoBitrateAtStart());
                // This PC chose The PC decides in the stream menu.
                own.edit().putString("pc", com.limelight.preferences.AutoBitrateChoice.PC).commit();
                assertFalse("the PC's own choice wins", activity.adaptation.autoBitrateAtStart());
                own.edit().clear().commit();
                assertTrue(activity.adaptation.autoBitrateAtStart());
                // A host without runtime bitrate support never starts it.
                details.encoderBitrateSupported = false;
                assertFalse(activity.adaptation.autoBitrateAtStart());
            } finally {
                settings.edit().clear().commit();
                own.edit().clear().commit();
            }
        }
    }

    @Test
    public void aManualBitrateStopsAutomaticBitrateForTheSessionButKeepsTheChoice() throws Exception {
        Game activity = Robolectric.buildActivity(Game.class).get();
        activity.setTheme(com.limelight.R.style.AppTheme);
        activity.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.bitrate = 20000;
        ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", true);
        com.limelight.binding.video.MediaCodecDecoderRenderer renderer =
                new com.limelight.binding.video.MediaCodecDecoderRenderer(activity, prefs, null, 0,
                        false, false, "", null);
        ReflectionHelpers.setField(renderer, "videoFormat", com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H264);
        RetryConnection connection = new RetryConnection();
        connection.fail = false;
        ReflectionHelpers.setField(activity, "decoderRenderer", renderer);
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        ReflectionHelpers.setField(activity, "conn", connection);
        ReflectionHelpers.setField(activity, "connected", true);
        ReflectionHelpers.setField(activity, "foreground", true);
        ReflectionHelpers.setField(activity, "adaptiveBitrate",
                new com.limelight.nvstream.AdaptiveBitrateController(20000, 20000, 60, 0));
        android.content.SharedPreferences settings =
                android.preference.PreferenceManager.getDefaultSharedPreferences(activity);
        settings.edit().putString(com.limelight.preferences.AutoBitrateChoice.SETTINGS_KEY, com.limelight.preferences.AutoBitrateChoice.SOONER).commit();
        ReflectionHelpers.callInstanceMethod(activity.adaptation, "showBitrateDialog");
        androidx.appcompat.app.AlertDialog dialog = ReflectionHelpers.getField(activity, "streamMenu");
        try {
            java.util.ArrayDeque<View> views = new java.util.ArrayDeque<>();
            views.add(dialog.getWindow().getDecorView());
            android.widget.EditText input = null;
            while (!views.isEmpty() && input == null) {
                View view = views.remove();
                if (view instanceof android.widget.EditText) {
                    input = (android.widget.EditText) view;
                } else if (view instanceof android.view.ViewGroup) {
                    android.view.ViewGroup group = (android.view.ViewGroup) view;
                    for (int i = 0; i < group.getChildCount(); i++) views.add(group.getChildAt(i));
                }
            }
            assertNotNull(input);
            input.setText("30");
            dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            awaitBitrateRequest(activity);
            assertEquals(30000, connection.lastWrite);
            assertNull("automatic bitrate stops for this session", ReflectionHelpers.getField(activity, "adaptiveBitrate"));
            assertTrue("the choice stays on", AutoBitrateChoice.isOn(activity, "pc"));
        } finally {
            dialog.dismiss();
            settings.edit().clear().commit();
            activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    @Test
    public void autoBitrateStopsClaimingWhenTheHostNeverReportsItsEncoderBudget() throws Exception {
        for (boolean supported : new boolean[] {true, false}) {
            Game activity = Robolectric.buildActivity(Game.class).get();
            activity.setIntent(new Intent().putExtra(Game.EXTRA_PC_UUID, "pc"));
            activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).edit().putBoolean("pc", true).commit();
            RetryConnection connection = new RetryConnection();
            connection.fail = false;
            // The host answers, but reports encoder bitrate 0 (or no runtime bitrate support at all).
            connection.details.encoderBitrateSupported = supported;
            ReflectionHelpers.setField(activity, "adaptiveBitrate",
                    new com.limelight.nvstream.AdaptiveBitrateController(0, 0, 60, 0));
            ReflectionHelpers.setField(activity, "streamFps", 60);
            ReflectionHelpers.setField(activity, "conn", connection);
            ReflectionHelpers.setField(activity, "connected", true);
            android.os.Handler handler = ReflectionHelpers.getField(activity, "bitrateHandler");
            Runnable update = ReflectionHelpers.getField(activity, "updateBitrate");
            try {
                ReflectionHelpers.callInstanceMethod(activity.adaptation, "applyAdaptiveBitrate",
                        ReflectionHelpers.ClassParameter.from(int.class, 0));
                awaitBitrateRequest(activity);
                handler.postDelayed(update, 1000);
                // Five minutes of the stream's 1 s bitrate timer.
                for (int second = 0; second < 300; second++) {
                    org.robolectric.Shadows.shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(1));
                    awaitBitrateRequest(activity);
                }
                assertNull("Auto bitrate gives up for this stream", ReflectionHelpers.getField(activity, "adaptiveBitrate"));
                assertTrue("supported " + supported + ": " + connection.reads + " claims",
                        supported ? connection.reads <= 10 : connection.reads == 1);
                assertEquals("The host's bitrate is never changed", 0, connection.writes);
                assertTrue("The PC's saved choice stays the person's own",
                        activity.getSharedPreferences("AdaptiveBitrate", Context.MODE_PRIVATE).getBoolean("pc", false));
            } finally {
                handler.removeCallbacks(update);
            }
        }
    }

    private static class RetryConnection extends com.limelight.nvstream.NvConnection {
        boolean fail = true;
        int writes;
        int lastWrite;
        int reads;
        final com.limelight.nvstream.http.ComputerDetails details = new com.limelight.nvstream.http.ComputerDetails();
        RetryConnection() {
            super(null, new com.limelight.nvstream.http.ComputerDetails.AddressTuple("127.0.0.1", 47989),
                    47984, "test", new com.limelight.nvstream.StreamConfiguration.Builder().build(), null, null);
        }
        @Override public int setBitrate(int bitrate) throws java.io.IOException {
            writes++;
            lastWrite = bitrate;
            if (fail) throw new java.io.IOException("temporary failure");
            return bitrate;
        }
        @Override public com.limelight.nvstream.http.ComputerDetails refreshHostDetails() throws java.io.IOException {
            reads++;
            if (fail) throw new java.io.IOException("temporary failure");
            return details;
        }
    }

    @Test
    @Config(qualifiers = "sw600dp-w1000dp-h800dp")
    public void largeWindowsDoNotForceTheDisplayIntoLandscape() {
        Game activity = Robolectric.buildActivity(Game.class).get();
        ReflectionHelpers.callInstanceMethod(activity.videoOutput, "setPreferredOrientationForCurrentDisplay");
        assertEquals(android.content.pm.ActivityInfo.SCREEN_ORIENTATION_FULL_USER, activity.getRequestedOrientation());
    }

    /**
     * On a squarish phone a custom size keeps the shape it was asked in, as before, although it no longer follows the
     * screen during the stream; a preset may turn with the phone.
     */
    @Test
    @Config(qualifiers = "w520dp-h480dp-land-mdpi", shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
            instrumentedPackages = "com.limelight.nvstream.jni")
    public void onASquarishScreenACustomSizeKeepsItsShape() {
        Context context = org.robolectric.RuntimeEnvironment.getApplication();
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        String[][] cases = {{"1600x900", "" + android.content.pm.ActivityInfo.SCREEN_ORIENTATION_USER_LANDSCAPE},
                {"900x1200", "" + android.content.pm.ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT},
                {"1280x720", "" + android.content.pm.ActivityInfo.SCREEN_ORIENTATION_FULL_USER}};
        try {
            for (String[] stream : cases) {
                prefs.edit().putInt(preferenceKey("PREFS_VERSION_PREF_STRING"),
                                ReflectionHelpers.getStaticField(PreferenceConfiguration.class, "PROFILE_NATIVE_VERSION"))
                        .putString(preferenceKey("RESOLUTION_PREF_STRING"), stream[0])
                        .putBoolean(preferenceKey("RESOLUTION_FOLLOWS_SCREEN_PREF_STRING"), false)
                        .putBoolean(preferenceKey("ONSCREEN_CONTROLLER_PREF_STRING"), false).commit();
                Intent intent = new Intent(context, Game.class).putExtra(Game.EXTRA_HOST, "192.0.2.1")
                        .putExtra(Game.EXTRA_UNIQUEID, "device").putExtra(Game.EXTRA_APP_ID, 11);
                Game activity = Robolectric.buildActivity(Game.class, intent).create().get();
                assertFalse(stream[0], ReflectionHelpers.<Boolean>getField(activity, "nativeResolutionStream"));
                assertEquals(stream[0], Integer.parseInt(stream[1]), activity.getRequestedOrientation());
                activity.finish();
            }
        } finally {
            prefs.edit().clear().commit();
        }
    }

    private static String preferenceKey(String constant) {
        return ReflectionHelpers.getStaticField(PreferenceConfiguration.class, constant);
    }

    @Test
    public void offUsesStreamSizedCompositorBuffersWithoutLosingLetterboxing() {
        Game activity = Robolectric.buildActivity(Game.class).get();
        for (UpscalingPolicy.Mode mode : UpscalingPolicy.Mode.values()) {
            for (boolean stretch : new boolean[] {false, true}) {
                PreferenceConfiguration prefs = new PreferenceConfiguration();
                prefs.width = 1280;
                prefs.height = 720;
                prefs.fps = 60;
                prefs.upscalingMode = mode;
                prefs.setVideoScaling(stretch ? VideoScaling.STRETCH : VideoScaling.FIT);
                int[] bufferSize = new int[2];
                SurfaceHolder holder = new org.robolectric.shadows.ShadowSurfaceView.FakeSurfaceHolder() {
                    @Override public void setFixedSize(int width, int height) {
                        bufferSize[0] = width;
                        bufferSize[1] = height;
                    }
                };
                StreamView view = new StreamView(activity) {
                    @Override public SurfaceHolder getHolder() { return holder; }
                };
                ReflectionHelpers.setField(activity, "prefConfig", prefs);
                ReflectionHelpers.setField(activity, "streamView", view);
                ReflectionHelpers.setField(activity, "renderView", view);
                ReflectionHelpers.callInstanceMethod(activity.videoOutput, "prepareDisplayForRendering");
                assertArrayEquals(mode == UpscalingPolicy.Mode.OFF ? new int[] {1280, 720} : new int[2],
                        bufferSize);
                view.measure(View.MeasureSpec.makeMeasureSpec(2400, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
                assertEquals(stretch ? 2400 : 1920, view.getMeasuredWidth());
                assertEquals(1080, view.getMeasuredHeight());
            }
        }
    }

    @Test
    public void aNewLaunchIntentReplacesTheExistingSingleTaskStream() {
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class).create();
        Intent nextStream = new Intent(controller.get(), Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.2")
                .putExtra(Game.EXTRA_APP_ID, 42);
        try {
            controller.newIntent(nextStream);
            Intent launched = org.robolectric.Shadows.shadowOf(controller.get()).getNextStartedActivity();
            assertNotNull(launched);
            assertEquals("192.0.2.2", launched.getStringExtra(Game.EXTRA_HOST));
            assertEquals(42, launched.getIntExtra(Game.EXTRA_APP_ID, 0));
            assertEquals("full screen keeps finishing first into a task of its own", 0,
                    launched.getFlags() & Intent.FLAG_ACTIVITY_CLEAR_TASK);
            assertTrue(controller.get().isFinishing());
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void inSplitScreenANewLaunchReplacesAStreamAloneInItsTaskInThatTask() {
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class).create();
        org.robolectric.Shadows.shadowOf(controller.get()).setIsTaskRoot(true);
        org.robolectric.Shadows.shadowOf(controller.get()).setInMultiWindowMode(true);
        Intent nextStream = new Intent(controller.get(), Game.class).putExtra(Game.EXTRA_APP_ID, 42);
        try {
            controller.newIntent(nextStream);
            Intent launched = org.robolectric.Shadows.shadowOf(controller.get()).getNextStartedActivity();
            assertEquals(42, launched.getIntExtra(Game.EXTRA_APP_ID, 0));
            int inPlace = Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK;
            assertEquals(inPlace, launched.getFlags() & inPlace);
            assertTrue(controller.get().isFinishing());
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void aStreamStartedInPlaceKeepsNoClearTaskForTheStartsItMakes() {
        Intent start = new Intent(org.robolectric.RuntimeEnvironment.getApplication(), Game.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class, start).create();
        try {
            int flags = controller.get().getIntent().getFlags();
            assertEquals(0, flags & Intent.FLAG_ACTIVITY_CLEAR_TASK);
            assertEquals(Intent.FLAG_ACTIVITY_NEW_TASK, flags & Intent.FLAG_ACTIVITY_NEW_TASK);
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void stoppingAStreamReleasesPowerLocksBeforeTheErrorDialogIsClosed() {
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class).create();
        Game activity = controller.get();
        WifiManager wifi = (WifiManager) activity.getApplicationContext().getSystemService(Context.WIFI_SERVICE);
        WifiManager.WifiLock highPerf = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "test-high");
        WifiManager.WifiLock lowLatency = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "test-low");
        highPerf.acquire();
        lowLatency.acquire();
        ReflectionHelpers.setField(activity, "highPerfWifiLock", highPerf);
        ReflectionHelpers.setField(activity, "lowLatencyWifiLock", lowLatency);
        activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        try {
            ReflectionHelpers.callInstanceMethod(activity.streamConnection, "stopConnection");
            assertFalse(highPerf.isHeld());
            assertFalse(lowLatency.isHeld());
            assertEquals(0, activity.getWindow().getAttributes().flags & WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            ReflectionHelpers.callInstanceMethod(activity.streamConnection, "stopConnection");
        } finally {
            controller.destroy();
        }
    }

    /** AAU-16: onCreate skips redundant warmUpAsync background thread right before synchronous MediaCodecHelper.initialize. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void onCreateInitializesMediaCodecHelperWithoutRedundantWarmUpThread() {
        boolean prevInitialized = ReflectionHelpers.getStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized");
        java.util.concurrent.atomic.AtomicBoolean warmingUp =
                ReflectionHelpers.getStaticField(com.limelight.binding.video.MediaCodecHelper.class, "warmingUp");
        boolean prevWarming = warmingUp.get();
        ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", false);
        warmingUp.set(false);
        ActivityController<Game> controller = null;
        try {
            Intent intent = new Intent(org.robolectric.RuntimeEnvironment.getApplication(), Game.class)
                    .putExtra(Game.EXTRA_HOST, "192.0.2.1")
                    .putExtra(Game.EXTRA_UNIQUEID, "device")
                    .putExtra(Game.EXTRA_PC_UUID, "pc")
                    .putExtra(Game.EXTRA_APP_ID, 7);
            controller = Robolectric.buildActivity(Game.class, intent).create();
            assertTrue("initialize ran synchronously during setup",
                    ReflectionHelpers.getStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized"));
            assertFalse("warmUpAsync must not race initialize inside onCreate", warmingUp.get());
        } finally {
            if (controller != null) controller.destroy();
            ReflectionHelpers.setStaticField(com.limelight.binding.video.MediaCodecHelper.class, "initialized", prevInitialized);
            warmingUp.set(prevWarming);
        }
    }

    /** AAU-21: onDestroy clears call mic tracking without unmuting the microphone after stopConnection(). */
    @Test
    public void destroyStopsCallAudioWatchWithoutUnmutingMicrophone() {
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class).create();
        Game activity = controller.get();
        final int[] unmuteCalls = {0};
        com.limelight.nvstream.NvConnection conn = new com.limelight.nvstream.NvConnection(null,
                new com.limelight.nvstream.http.ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                new com.limelight.nvstream.StreamConfiguration.Builder().build(), null, null) {
            @Override public void stop() {}
            @Override public boolean isMicrophoneMuted() { return true; }
            @Override public void setMicrophoneMuted(boolean muted) { if (!muted) unmuteCalls[0]++; }
        };
        ReflectionHelpers.setField(activity, "conn", conn);
        ReflectionHelpers.setField(activity, "connected", true);
        ReflectionHelpers.setField(activity.lifecycle, "mutedMicForCall", true);
        try {
            controller.destroy();
            assertEquals("onDestroy must not unmute mic after stopping stream", 0, unmuteCalls[0]);
            assertFalse(ReflectionHelpers.getField(activity.lifecycle, "mutedMicForCall"));
        } finally {
            ReflectionHelpers.setField(activity, "conn", null);
        }
    }

    /** A stream that starts while a call is on: the call's end restores the session's own choice. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aStreamStartedDuringACallIsMutedUntilTheCallEnds() {
        Context context = org.robolectric.RuntimeEnvironment.getApplication();
        AudioManager audio = context.getSystemService(AudioManager.class);
        for (boolean mutedByUser : new boolean[] {false, true}) {
            audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
            ActivityController<Game> controller = openedStream(mutedByUser);
            Game activity = controller.get();
            try {
                assertNotNull("the screen got as far as its connection", activity.conn);
                assertTrue("during the call", activity.conn.isMicrophoneMuted());
                ReflectionHelpers.callInstanceMethod(activity.lifecycle, "onCallMode",
                        ReflectionHelpers.ClassParameter.from(int.class, AudioManager.MODE_NORMAL));
                assertEquals("after the call", mutedByUser, activity.conn.isMicrophoneMuted());
            } finally {
                audio.setMode(AudioManager.MODE_NORMAL);
                controller.destroy();
            }
        }
    }

    /** The PC muted a controller's microphone and the controller left: the end of a call must not open this device's. */
    @Test
    public void aCallsEndLeavesTheMuteOfAControllerThatLeft() {
        for (boolean left : new boolean[] {false, true}) {
            Game activity = Robolectric.buildActivity(Game.class).get();
            GameRecoveryTestSupport.MuteConnection connection = new GameRecoveryTestSupport.MuteConnection();
            ReflectionHelpers.setField(activity, "conn", connection);
            ReflectionHelpers.callInstanceMethod(activity.lifecycle, "onCallMode",
                    ReflectionHelpers.ClassParameter.from(int.class, AudioManager.MODE_IN_CALL));
            Object pad = new Object();
            connection.controllerMicrophoneState(pad, false, false, left);
            connection.releaseControllerMicrophone(pad);
            ReflectionHelpers.callInstanceMethod(activity.lifecycle, "onCallMode",
                    ReflectionHelpers.ClassParameter.from(int.class, AudioManager.MODE_NORMAL));
            assertEquals(left, connection.isMicrophoneMuted());
            connection.setMicrophoneMuted(false);
            assertFalse("someone unmuted", connection.isMicrophoneMutedByController());
        }
    }

    /** A reconnect during a call: the old screen is destroyed after the new one silenced the sound for the call. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aReplacedStreamLeavesTheSoundToItsSuccessor() throws Exception {
        AudioManager audio = org.robolectric.RuntimeEnvironment.getApplication().getSystemService(AudioManager.class);
        audio.setMode(AudioManager.MODE_IN_CALL);
        try {
            ActivityController<Game> replaced = openedStream(false);
            ActivityController<Game> successor = openedStream(false);
            assertTrue(ReflectionHelpers.<Boolean>getField(successor.get().lifecycle, "backgroundMuted"));
            replaced.destroy();
            assertTrue("the old screen gave no sound back",
                    ReflectionHelpers.<Boolean>getField(replaced.get().lifecycle, "backgroundMuted"));
            successor.destroy();
            // After a call the sound waits for the stream's end, which a thread of its own brings.
            Thread stopping = successor.get().connectionStopThread;
            if (stopping != null) stopping.join();
            org.robolectric.shadows.ShadowLooper.idleMainLooper(1, java.util.concurrent.TimeUnit.SECONDS);
            assertFalse("the last one does",
                    ReflectionHelpers.<Boolean>getField(successor.get().lifecycle, "backgroundMuted"));
        } finally {
            audio.setMode(AudioManager.MODE_NORMAL);
        }
    }

    /** The stream plays on while a controller or a USB device is still being released. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aStreamLeftDuringACallStaysSilentUntilItHasEnded() throws Exception {
        AudioManager audio = org.robolectric.RuntimeEnvironment.getApplication().getSystemService(AudioManager.class);
        audio.setMode(AudioManager.MODE_IN_CALL);
        java.util.concurrent.CountDownLatch released = new java.util.concurrent.CountDownLatch(1);
        try {
            ActivityController<Game> controller = openedStream(false);
            Thread stopping = new Thread(() -> {
                try {
                    released.await();
                } catch (InterruptedException ignored) {
                }
            });
            stopping.start();
            controller.get().connectionStopThread = stopping;
            controller.destroy();
            org.robolectric.shadows.ShadowLooper.idleMainLooper(1, java.util.concurrent.TimeUnit.SECONDS);
            assertTrue("the call hears nothing of the game", GameLifecycle.engineMuted);
            released.countDown();
            stopping.join();
            org.robolectric.shadows.ShadowLooper.idleMainLooper(1, java.util.concurrent.TimeUnit.SECONDS);
            assertFalse("the next stream has its sound", GameLifecycle.engineMuted);
        } finally {
            released.countDown();
            audio.setMode(AudioManager.MODE_NORMAL);
        }
    }

    /** The old screen checks once a second, and the reconnect came sooner. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aStreamAfterACallThatJustEndedHasItsSoundBack() {
        AudioManager audio = org.robolectric.RuntimeEnvironment.getApplication().getSystemService(AudioManager.class);
        audio.setMode(AudioManager.MODE_IN_CALL);
        try {
            ActivityController<Game> replaced = openedStream(false);
            assertTrue(GameLifecycle.engineMuted);
            audio.setMode(AudioManager.MODE_NORMAL);
            ActivityController<Game> successor = openedStream(false);
            assertFalse(GameLifecycle.engineMuted);
            replaced.destroy();
            successor.destroy();
        } finally {
            audio.setMode(AudioManager.MODE_NORMAL);
        }
    }

    /** Android destroys the old screen late; until then it hears of calls and of losing the front as before. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aReplacedStreamNoLongerSilencesItsSuccessor() {
        ActivityController<Game> replaced = openedStream(false);
        ActivityController<Game> successor = openedStream(false);
        replaced.get().prefConfig.muteOnFocusLoss = true;
        replaced.get().lifecycle.followFocusForAudio(false);
        assertFalse(ReflectionHelpers.<Boolean>getField(replaced.get().lifecycle, "backgroundMuted"));
        successor.get().prefConfig.muteOnFocusLoss = true;
        successor.get().lifecycle.followFocusForAudio(false);
        assertTrue("the new one does", ReflectionHelpers.<Boolean>getField(successor.get().lifecycle, "backgroundMuted"));
        replaced.destroy();
        successor.destroy();
        assertFalse(ReflectionHelpers.<Boolean>getField(successor.get().lifecycle, "backgroundMuted"));
    }

    /** The marker by which the next start of the app counts a crash as one of the decoder's. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aReplacedStreamLeavesTheCrashMarkerToItsSuccessor() throws Exception {
        SharedPreferences tombstone = org.robolectric.RuntimeEnvironment.getApplication()
                .getSharedPreferences("DecoderTombstone", 0);
        ActivityController<Game> replaced = openedStream(false);
        Runnable cancelled = replaced.get().streamConnection.markVideoActive();
        assertFalse("only the worker writes the marker", tombstone.getBoolean("StreamActive", false));
        Thread worker = new Thread(replaced.get().streamConnection.markVideoActive());
        worker.start();
        worker.join();
        assertTrue(tombstone.getBoolean("StreamActive", false));
        ActivityController<Game> successor = openedStream(false);
        successor.get().streamConnection.markVideoActive().run();
        replaced.destroy();
        assertTrue("the new stream's decoder can still crash", tombstone.getBoolean("StreamActive", false));
        successor.destroy();
        cancelled.run();
        assertFalse(tombstone.getBoolean("StreamActive", false));
    }

    /** Measuring the decoders beside a stream would make both slower. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void theDecoderBenchmarkWaitsForTheLastStream() {
        // Another test's stream screen counts until the garbage collector takes it.
        ReflectionHelpers.<java.util.Set<?>>getStaticField(
                com.limelight.binding.video.DecoderBenchmark.class, "streams").clear();
        ActivityController<Game> replaced = openedStream(false);
        ActivityController<Game> successor = openedStream(false);
        assertTrue(com.limelight.binding.video.DecoderBenchmark.isStreamActive());
        replaced.destroy();
        assertTrue("the new stream still runs", com.limelight.binding.video.DecoderBenchmark.isStreamActive());
        successor.destroy();
        assertFalse(com.limelight.binding.video.DecoderBenchmark.isStreamActive());
    }

    /** The real stream screen through its onCreate, which opens its connection. */
    private static ActivityController<Game> openedStream(boolean microphoneMuted) {
        // Robolectric answers a binding without a binder, which Android never does: no controller service runs here.
        Application app = org.robolectric.RuntimeEnvironment.getApplication();
        org.robolectric.Shadows.shadowOf(app).declareComponentUnbindable(new ComponentName(app, UsbDriverService.class));
        org.robolectric.Shadows.shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        Intent intent = new Intent(org.robolectric.RuntimeEnvironment.getApplication(), Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1")
                .putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc")
                .putExtra(Game.EXTRA_APP_ID, 7)
                .putExtra(Game.EXTRA_MICROPHONE_MUTED, microphoneMuted);
        return Robolectric.buildActivity(Game.class, intent).create();
    }

    /** AAU-25: overlay touch passthrough on concrete Game preserves stream offsets without cloning MotionEvents. */
    @Test
    public void concreteGameOverlayTouchRoutesRelativeToStreamView() {
        ActivityController<Game> controller = Robolectric.buildActivity(Game.class).create();
        Game activity = controller.get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.touchscreenTrackpad = false;
        ReflectionHelpers.setField(activity, "prefConfig", prefs);
        ReflectionHelpers.setField(activity, "grabbedInput", true);
        ReflectionHelpers.setField(activity, "connected", true);
        ReflectionHelpers.setField(activity, "foreground", true);
        final int[] downCoords = { -1, -1 };
        com.limelight.nvstream.NvConnection conn = new com.limelight.nvstream.NvConnection(null,
                new com.limelight.nvstream.http.ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                new com.limelight.nvstream.StreamConfiguration.Builder().build(), null, null) {
            @Override public boolean canSendInput() { return true; }
            @Override public void sendMousePosition(short x, short y, short refWidth, short refHeight) {
                downCoords[0] = x;
                downCoords[1] = y;
            }
            @Override public void sendMouseButtonDown(byte mouseButton) {}
        };
        ReflectionHelpers.setField(activity, "conn", conn);
        com.limelight.ui.StreamView stream = new com.limelight.ui.StreamView(activity);
        stream.layout(100, 50, 900, 550);
        View overlay = new View(activity);
        overlay.layout(0, 0, 1000, 600);
        ReflectionHelpers.setField(activity, "streamView", stream);
        ReflectionHelpers.callInstanceMethod(activity.touchInput, "initializeTouchContexts");
        android.view.MotionEvent down = android.view.MotionEvent.obtain(0, 10, android.view.MotionEvent.ACTION_DOWN, 250f, 150f, 0);
        android.view.MotionEvent up = android.view.MotionEvent.obtain(0, 20, android.view.MotionEvent.ACTION_UP, 250f, 150f, 0);
        down.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
        up.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
        try {
            activity.touchInput.onOverlayTouch(overlay, down);
            activity.touchInput.onOverlayTouch(overlay, up);
            assertEquals(150, downCoords[0]);
            assertEquals(100, downCoords[1]);
            assertEquals(250f, down.getX(), 0f);
            assertEquals(150f, down.getY(), 0f);
        } finally {
            down.recycle();
            up.recycle();
            controller.destroy();
        }
    }
}
