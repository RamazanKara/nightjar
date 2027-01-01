package com.limelight.demo;

import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Activity;
import android.app.Application;
import android.app.Dialog;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Typeface;
import android.net.NetworkCapabilities;
import android.os.Build;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.AbsListView;
import android.widget.TextView;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.TestCamera;
import com.limelight.TestNetwork;
import com.limelight.preferences.GlPreferences;
import com.limelight.ui.AppTheme;
import com.limelight.ui.InputSource;
import com.limelight.ui.TvScreensPreviewTest;

import androidx.core.content.res.ResourcesCompat;

import org.junit.Assume;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.FileOutputStream;
import java.nio.file.Files;
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.TimeUnit;

/**
 * Draws the demo's screens to PNGs on the JVM, at any window, look, font size and language. Set NIGHTJAR_PREVIEW_OUTPUT to a
 * directory with a scenes.txt, one picture per line: {@code name device key=value ...}. The keys are the demo launcher's extras
 * and look, font, lang, keys (D-pad presses), click (a view's id), press (words on the screen, _ for a space), scroll (id:px),
 * wait (ms) and settle (ms after the last press, for a sheet that loads). open=preferences.RadialWheelActivity draws a page the
 * launcher doesn't know. camera=true gives the device one the app may use, and net=none, mobile or vpn is what it is on instead of Wi-Fi.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class DesignShotsTest {
    private static final Map<String, String> DEVICES = new HashMap<>();
    static {
        DEVICES.put("phone", "w412dp-h915dp-port-%s-xhdpi");
        DEVICES.put("phone393", "w393dp-h852dp-port-%s-xhdpi");
        DEVICES.put("phoneland", "w915dp-h412dp-land-%s-xhdpi");
        DEVICES.put("handheld", "w853dp-h480dp-land-%s-xhdpi");
        DEVICES.put("handheldsmall", "w640dp-h360dp-land-%s-xhdpi");
        DEVICES.put("tabletwide", "w960dp-h540dp-land-%s-xhdpi");
        DEVICES.put("tablet", "w1280dp-h800dp-land-%s-xhdpi");
        DEVICES.put("tabletport", "w800dp-h1280dp-port-%s-xhdpi");
        // A Galaxy Z Fold 7 at 420 dpi: closed (1080 x 2520), and open (1968 x 2184) held upright and sideways.
        DEVICES.put("foldclosed", "w411dp-h960dp-port-%s-420dpi");
        DEVICES.put("foldopen", "w750dp-h832dp-port-%s-420dpi");
        DEVICES.put("foldopenland", "w832dp-h750dp-land-%s-420dpi");
        DEVICES.put("tv", "w960dp-h540dp-land-television-%s-xhdpi");
        DEVICES.put("phoneshort", "w412dp-h780dp-port-%s-xhdpi");
    }

    @Test public void scenes() throws Exception {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        Assume.assumeTrue("previews are an explicitly requested local capture", output != null && !output.isBlank());
        File directory = new File(output);
        File list = new File(directory, "scenes.txt");
        Assume.assumeTrue("no scenes.txt", list.isFile());
        // The app leaves its own typeface out under Robolectric. Here it is what the picture is for.
        ReflectionHelpers.setStaticField(Build.class, "FINGERPRINT", "shots");
        int failed = 0;
        try (java.io.PrintStream log = new java.io.PrintStream(new File(directory, "shots.log"))) {
            for (String line : Files.readAllLines(list.toPath())) {
                if (line.isBlank() || line.startsWith("#")) continue;
                long start = System.nanoTime();
                try {
                    shoot(line.trim(), directory, log);
                    log.println("SHOT " + line + " " + (System.nanoTime() - start) / 1_000_000 + " ms");
                } catch (Throwable t) {
                    failed++;
                    log.println("SHOT FAILED " + line + ": " + t);
                    t.printStackTrace(log);
                }
            }
        }
        assertTrue(failed + " scenes failed, see the shots logs", failed == 0);
    }

    private void shoot(String line, File directory, java.io.PrintStream log) throws Exception {
        String[] parts = line.split("\\s+");
        String name = parts[0];
        String device = parts[1];
        Map<String, String> keys = new HashMap<>();
        for (int i = 2; i < parts.length; i++) {
            int at = parts[i].indexOf('=');
            keys.put(parts[i].substring(0, at), parts[i].substring(at + 1));
        }
        boolean tv = "tv".equals(device);
        ActivityController<? extends Activity> page = page(device, keys);
        float density = RuntimeEnvironment.getApplication().getResources().getDisplayMetrics().density;
        Configuration window = RuntimeEnvironment.getApplication().getResources().getConfiguration();
        int w = Math.round(window.screenWidthDp * density);
        int h = Math.round(window.screenHeightDp * density);
        try (ActivityController<? extends Activity> controller = page) {
            controller.setup().visible();
            Activity screen = controller.get();
            if (tv || keys.containsKey("keys")) TvScreensPreviewTest.leaveTouchMode(screen);
            settle(screen, w, h, Integer.parseInt(keys.getOrDefault("wait", "900")));
            if (keys.containsKey("scroll")) {
                for (String step : keys.get("scroll").split(",")) {
                    String[] to = step.split(":");
                    scroll(screen.findViewById(id(screen, to[0])), Math.round(Integer.parseInt(to[1]) * density));
                    settle(screen, w, h, 200);
                }
            }
            if (keys.containsKey("keys")) {
                for (String key : keys.get("keys").split(",")) {
                    TvScreensPreviewTest.key(screen, KeyEvent.keyCodeFromString("KEYCODE_" + key));
                    settle(screen, w, h, 250);
                }
            }
            if (keys.containsKey("click")) {
                for (String click : keys.get("click").split(",")) {
                    View found = findShown(screen.getWindow().getDecorView(), id(screen, click));
                    Dialog open = ShadowDialog.getLatestDialog();
                    if (found == null && open != null) found = findShown(open.getWindow().getDecorView(), id(screen, click));
                    assertTrue("no " + click, found != null);
                    found.performClick();
                    settle(screen, w, h, 400);
                }
            }
            if (keys.containsKey("press")) {
                for (String words : keys.get("press").split(",")) {
                    Dialog open = ShadowDialog.getLatestDialog();
                    View found = open != null && open.isShowing() ? called(open.getWindow().getDecorView(), words.replace('_', ' ')) : null;
                    if (found == null) found = called(screen.getWindow().getDecorView(), words.replace('_', ' '));
                    assertTrue("nothing is called " + words, found != null);
                    press(found);
                    settle(screen, w, h, 400);
                }
            }
            if (keys.containsKey("settle")) settle(screen, w, h, Integer.parseInt(keys.get("settle")));
            View focus = screen.getWindow().getDecorView().findFocus();
            log.println("SHOT " + name + " focus=" + (focus == null ? "none" : focus.toString()));
            Dialog over = shown();
            faces(over != null ? over.getWindow().getDecorView() : screen.getWindow().getDecorView(), name, log);
            capture(screen, over, w, h, new File(directory, name + ".png"));
            if (over != null) over.dismiss();
        }
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
    }

    /** A page of the demo on one of the {@link #DEVICES}, not opened yet. */
    static ActivityController<? extends Activity> page(String device, Map<String, String> keys) throws ClassNotFoundException {
        String look = keys.getOrDefault("look", "dark");
        String lang = keys.get("lang");
        String qualifiers = String.format(DEVICES.get(device), "day".equals(look) ? "notnight" : "night");
        RuntimeEnvironment.setQualifiers((lang == null ? "en-rUS" : lang) + "-" + qualifiers);
        RuntimeEnvironment.setFontScale(Float.parseFloat(keys.getOrDefault("font", "1")));
        boolean tv = "tv".equals(device);
        if ("true".equals(keys.get("camera"))) {
            TestCamera.plugInAgain();
            shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(android.Manifest.permission.CAMERA);
        } else TestCamera.unplug();
        switch (keys.getOrDefault("net", "wifi")) {
            case "none" -> TestNetwork.only();
            case "mobile" -> TestNetwork.only(NetworkCapabilities.TRANSPORT_CELLULAR);
            case "vpn" -> TestNetwork.only(NetworkCapabilities.TRANSPORT_WIFI, NetworkCapabilities.TRANSPORT_VPN);
            default -> TestNetwork.only(NetworkCapabilities.TRANSPORT_WIFI);
        }
        InputSource.remember(keys.containsKey("input") ? inputOf(keys.get("input")) : tv ? InputSource.REMOTE : InputSource.NONE);
        Application app = RuntimeEnvironment.getApplication();
        // The bar names no PC of the scene before.
        ReflectionHelpers.callStaticMethod(com.limelight.console.ShellPc.class, "forget");
        app.getSharedPreferences("shell_pc", 0).edit().clear().commit();
        Context demo = new DemoContext(app);
        PreferenceManager.getDefaultSharedPreferences(demo).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(demo);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Demo";
        gl.writePreferences();

        Intent launch = new Intent(app, DemoLauncherActivity.class);
        for (Map.Entry<String, String> entry : keys.entrySet()) {
            String value = entry.getValue();
            if ("true".equals(value) || "false".equals(value)) launch.putExtra(entry.getKey(), Boolean.parseBoolean(value));
            else if ("app".equals(entry.getKey()) || "apps".equals(entry.getKey())) launch.putExtra(entry.getKey(), Integer.parseInt(value));
            else launch.putExtra(entry.getKey(), value);
        }
        launch.putExtra("reduced", true);
        launch.putExtra("look", look);
        Intent target;
        try (ActivityController<DemoLauncherActivity> launcher = Robolectric.buildActivity(DemoLauncherActivity.class, launch)) {
            launcher.create();
            target = shadowOf(app).getNextStartedActivity();
        }
        // Its PCs are the ones the launcher was just asked for.
        bindDemoService(app);
        @SuppressWarnings("unchecked")
        Class<? extends Activity> type = (Class<? extends Activity>) Class.forName(keys.containsKey("open")
                ? "com.limelight." + keys.get("open") : target.getComponent().getClassName());
        if (keys.containsKey("open")) {
            // Not a demo screen: it reads the app's own preferences, so the look goes there too.
            DemoContext.putLook(PreferenceManager.getDefaultSharedPreferences(app).edit(), look).commit();
        }
        ShadowDialog.reset();
        return Robolectric.buildActivity(type, target);
    }

    private static InputSource inputOf(String name) {
        return InputSource.valueOf(name.toUpperCase(java.util.Locale.ROOT));
    }

    private static int id(Context context, String name) {
        return context.getResources().getIdentifier(name, "id", context.getPackageName());
    }

    private static View findShown(View view, int id) {
        if (view.getId() == id && view.isShown()) return view;
        if (view instanceof ViewGroup) {
            for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) {
                View found = findShown(((ViewGroup) view).getChildAt(i), id);
                if (found != null) return found;
            }
        }
        return null;
    }

    /** The shown view that has these words on it, a row on its first line, or is described by them. */
    private static View called(View view, String words) {
        if (!view.isShown()) return null;
        if (view instanceof TextView && words.equals(((TextView) view).getText().toString().split("\n", 2)[0])
                || view.getContentDescription() != null && words.contentEquals(view.getContentDescription())) return view;
        if (view instanceof ViewGroup) {
            for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) {
                View found = called(((ViewGroup) view).getChildAt(i), words);
                if (found != null) return found;
            }
        }
        return null;
    }

    /** Presses the view or the row it stands in, a list's own rows too. */
    private static void press(View found) {
        for (View at = found; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at.hasOnClickListeners()) {
                at.performClick();
                return;
            }
            if (at.getParent() instanceof android.widget.AdapterView) {
                android.widget.AdapterView<?> list = (android.widget.AdapterView<?>) at.getParent();
                int position = list.getPositionForView(at);
                list.performItemClick(at, position, list.getItemIdAtPosition(position));
                return;
            }
        }
        throw new AssertionError("nothing to press at " + found);
    }

    private static void scroll(View view, int px) {
        if (view instanceof AbsListView) ((AbsListView) view).scrollListBy(px);
        else view.scrollBy(0, px);
    }

    private static void bindDemoService(Application app) {
        DemoComputerManagerService service = Robolectric.buildService(DemoComputerManagerService.class).get();
        ComponentName name = new ComponentName(app, DemoComputerManagerService.class);
        shadowOf(app).setComponentNameAndServiceForBindService(name, service.onBind(new Intent()));
        Intent settings = new Intent(app, DemoComputerManagerService.class).setAction(DemoComputerManagerService.ACTION_PC_SETTINGS);
        shadowOf(app).setComponentNameAndServiceForBindServiceForIntent(settings, name, service.onBind(settings));
    }

    private static Dialog shown() {
        Dialog latest = ShadowDialog.getLatestDialog();
        return latest != null && latest.isShowing() ? latest : null;
    }

    private static void settle(Activity screen, int w, int h, int ms) throws InterruptedException {
        for (int spent = 0; spent < ms; spent += 50) {
            // A sheet loads what comes into sight, so it needs its size meanwhile.
            if (shown() != null) layOut(shown(), w, h);
            ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS);
            Thread.sleep(20);
        }
        screen.getFragmentManager().executePendingTransactions();
        View root = screen.getWindow().getDecorView();
        for (int i = 0; i < 3; i++) {
            layOut(root, w, h, View.MeasureSpec.EXACTLY, View.MeasureSpec.EXACTLY);
            ShadowLooper.idleMainLooper(60, TimeUnit.MILLISECONDS);
        }
    }

    /** Logs every shown text that is not in the app's typeface where the language has it. */
    private static void faces(View view, String name, java.io.PrintStream log) {
        if (!view.isShown()) return;
        if (view instanceof TextView && ((TextView) view).length() > 0
                && AppTheme.figtreeCovers(view.getResources().getConfiguration().getLocales().get(0))) {
            Typeface face = ((TextView) view).getTypeface();
            if (!figtree(view.getContext(), face)) {
                String id = view.getId() == View.NO_ID ? "-" : view.getResources().getResourceEntryName(view.getId());
                log.println("FACE " + name + " " + id + " \"" + ((TextView) view).getText().toString().replace('\n', ' ') + "\" "
                        + (face == null ? "default" : "weight " + face.getWeight()));
            }
        }
        if (view instanceof ViewGroup) {
            for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) faces(((ViewGroup) view).getChildAt(i), name, log);
        }
    }

    private static boolean figtree(Context context, Typeface face) {
        for (int font : new int[] {R.font.figtree, R.font.figtree_400, R.font.figtree_600, R.font.figtree_700,
                R.font.figtree_hud, R.font.figtree_hud_600}) {
            Typeface known = ResourcesCompat.getFont(context, font);
            if (face == known || (known != null && known.equals(face))) return true;
        }
        return false;
    }

    static void layOut(View root, int w, int h, int wMode, int hMode) {
        root.measure(View.MeasureSpec.makeMeasureSpec(w, wMode), View.MeasureSpec.makeMeasureSpec(h, hMode));
        root.layout(0, 0, root.getMeasuredWidth(), root.getMeasuredHeight());
    }

    /** Lays a dialog out as its window asks to. */
    private static void layOut(Dialog over, int w, int h) {
        WindowManager.LayoutParams at = over.getWindow().getAttributes();
        layOut(over.getWindow().getDecorView(), at.width > 0 ? Math.min(at.width, w) : w, h,
                at.width != ViewGroup.LayoutParams.WRAP_CONTENT ? View.MeasureSpec.EXACTLY : View.MeasureSpec.AT_MOST,
                at.height == ViewGroup.LayoutParams.MATCH_PARENT ? View.MeasureSpec.EXACTLY : View.MeasureSpec.AT_MOST);
    }

    private void capture(Activity screen, Dialog over, int w, int h, File destination) throws Exception {
        Bitmap bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        screen.getWindow().getDecorView().draw(canvas);
        if (over != null) {
            View top = over.getWindow().getDecorView();
            WindowManager.LayoutParams at = over.getWindow().getAttributes();
            for (int i = 0; i < 3; i++) {
                layOut(over, w, h);
                ShadowLooper.idleMainLooper(60, TimeUnit.MILLISECONDS);
            }
            if (at.dimAmount > 0f && (at.flags & WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0) {
                canvas.drawColor(((int) (at.dimAmount * 255) << 24));
            }
            int gravity = at.gravity == 0 ? android.view.Gravity.CENTER : at.gravity;
            android.graphics.Rect place = new android.graphics.Rect();
            android.view.Gravity.apply(gravity, top.getWidth(), top.getHeight(), new android.graphics.Rect(0, 0, w, h),
                    at.x, at.y, place);
            canvas.save();
            canvas.translate(place.left, place.top);
            top.draw(canvas);
            canvas.restore();
        }
        try (FileOutputStream output = new FileOutputStream(destination)) {
            assertTrue(bitmap.compress(Bitmap.CompressFormat.PNG, 100, output));
        }
        bitmap.recycle();
    }
}
