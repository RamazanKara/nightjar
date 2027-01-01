/**
 * Optional Robolectric screenshots of the "Darken unused second screen" settings row and its
 * notice dialog on a phone and an opened foldable in English and German.
 * Set {@code NIGHTJAR_DARK_SECOND_SCREEN_OUT} to write the PNGs and combined sheet.
 */
package com.limelight.preferences;

import android.app.Application;
import android.app.Dialog;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageButton;
import android.widget.ListView;
import android.widget.TextView;

import com.limelight.R;

import org.junit.After;
import org.junit.Assume;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "en-w360dp-h800dp-port-night-xhdpi",
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class DarkSecondScreenShotsTest {

    @After
    public void clear() {
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
        RuntimeEnvironment.getApplication().getSharedPreferences("SettingsScreenState", 0).edit().clear().commit();
    }

    @Test
    @Config(qualifiers = "en-w360dp-h800dp-port-night-xhdpi")
    public void phoneEn() throws IOException {
        capture("phone-en", false, true);
    }

    @Test
    @Config(qualifiers = "de-w360dp-h800dp-port-night-xhdpi")
    public void phoneDe() throws IOException {
        capture("phone-de", false, true);
    }

    @Test
    @Config(qualifiers = "en-w786dp-h884dp-port-night-xhdpi")
    public void foldOpenEn() throws IOException {
        capture("fold-en", false, false);
    }

    @Test
    @Config(qualifiers = "de-w786dp-h884dp-port-night-xhdpi")
    public void foldOpenDe() throws IOException {
        capture("fold-de", false, false);
    }

    @Test
    @Config(qualifiers = "en-w360dp-h800dp-port-night-xhdpi")
    public void phoneEnDualScreenOn() throws IOException {
        capture("phone-en-dual-on", true, false);
    }

    private void capture(String name, boolean dualScreenOn, boolean captureDialog) throws IOException {
        String output = System.getenv("NIGHTJAR_DARK_SECOND_SCREEN_OUT");
        Assume.assumeTrue("screenshots are an explicitly requested local capture",
                output != null && !output.isBlank());
        File directory = new File(output);
        assertTrue(directory.isDirectory() || directory.mkdirs());

        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                .putBoolean("checkbox_dual_screen", dualScreenOn)
                .commit();
        StreamSettings.rememberRail(RuntimeEnvironment.getApplication(), true);

        StreamSettings screen = Robolectric.buildActivity(StreamSettings.class).setup().visible().get();
        StreamSettings.SettingsFragment fragment = SettingsStructureTest.open(screen, "streaming");
        Preference rowPref = fragment.findPreference("checkbox_darken_second_screen");
        assertNotNull(rowPref);

        float density = screen.getResources().getDisplayMetrics().density;
        int width = Math.round(screen.getResources().getConfiguration().screenWidthDp * density);
        int height = Math.round(screen.getResources().getConfiguration().screenHeightDp * density);
        View root = screen.getWindow().getDecorView();

        for (int pass = 0; pass < 2; pass++) {
            root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, width, height);
            ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        }

        // Scroll the settings list so Dual screen mode and Darken unused second screen are centered.
        ListView list = fragment.getView() != null ? fragment.getView().findViewById(android.R.id.list) : null;
        if (list != null && list.getAdapter() != null) {
            int target = -1;
            for (int i = 0; i < list.getAdapter().getCount(); i++) {
                Object item = list.getAdapter().getItem(i);
                if (item instanceof Preference && "checkbox_darken_second_screen".equals(((Preference) item).getKey())) {
                    target = i;
                    break;
                }
            }
            if (target >= 0) {
                int offset = Math.round(height * 0.35f);
                list.setSelectionFromTop(target, offset);
            }
        }
        for (int pass = 0; pass < 2; pass++) {
            root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, width, height);
            ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        }

        draw(root, width, height, new File(directory, name + ".png"));

        if (captureDialog && list != null) {
            View rowView = findRowWithTitle(list, screen.getString(R.string.title_checkbox_darken_second_screen));
            if (rowView != null) {
                ImageButton info = rowView.findViewById(R.id.preference_info);
                if (info != null && info.getVisibility() == View.VISIBLE) {
                    info.performClick();
                    ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
                    Dialog dialog = ShadowDialog.getLatestDialog();
                    if (dialog != null && dialog.getWindow() != null) {
                        View decor = dialog.getWindow().getDecorView();
                        int dialogW = Math.min(width - Math.round(32 * density), Math.round(480 * density));
                        decor.measure(View.MeasureSpec.makeMeasureSpec(dialogW, View.MeasureSpec.EXACTLY),
                                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.AT_MOST));
                        decor.layout(0, 0, decor.getMeasuredWidth(), decor.getMeasuredHeight());
                        draw(decor, decor.getWidth(), decor.getHeight(), new File(directory, name + "-notice.png"));
                        dialog.dismiss();
                    }
                }
            }
        }
    }

    private static View findRowWithTitle(ViewGroup group, String title) {
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            TextView t = child.findViewById(android.R.id.title);
            if (t != null && title.contentEquals(t.getText())) {
                return child;
            }
            if (child instanceof ViewGroup) {
                View nested = findRowWithTitle((ViewGroup) child, title);
                if (nested != null) return nested;
            }
        }
        return null;
    }

    private static void draw(View root, int width, int height, File destination) throws IOException {
        Bitmap page = Bitmap.createBitmap(width, Math.max(1, height), Bitmap.Config.ARGB_8888);
        try (FileOutputStream out = new FileOutputStream(destination)) {
            root.draw(new Canvas(page));
            assertTrue(page.compress(Bitmap.CompressFormat.PNG, 100, out));
        } finally {
            page.recycle();
        }
    }
}
