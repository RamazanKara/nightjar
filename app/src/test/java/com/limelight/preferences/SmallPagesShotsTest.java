package com.limelight.preferences;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;

import com.limelight.DvrClipsActivity;
import com.limelight.FolderBrowserActivity;
import com.limelight.HelpTopicsActivity;
import com.limelight.LatencyBenchmarkActivity;
import com.limelight.PcViewLifecycleTest;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.files.FileTransferActivity;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.ui.AppTheme;
import com.limelight.ui.ControllerLiveTest;
import com.limelight.ui.ControllerTestFromStudioTest;
import com.limelight.ui.ScreenShots;
import com.limelight.ui.TvScreensPreviewTest;
import com.limelight.widget.PcWidgetProvider;
import com.limelight.widget.WidgetConfigurationActivity;

import org.junit.Assume;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.assertEquals;

/**
 * Draws the pages under Settings that the demo launcher cannot open. DesignShotsTest's scenes.txt holds its lines as comments:
 * {@code #page name device page=hotkeys look=day font=1.3 lang=de}.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class SmallPagesShotsTest {
    private static final String PC = "shots-pc";

    @Test public void pages() throws Exception {
        draw(false);
    }

    /** From Android 12 on Robolectric has no answer to what a connected controller's motors, lights and sensors are. */
    @Config(sdk = 29)
    @Test public void pagesWithAController() throws Exception {
        org.robolectric.shadows.ShadowChoreographer.setPaused(true);
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16));
        draw(true);
    }

    private static void draw(boolean controller) throws Exception {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        Assume.assumeTrue("previews are an explicitly requested local capture", output != null && !output.isBlank());
        File list = new File(output, "scenes.txt");
        Assume.assumeTrue("no scenes.txt", list.isFile());
        // The app leaves its own typeface out under Robolectric. Here it is what the picture is for.
        ReflectionHelpers.setStaticField(Build.class, "FINGERPRINT", "shots");
        int failed = 0;
        try (java.io.PrintStream log = new java.io.PrintStream(new File(output, controller ? "pages-controller.log" : "pages.log"))) {
            for (String line : Files.readAllLines(list.toPath())) {
                if (!line.startsWith("#page ") || line.contains(" page=testing") != controller) continue;
                try {
                    shoot(line.substring(6).trim(), new File(output));
                    log.println("PAGE " + line);
                } catch (Throwable t) {
                    failed++;
                    log.println("PAGE FAILED " + line + ": " + t);
                    t.printStackTrace(log);
                }
            }
        }
        assertEquals("scenes failed, see pages.log", 0, failed);
    }

    private static String device(String name) {
        switch (name) {
            case "phone": return "w412dp-h915dp-port-%s-xhdpi";
            case "phone393": return "w393dp-h852dp-port-%s-xhdpi";
            case "phoneland": return "w915dp-h412dp-land-%s-xhdpi";
            case "handheld": return "w853dp-h480dp-land-%s-xhdpi";
            case "tablet": return "w1280dp-h800dp-land-%s-xhdpi";
            case "tv": return "w960dp-h540dp-land-television-%s-xhdpi";
            default: throw new IllegalArgumentException(name);
        }
    }

    private static void shoot(String line, File directory) throws Exception {
        String[] parts = line.split("\\s+");
        Map<String, String> keys = new HashMap<>();
        for (int i = 2; i < parts.length; i++) keys.put(parts[i].substring(0, parts[i].indexOf('=')), parts[i].substring(parts[i].indexOf('=') + 1));
        String look = keys.getOrDefault("look", "dark");
        RuntimeEnvironment.setQualifiers(keys.getOrDefault("lang", "en-rUS") + "-"
                + String.format(device(parts[1]), "day".equals(look) ? "notnight" : "night"));
        RuntimeEnvironment.setFontScale(Float.parseFloat(keys.getOrDefault("font", "1")));
        Application app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit().clear().putBoolean(AppTheme.HIGH_CONTRAST, "hc".equals(look)).commit();
        android.util.DisplayMetrics size = app.getResources().getDisplayMetrics();
        File file = new File(directory, parts[0] + ".png");
        try (ActivityController<? extends Activity> controller = open(app, keys.get("page"))) {
            controller.setup().visible();
            Activity screen = controller.get();
            String page = keys.get("page");
            if ("widget".equals(page)) showWidget(screen);
            if ("testing".equals(page)) ControllerTestFromStudioTest.tryButtons(screen);
            if (page.startsWith("clips-")) com.limelight.ClipPages.fill((DvrClipsActivity) screen, page.endsWith("full"));
            if (page.startsWith("folders-")) com.limelight.FolderPages.fill((FolderBrowserActivity) screen, page.endsWith("full"));
            if (page.startsWith("files-")) com.limelight.files.FilePages.fill((FileTransferActivity) screen, page.endsWith("full"));
            if ("tv".equals(parts[1])) TvScreensPreviewTest.leaveTouchMode(screen);
            for (int i = 0; i < 10; i++) {
                ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
                Thread.sleep(20);
            }
            ScreenShots.capture(screen, size.widthPixels, size.heightPixels, file);
        }
    }

    private static ActivityController<? extends Activity> open(Application app, String page) {
        HostCapabilityCache.save(app, PC, TestHosts.rubylight());
        switch (page) {
            case "hotkeys": return Robolectric.buildActivity(StreamHotkeysActivity.class);
            case "shortcuts":
                KeyboardShortcuts.save(app, Arrays.asList(
                        new KeyboardShortcuts.Shortcut(UUID.randomUUID().toString(), "Desktop", KeyboardShortcuts.parseChord("WIN+D")),
                        new KeyboardShortcuts.Shortcut(UUID.randomUUID().toString(), "Task Manager", KeyboardShortcuts.parseChord("CTRL+SHIFT+ESC")),
                        new KeyboardShortcuts.Shortcut(UUID.randomUUID().toString(), "Screenshot", KeyboardShortcuts.parseChord("WIN+SHIFT+S"))));
                return Robolectric.buildActivity(KeyboardShortcutsActivity.class);
            case "gpu": return Robolectric.buildActivity(GpuDriverSettings.class);
            case "lut": return Robolectric.buildActivity(ColorLutSettings.class);
            case "mapping": return Robolectric.buildActivity(ControllerMappingActivity.class, new Intent()
                    .putExtra(ControllerMappingActivity.EXTRA_KEY, "shots").putExtra(ControllerMappingActivity.EXTRA_NAME, "Wireless Controller"));
            case "tester": return Robolectric.buildActivity(ControllerTestActivity.class);
            case "testing":
                ControllerLiveTest.register(app, 7, 0x054C);
                return Robolectric.buildActivity(ControllerTestActivity.class, ControllerTestActivity.testNow(app));
            case "studio": return Robolectric.buildActivity(StreamSettings.class,
                    new Intent().putExtra(StreamSettings.EXTRA_SECTION, StreamSettings.CONTROLLER_SECTION));
            case "stick": return Robolectric.buildActivity(StickCalibrationActivity.class);
            case "profiles":
                for (String old : StreamProfiles.load(app).names.keySet()) StreamProfiles.delete(app, old);
                StreamProfiles.setActive(app, StreamProfiles.create(app, "Travel", HostStreamProfile.deserialize("v2;hdr=true;pacing=balanced")));
                return Robolectric.buildActivity(StreamProfilesActivity.class);
            case "game":
                AppStreamSettings.save(app, PC, "game", 7, HostStreamProfile.deserialize("v2;bitrate=45000;hdr=false"));
                return Robolectric.buildActivity(HostStreamSettings.class,
                        HostStreamSettings.intentForGame(app, PC, "Studio PC", "game", 7, "Hollow Knight"));
            case "clips": return Robolectric.buildActivity(DvrClipsActivity.class,
                    new Intent().putExtra(DvrClipsActivity.EXTRA_PC_UUID, PC).putExtra(DvrClipsActivity.EXTRA_PC_NAME, "Studio PC"));
            case "clips-full": case "clips-empty": return open(app, "clips");
            case "folders": return Robolectric.buildActivity(FolderBrowserActivity.class,
                    new Intent().putExtra(FolderBrowserActivity.EXTRA_PC_UUID, PC).putExtra(FolderBrowserActivity.EXTRA_PC_NAME, "Studio PC"));
            case "folders-full": case "folders-empty": return open(app, "folders");
            case "files-full": case "files-empty": return open(app, "files");
            case "files": return Robolectric.buildActivity(FileTransferActivity.class, FileTransferActivity.forPc(app, PC));
            case "help": return Robolectric.buildActivity(HelpTopicsActivity.class);
            case "latency": return Robolectric.buildActivity(LatencyBenchmarkActivity.class);
            case "widget-config": return Robolectric.buildActivity(WidgetConfigurationActivity.class,
                    new Intent().putExtra(android.appwidget.AppWidgetManager.EXTRA_APPWIDGET_ID, 7));
            case "widget": return Robolectric.buildActivity(Activity.class);
            default: throw new IllegalArgumentException("no page " + page);
        }
    }

    /** The widget in its smallest and a roomy size, and one without a PC, on a plain wallpaper. */
    private static void showWidget(Activity screen) {
        FrameLayout wall = new FrameLayout(screen);
        wall.setBackgroundColor(0xFF6A7A8C);
        screen.setContentView(wall);
        float density = screen.getResources().getDisplayMetrics().density;
        PcWidgetProvider.WidgetConfig config = new PcWidgetProvider.WidgetConfig(7, PC, "Studio PC", "7", null, "Hollow Knight");
        int[][] places = {{250, 110, 60}, {340, 150, 200}, {250, 110, 380}};
        for (int i = 0; i < places.length; i++) {
            Context context = screen.getApplicationContext();
            View view = PcWidgetProvider.buildRemoteViews(context, 7, i == 2 ? null : config).apply(context, wall);
            FrameLayout.LayoutParams at = new FrameLayout.LayoutParams(Math.round(places[i][0] * density), Math.round(places[i][1] * density));
            at.topMargin = Math.round(places[i][2] * density);
            at.leftMargin = Math.round(24 * density);
            wall.addView(view, (ViewGroup.LayoutParams) at);
        }
    }
}
