package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.SharedPreferences;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Shader;
import android.os.Build;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.binding.input.HeldInputState;
import com.limelight.binding.input.pad.ModernController;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Assume;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Map;
import java.util.concurrent.TimeUnit;

/**
 * Draws what stands around and over a stream to PNGs, in the app's typeface. Set NIGHTJAR_PREVIEW_OUTPUT to a directory with a
 * scenes.txt that holds its lines as comments ({@code #overlay ...}), beside DesignShotsTest's. Each names states, devices, looks,
 * languages, font sizes and the picture behind, and gives one PNG for every combination:
 * {@code #overlay connecting,start phone,tv dark,day en,de 1,2 wide}. {@code nocontroller} is a TV's start without a controller. A state
 * {@code cc-picture} is that module of the Control Center, {@code cc-shortcuts} and {@code cc-overlay} are pages of it, and
 * {@code cc-problems}, {@code cc-call} and {@code cc-phonecall} are Quick with something to say. {@code stats-detailed} is that style of
 * the stats, {@code stats-access-warning} and {@code stats-access-ended} show a timed pairing,
 * {@code stats-dialog} what sets them up, {@code stats-call} a call's notice, and {@code wheel} the quick wheel.
 * {@code touch} is the on-screen controller. The picture {@code game} is the demo's Racing Game, for pictures meant to be shown:
 * the stats stand over it without a notice.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class)
public class OverlayShotsTest {
    private static final Map<String, String> DEVICES = Map.ofEntries(
            Map.entry("phone", "w412dp-h915dp-port-%s-xhdpi"), Map.entry("phone393", "w393dp-h852dp-port-%s-xhdpi"),
            Map.entry("small", "w360dp-h640dp-port-%s-xhdpi"), Map.entry("phoneland", "w915dp-h412dp-land-%s-xhdpi"),
            Map.entry("handheld", "w853dp-h480dp-land-%s-xhdpi"), Map.entry("low", "w640dp-h360dp-land-%s-xhdpi"),
            // A Galaxy Z Fold 7 opened, as in DesignShotsTest.
            Map.entry("foldopen", "w750dp-h832dp-port-%s-420dpi"), Map.entry("foldopenland", "w832dp-h750dp-land-%s-420dpi"),
            Map.entry("tablet", "w1280dp-h800dp-land-%s-xhdpi"), Map.entry("tabletport", "w800dp-h1280dp-port-%s-xhdpi"),
            Map.entry("tabletwide", "w960dp-h540dp-land-%s-xhdpi"), Map.entry("tv", "w960dp-h540dp-land-television-%s-xhdpi"));

    private File directory;
    private String art;

    @Test public void scenes() throws Exception {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        Assume.assumeTrue("previews are an explicitly requested local capture", output != null && !output.isBlank());
        directory = new File(output);
        File list = new File(directory, "scenes.txt");
        Assume.assumeTrue("no scenes.txt", list.isFile());
        String device = Build.FINGERPRINT;
        // The app leaves its own typeface out under Robolectric. Here it is what the picture is for.
        ReflectionHelpers.setStaticField(Build.class, "FINGERPRINT", "shots");
        int failed = 0;
        try (PrintStream log = new PrintStream(new File(directory, "overlay-shots.log"))) {
            for (String line : Files.readAllLines(list.toPath())) {
                if (!line.startsWith("#overlay ")) continue;
                String[] at = line.substring(9).trim().split("\\s+");
                for (String state : at[0].split(",")) for (String form : at[1].split(",")) for (String look : at[2].split(","))
                    for (String lang : at[3].split(",")) for (String font : at[4].split(",")) for (String behind : at[5].split(",")) {
                        String name = String.join("-", state, form, look, lang, font, behind);
                        try {
                            art = behind;
                            shoot(name, state, form, look, lang, Float.parseFloat(font));
                            log.println("SHOT " + name);
                        } catch (Throwable t) {
                            failed++;
                            log.println("FAILED " + name);
                            t.printStackTrace(log);
                        }
                    }
            }
        } finally {
            ReflectionHelpers.setStaticField(Build.class, "FINGERPRINT", device);
            InputSource.remember(InputSource.NONE);
            RuntimeEnvironment.setFontScale(1f);
        }
        assertEquals("see overlay-shots.log", 0, failed);
    }

    private void shoot(String name, String state, String form, String look, String lang, float font) throws Exception {
        RuntimeEnvironment.setQualifiers((lang.equals("en") ? "en-rUS" : lang) + "-"
                + String.format(DEVICES.get(form), look.equals("day") ? "notnight" : "night"));
        RuntimeEnvironment.setFontScale(font);
        SharedPreferences.Editor prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear()
                .putString(Motion.REDUCE_MOTION, Motion.REDUCE).putBoolean(AppTheme.HIGH_CONTRAST, look.equals("hc"));
        if (look.equals("oled")) prefs.putString(AppTheme.THEME, AppTheme.THEME_OLED_BLACK);
        prefs.commit();
        boolean pad = form.equals("handheld") || form.equals("low");
        InputSource.remember(form.equals("tv") ? InputSource.REMOTE : pad ? InputSource.PAD : InputSource.NONE);
        try (var controller = Robolectric.buildActivity(ConnectingScreenTest.Stream.class).setup().visible()) {
            if (state.equals("touch")) touch(controller.get(), name);
            else if (state.startsWith("stats-") || state.equals("wheel")) stats(controller.get(), name, state, form);
            else if (state.startsWith("cc-")) controlCenter(controller.get(), name, state.substring(3), pad);
            else connecting(controller.get(), name, state);
        }
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
    }

    private Bitmap cover(Activity activity) throws Exception {
        if (art.equals("none")) return null;
        if (!art.equals("cover")) return behind(1280, 720);
        try (var in = activity.getAssets().open("demo/art/2.jpg")) {
            return BitmapFactory.decodeStream(in);
        }
    }

    /** A landscape with a low sun, or the two worst pictures: all white and all black. */
    private Bitmap behind(int w, int h) throws Exception {
        Bitmap out = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(out);
        if (art.equals("white") || art.equals("black")) {
            canvas.drawColor(art.equals("white") ? 0xFFFFFFFF : 0xFF000000);
            return out;
        }
        if (art.equals("game")) {
            Bitmap still;
            try (var in = RuntimeEnvironment.getApplication().getAssets().open("demo/wide/2.jpg")) {
                still = BitmapFactory.decodeStream(in);
            }
            float scale = Math.max((float) w / still.getWidth(), (float) h / still.getHeight());
            canvas.translate((w - still.getWidth() * scale) * .62f, (h - still.getHeight() * scale) / 2);
            canvas.scale(scale, scale);
            canvas.drawBitmap(still, 0, 0, new Paint(Paint.FILTER_BITMAP_FLAG));
            return out;
        }
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        paint.setShader(new LinearGradient(0, 0, 0, h, new int[] {0xFF27303F, 0xFF8C6A5E, 0xFFF2A65A, 0xFF3A2A28}, null, Shader.TileMode.CLAMP));
        canvas.drawRect(0, 0, w, h, paint);
        paint.setShader(null);
        paint.setColor(0xFFFFE3A8);
        canvas.drawCircle(w * .82f, h * .30f, h * .07f, paint);
        int[] ridges = {0xFF6B5560, 0xFF453C49, 0xFF211E27};
        for (int r = 0; r < ridges.length; r++) {
            Path ridge = new Path();
            ridge.moveTo(0, h);
            for (int i = 0; i <= 12; i++) {
                double wave = Math.sin(i * 1.7 + r * 2.1) * .07 + Math.sin(i * .9 + r) * .06;
                ridge.lineTo(w * i / 12f, (float) (h * (.48 + r * .15 + wave)));
            }
            ridge.lineTo(w, h);
            ridge.close();
            paint.setColor(ridges[r]);
            canvas.drawPath(ridge, paint);
        }
        paint.setColor(0xFFA3142F);
        canvas.drawRoundRect(w * .52f, h * .62f, w * .90f, h * .80f, h * .06f, h * .06f, paint);
        return out;
    }

    /** The way to the menu with what the scene has in the hand. */
    private static String menuHint(Activity activity) {
        return StreamMenuHint.inHand(activity, InputSource.last(), InputSource.last() == InputSource.PAD,
                com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO, "off");
    }

    private void connecting(Activity activity, String name, String state) throws Exception {
        String pc = "Studio PC", game = name.contains("-de-") ? "Landwirtschafts-Simulator 25" : "Redline";
        ConnectingScreen screen;
        switch (state) {
            case "start": case "ended": case "blocked": case "novideo": case "pairing": case "resolution":
                screen = failure(activity, state, game, pc);
                screen.showFailure();
                break;
            default:
                screen = ConnectingScreen.show(activity, game, pc, activity.getString(R.string.conn_stage_setup), null, () -> { });
                screen.showCover(cover(activity));
                if (state.equals("nocontroller")) {
                    screen.showMenuHint(activity.getString(R.string.stream_no_controller) + "\n" + activity.getString(
                            R.string.stream_menu_hint_connecting, menuHint(activity)));
                } else if (state.equals("hint")) {
                    screen.showMenuHint(activity.getString(R.string.stream_menu_hint_connecting, menuHint(activity)));
                } else if (state.equals("dropped")) {
                    screen.setWord(activity.getString(R.string.lost_connection));
                    screen.setDetail(activity.getString(R.string.stream_recovery_attempt, 2, 5));
                } else if (state.equals("signin")) {
                    screen.showCurtain(activity.getString(R.string.launch_curtain_opening),
                            activity.getString(R.string.launch_curtain_sign_in, "Steam"), "Steam Guard", () -> { });
                }
        }
        settle();
        DisplayMetrics size = activity.getResources().getDisplayMetrics();
        ScreenShots.capture(activity, screen.dialog(), size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
        screen.dismiss();
    }

    private ConnectingScreen failure(Activity activity, String state, String game, String pc) throws Exception {
        boolean settings = !state.equals("pairing") && !state.equals("blocked");
        int heading = state.equals("ended") ? R.string.conn_terminated_title : R.string.conn_error_title;
        String message = switch (state) {
            case "ended" -> activity.getString(R.string.lost_connection) + "\n\n" + activity.getString(R.string.stream_recovery_stopped);
            case "blocked" -> activity.getString(R.string.startup_stream_blocked) + "\n\n" + activity.getString(R.string.check_ports_msg)
                    + "\nTCP 48010\nUDP 47998\nUDP 47999\nUDP 48000";
            case "novideo" -> activity.getString(R.string.no_video_received_error) + "\n\n" + activity.getString(R.string.check_ports_msg)
                    + "\nUDP 47998\nUDP 48000";
            case "pairing" -> activity.getString(R.string.startup_not_paired);
            case "resolution" -> activity.getString(R.string.startup_device_resolution_unsupported);
            default -> activity.getString(R.string.startup_audio_failed);
        };
        return ConnectingScreen.failure(activity, game, pc, cover(activity), activity.getString(heading), message, new ConnectingScreen.Failure() {
            @Override public int retryLabel() {
                return state.equals("pairing") || state.equals("resolution") ? 0 : state.equals("ended") ? R.string.stream_reconnect : R.string.pair_try_again;
            }
            @Override public boolean offerNetworkTest() { return retryLabel() != 0; }
            @Override public void onTryAgain() { }
            @Override public void onBack() { }
            @Override public CharSequence testNetwork() { return null; }
            @Override public CharSequence streamSettings() {
                return settings ? ConnectingScreen.settingsLine(activity, 1920, 1080, 60, 40000) : null;
            }
        });
    }

    /** {@code picture}, or {@code picture+300} for that page scrolled down by so many dp. */
    private void controlCenter(Activity activity, String name, String page, boolean pad) throws Exception {
        String[] parts = page.split("\\+");
        String module = parts[0];
        ControlCenterTest.quietDevice();
        StreamMenu.gamepadForTest = pad;
        try {
            StreamMenu.Options state = ControlCenterTest.everything(NvApp.Role.STREAM);
            state.rateChange = true;
            state.overlayShown = true;
            state.streamWidth = 1920;
            state.streamHeight = 1080;
            state.streamFps = 120;
            state.videoFormat = com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_H265;
            state.connection = new com.limelight.console.ConnectionInfo("Studio PC", state.videoFormat, 1920, 1080, 120, 20000, null, 4);
            state.encoderLoad = "37.5";
            state.gates = java.util.Collections.singleton("stream_dvr");
            state.dvr = new StreamMenuDvrSection(activity, (id, op, secs) -> true, text -> { }, () -> 0);
            state.quickSuspendOffered = state.quickSuspendPaused = true;
            state.startBitrateText = () -> activity.getString(R.string.stream_bitrate_keep);
            state.startBitrateKeep = () -> { };
            state.appName = "Racing Game";
            if (module.equals("problems")) {
                state.problems = activity.getString(R.string.pc_problem_sound_stopped);
                state.problemsReconnect = true;
            }
            state.callPaused = module.equals("call") || module.equals("phonecall");
            state.keepPlayingOffered = module.equals("call");
            StreamMenu menu = ControlCenterTest.open(activity, state, new ArrayList<>(), null);
            ControlCenterTest.layOut(activity, menu);
            if (module.equals("shortcuts")) menu.reveal(StreamMenu.Item.SHORTCUTS).performClick();
            else if (module.equals("overlay")) menu.reveal(StreamMenu.Item.OVERLAY_PAGE).performClick();
            // Problems and calls are Quick's, the page it opens on.
            else if (ControlCenterModel.MODULES.contains(module)) menu.select(module);
            ControlCenterTest.layOut(activity, menu);
            if (pad || name.contains("-tv-")) {
                ControlCenterTest.byKeys(menu.sheet().panel());
                menu.sheet().focusFirstAction();
            }
            if (parts.length > 1) {
                menu.sheet().page().scroll().scrollTo(0, Math.round(Integer.parseInt(parts[1]) * activity.getResources().getDisplayMetrics().density));
            }
            settle();
            save(menu.sheet().getWindow().getDecorView(), name);
            menu.sheet().dismiss();
        } finally {
            ControlCenterTest.forgetDevice();
        }
    }

    /** The stream's own window with the stats and its notices, or what sets the stats up. */
    private void stats(Activity activity, String name, String state, String form) throws Exception {
        activity.setTheme(R.style.StreamTheme);
        AppTheme.applyFace(activity);
        DisplayMetrics size = activity.getResources().getDisplayMetrics();
        if (state.equals("stats-dialog")) {
            var dialog = PerformanceHudDialog.create(activity, com.limelight.binding.video.PerformanceHudConfig.defaults(), config -> { });
            dialog.show();
            settle();
            ScreenShots.capture(activity, dialog, size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
            dialog.dismiss();
            return;
        }
        FrameLayout window = new FrameLayout(activity);
        activity.getLayoutInflater().inflate(R.layout.activity_game, window);
        // The video itself: the picture behind.
        window.findViewById(R.id.surfaceView).setVisibility(View.GONE);
        if (state.equals("stats-access-ended")) {
            var dialog = StreamMessages.accessEndedDialog(activity);
            dialog.show();
            settle();
            ScreenShots.capture(activity, dialog, size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
            dialog.dismiss();
            return;
        }
        if (state.equals("stats-access-warning")) {
            StreamMessages messages = new StreamMessages(activity);
            messages.setTopNotices(window);
            messages.alert(R.string.device_access_ending, android.widget.Toast.LENGTH_LONG);
            settle();
            layOut(window, size);
            save(window, name);
            return;
        }
        TextView first = window.findViewById(R.id.performanceOverlay), second = window.findViewById(R.id.performanceOverlayColumn2);
        View panel = window.findViewById(R.id.performanceOverlayScroll);
        TextView hint = window.findViewById(R.id.streamMenuHint), notice = window.findViewById(R.id.notificationOverlay);
        StreamGlass.dressHud(panel, hint, notice);
        if (state.equals("stats-menu")) {
            // The first game's one line.
            hint.setText(menuHint(activity));
            hint.setVisibility(View.VISIBLE);
            StreamMenuHint.place(hint, panel);
        } else if (state.equals("wheel")) {
            RadialQuickWheelView wheel = window.findViewById(R.id.radialQuickWheel);
            wheel.setVisibility(View.VISIBLE);
            wheel.setSelectedSector(2);
        } else if (state.equals("stats-call")) {
            View call = window.findViewById(R.id.callNotice);
            StreamGlass.dressHud(call);
            ((TextView) call.findViewById(R.id.callNoticeText)).setText(R.string.call_paused_stream);
            call.setVisibility(View.VISIBLE);
        } else {
            var style = com.limelight.binding.video.PerformanceHudConfig.Style.parse(state.substring(6));
            boolean line = style.ordinal() < 2;
            CharSequence text = com.limelight.binding.video.PerformanceHudConfig.defaults().withStyle(style).format(activity,
                    new com.limelight.binding.video.PerformanceHudConfig.Snapshot("1920x1080 · 120 FPS · HEVC", 119.9f,
                            com.limelight.binding.video.PerformanceOverlay.Health.GOOD, 119.9f, 120, 38.4f, 41, .1f,
                            6, 1, 2.1f, 2.6f, 1.6f, 4.1f, false, 0), null, "84%", "20:15");
            if (state.equals("stats-graph")) {
                line = false;
                text = "1920x1080 · 120 FPS · HEVC\nNetwork: 6 ms\n\nFrame pacing\n▁▂▁▃▁▁▂▅▁▁.▂▁▁▃▁▁▇▁▁▂▁▁▁▂▁▁▃▁▁▁▂";
            }
            panel.setVisibility(View.VISIBLE);
            StatsPanel.pad(panel, style.ordinal() == 0, first, second);
            StatsPanel.face(line, style.ordinal() == 3, first, second);
            StatsPanel.opacity(panel, 1f, 1f, false, first, second);
            hint.setText(menuHint(activity));
            hint.setVisibility(line && !art.equals("game") ? View.VISIBLE : View.GONE);
            ((FrameLayout.LayoutParams) hint.getLayoutParams()).topMargin = Math.round(64 * size.density);
            notice.setText(R.string.slow_connection_msg);
            notice.setVisibility(art.equals("game") ? View.GONE : View.VISIBLE);
            ((FrameLayout.LayoutParams) notice.getLayoutParams()).topMargin = Math.round(180 * size.density);
            OverlayFit.show(first, second, panel, text, style.ordinal() == 0 ? 10 : line ? 13 : 12, !line, false);
        }
        layOut(window, size);
        save(window, name);
    }

    /** The on-screen controller as a new stream shows it. */
    private void touch(Activity activity, String name) throws Exception {
        activity.setTheme(R.style.StreamTheme);
        ModernController.clearLayouts(activity);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.oscOpacity = 90;
        DisplayMetrics size = activity.getResources().getDisplayMetrics();
        FrameLayout window = new FrameLayout(activity);
        activity.setContentView(window, new FrameLayout.LayoutParams(size.widthPixels, size.heightPixels));
        // The controls take their places from the frame's size, so it comes first.
        layOut(window, size);
        ModernController controller = new ModernController(activity, window, new HeldInputState.Sink() {
            @Override public void key(int key, boolean down) { }
            @Override public void mouse(int button, boolean down) { }
            @Override public void gamepad(int buttons, short lx, short ly, short rx, short ry, byte lt, byte rt) { }
        }, prefs, "pc/app");
        controller.refreshLayout();
        layOut(window, size);
        settle();
        int drawn = 0;
        for (int i = 0; i < window.getChildCount(); i++) if (window.getChildAt(i).isShown() && window.getChildAt(i).getWidth() > 0) drawn++;
        assertTrue("no control has a size", drawn > 0);
        save(window, name);
    }

    private static void layOut(View window, DisplayMetrics size) {
        window.measure(View.MeasureSpec.makeMeasureSpec(size.widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(size.heightPixels, View.MeasureSpec.EXACTLY));
        window.layout(0, 0, size.widthPixels, size.heightPixels);
    }

    /** {@code window} over the picture behind. */
    private void save(View window, String name) throws Exception {
        DisplayMetrics size = window.getResources().getDisplayMetrics();
        Bitmap bitmap = Bitmap.createBitmap(size.widthPixels, size.heightPixels, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        canvas.drawBitmap(behind(size.widthPixels, size.heightPixels), 0, 0, null);
        window.draw(canvas);
        try (FileOutputStream out = new FileOutputStream(new File(directory, name + ".png"))) {
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, out);
        }
    }

    /** The layer behind the art is baked on a worker, and Cancel takes the keys after a moment. */
    private static void settle() throws InterruptedException {
        for (int i = 0; i < 16; i++) {
            Thread.sleep(20);
            ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
        }
    }
}
