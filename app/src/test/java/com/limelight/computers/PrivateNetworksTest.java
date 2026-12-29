/** Device-wide network settings with scripted local status. */
package com.limelight.computers;

import android.app.Application;
import android.app.Dialog;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.drawable.BitmapDrawable;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.zxing.BinaryBitmap;
import com.google.zxing.PlanarYUVLuminanceSource;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeReader;
import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.TvScreensPreviewTest;
import com.limelight.ui.ToolbarIconTintTest.Screen;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowPackageManager;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 30, application = Application.class)
public class PrivateNetworksTest {
    public static class ScaledScreen extends Screen {
        @Override protected void attachBaseContext(Context base) {
            super.attachBaseContext(AppTheme.scaled(base));
        }
    }

    @Test @Config(qualifiers = "de")
    public void translatesValidationAndStoppedNetworkWithoutChangingProviderDetails() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            PrivateNetworks panel = new PrivateNetworks(controller.get(), true, true, () ->
                    "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"error\","
                    + "\"detail\":\"Play over the internet is off\"}]");
            assertTrue(panel.message("Enter a managed 16-digit ZeroTier network ID").contains("16-stellige"));
            assertEquals("SDK 4711", panel.message("SDK 4711"));
            Dialog dialog = ShadowDialog.getLatestDialog();
            LinearLayout rows = dialog.findViewById(R.id.network_memberships);
            assertTrue(((TextView) rows.getChildAt(0)).getText().toString().contains("ausgeschaltet"));
            dialog.dismiss();
        }
    }

    @Test public void changingProviderClearsTheServerAndRouteConsent() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            new PrivateNetworks(controller.get(), true, true, () -> "[]");
            Dialog dialog = ShadowDialog.getLatestDialog();
            CheckBox routes = dialog.findViewById(R.id.network_routes);
            EditText field = dialog.findViewById(R.id.network_value);
            assertFalse(routes.isChecked());
            assertEquals(View.GONE, routes.getVisibility());
            assertEquals(View.GONE, field.getVisibility());
            assertFalse(field.hasFocus());
            View add = dialog.findViewById(R.id.network_add);
            assertTrue(add.isEnabled());
            View advanced = dialog.findViewById(R.id.network_advanced);
            advanced.performClick();
            assertTrue(routes.isShown());
            assertTrue(field.isShown());
            routes.setChecked(true);
            field.setText("https://example.invalid");
            dialog.findViewById(R.id.network_zerotier).performClick();
            assertFalse(routes.isChecked());
            assertEquals("", field.getText().toString());
            assertFalse(routes.isShown());
            assertTrue(advanced.isShown());
            advanced.performClick();
            assertTrue(routes.isShown());
            assertEquals(controller.get().getString(R.string.private_networks_zerotier_routes),
                    routes.getText().toString());
            routes.performClick();
            assertTrue(routes.isChecked());
            assertFalse(add.isEnabled());
            assertTrue(field.isShown());
            for (String invalid : new String[]{"123", "1234567890abcdef0", "0123456789abcdeg",
                    "FF123456789abcde", "0000000000000000"}) {
                field.setText(invalid);
                assertFalse(invalid, add.isEnabled());
                assertTrue(dialog.findViewById(R.id.network_hint).isShown());
            }
            field.setText(" 0123-4567 89aB-cDeF\n");
            assertEquals("0123456789aBcDeF", field.getText().toString());
            assertTrue(add.isEnabled());
            assertFalse(dialog.findViewById(R.id.network_hint).isShown());
            assertEquals(controller.get().getString(R.string.private_networks_id),
                    ((TextView) dialog.findViewById(R.id.network_label)).getText().toString());
            dialog.findViewById(R.id.network_tailscale).performClick();
            assertFalse(field.isShown());
            assertFalse(routes.isChecked());
            assertFalse(routes.isShown());
            assertTrue(advanced.isShown());
            assertTrue(add.isEnabled());
            dialog.dismiss();
        }
    }

    @Test @Config(qualifiers = "television")
    public void limitsBlockOnlyAddAndRefreshAfterRemoval() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            String zt = "{\"id\":\"a\",\"provider\":\"zerotier\",\"network\":\"0123456789ABCDEF\",\"state\":\"online\",\"acceptRoutes\":true}";
            AtomicReference<String> status = new AtomicReference<>("[" + zt + "]");
            new PrivateNetworks(controller.get(), true, true, status::get);
            Dialog dialog = ShadowDialog.getLatestDialog();
            View add = dialog.findViewById(R.id.network_add);
            TextView hint = dialog.findViewById(R.id.network_hint);
            LinearLayout rows = dialog.findViewById(R.id.network_memberships);
            assertTrue(((CheckBox) rows.getChildAt(1)).isChecked());
            assertTrue(add.isEnabled());
            dialog.findViewById(R.id.network_zerotier).performClick();
            ((EditText) dialog.findViewById(R.id.network_value)).setText("0123456789abcdef");
            assertFalse(add.isEnabled());
            assertEquals(controller.get().getString(R.string.private_networks_error_duplicate), hint.getText());
            ((EditText) dialog.findViewById(R.id.network_value)).setText("1123456789abcdef");
            assertTrue(add.isEnabled());
            status.set("[" + zt + "," + zt.replace("\"a\"", "\"b\"").replace("01234", "11234").replace("true", "false") + "]");
            ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
            assertTrue(((CheckBox) rows.getChildAt(1)).isChecked());
            assertFalse(((CheckBox) rows.getChildAt(4)).isChecked());
            assertFalse(add.isEnabled());
            dialog.findViewById(R.id.network_tailscale).performClick();
            assertTrue(add.isEnabled());
            StringBuilder full = new StringBuilder("[").append(zt);
            for (int i = 1; i < 8; i++) {
                full.append(",{\"provider\":\"tailscale\",\"state\":\"online\",\"id\":\"").append(i).append("\"}");
            }
            status.set(full.append(']').toString());
            ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
            assertFalse(add.isEnabled());
            assertEquals(controller.get().getString(R.string.private_networks_error_limit), hint.getText());
            assertTrue(rows.getChildAt(1).isEnabled());
            status.set("[]");
            ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
            assertTrue(add.isEnabled());
            assertFalse(hint.isShown());
            dialog.dismiss();
        }
    }

    // Like TvScreensPreviewTest.key, supply ViewRootImpl's fallback focus
    // search for unhandled keys in Robolectric, here in the dialog window.
    private static void down(Dialog dialog) {
        View from = dialog.getCurrentFocus();
        if (!dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN))) {
            View next = from.focusSearch(View.FOCUS_DOWN);
            assertNotNull(next);
            assertTrue(next.requestFocus(View.FOCUS_DOWN));
        }
        dialog.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DPAD_DOWN));
        ShadowLooper.idleMainLooper(250, TimeUnit.MILLISECONDS);
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void tvDpadCrossesCollapsedAdvancedAndReturnsThereAfterRemoval() throws Exception {
        try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
            AtomicReference<String> status = new AtomicReference<>(online("192.0.2.1"));
            new PrivateNetworks(controller.get(), true, false, status::get, null, id -> {
                status.set("[]");
                return "";
            });
            Dialog main = ShadowDialog.getLatestDialog();
            ShadowLooper.idleMainLooper();
            TvScreensPreviewTest.leaveTouchMode(main.getWindow());
            ShadowLooper.idleMainLooper(250, TimeUnit.MILLISECONDS);
            View advanced = main.findViewById(R.id.network_advanced);
            View add = main.findViewById(R.id.network_add);
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            assertTrue(main.findViewById(R.id.network_tailscale).requestFocus());
            down(main);
            assertSame(advanced, main.getCurrentFocus());
            down(main);
            assertSame(add, main.getCurrentFocus());
            down(main);
            assertSame(rows.getChildAt(1), main.getCurrentFocus());
            main.getCurrentFocus().performClick();
            AlertDialog confirm = (AlertDialog) ShadowDialog.getLatestDialog();
            confirm.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            long until = System.nanoTime() + TimeUnit.SECONDS.toNanos(3);
            while (rows.getChildCount() != 0 && System.nanoTime() < until) {
                shadowOf(Looper.getMainLooper()).idle();
                Thread.sleep(10);
            }
            assertEquals(0, rows.getChildCount());
            ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
            assertSame(advanced, main.getCurrentFocus());
            down(main);
            assertSame(add, main.getCurrentFocus());
            main.dismiss();
        }
    }

    private static String login(String url) {
        return "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"login\",\"detail\":\"" + url + "\"}]";
    }

    private static String online(String address) {
        return "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"online\",\"detail\":\"" + address + "\"}]";
    }

    private static View findText(View view, String text) {
        if (view instanceof TextView && text.contentEquals(((TextView) view).getText())) return view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                View found = findText(group.getChildAt(i), text);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static String decode(Bitmap bitmap) throws Exception {
        int width = bitmap.getWidth(), height = bitmap.getHeight();
        byte[] luminance = new byte[width * height];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                int pixel = bitmap.getPixel(x, y);
                luminance[y * width + x] = (byte) ((Color.red(pixel) + Color.green(pixel) + Color.blue(pixel)) / 3);
            }
        }
        return new QRCodeReader().decode(new BinaryBitmap(new HybridBinarizer(
                new PlanarYUVLuminanceSource(luminance, width, height, 0, 0, width, height, false)))).getText();
    }

    @Test public void existingMembershipCanBeRemovedAndOpensItsLoginOnlyOnRequest() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            new PrivateNetworks(screen, false, false, () ->
                    "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"login\",\"detail\":\"https://example.invalid/once\"}]");
            Dialog dialog = ShadowDialog.getLatestDialog();
            assertEquals(View.GONE, dialog.findViewById(R.id.network_form).getVisibility());
            LinearLayout rows = dialog.findViewById(R.id.network_memberships);
            assertEquals("Tailscale", ((TextView) rows.getChildAt(0)).getText().toString());
            assertEquals(screen.getString(R.string.profiles_home_remove), ((TextView) rows.getChildAt(2)).getText().toString());
            assertNull(shadowOf(screen).getNextStartedActivity());
            rows.getChildAt(1).performClick();
            assertEquals("https://example.invalid/once", shadowOf(screen).getNextStartedActivity().getDataString());
            dialog.dismiss();
        }
    }

    @Test public void browserPresentStillOpensTheSignInLinkWithoutShowingACode() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String url = "https://example.invalid/once";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            rows.getChildAt(1).performClick();
            Intent opened = shadowOf(screen).getNextStartedActivity();
            assertNotNull(opened);
            assertEquals(url, opened.getDataString());
            assertSame("the browser path keeps the same dialog", main, ShadowDialog.getLatestDialog());
            assertNull(findText(main.getWindow().getDecorView(), "Scan this code with your phone to sign in."));
            main.dismiss();
        }
    }

    @Test public void noBrowserShowsTheSignInLinkAsQRCodeAndBackClosesIt() throws Exception {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String url = "https://example.invalid/once";
            AtomicReference<String> status = new AtomicReference<>(login(url));
            new PrivateNetworks(screen, false, false, status::get);
            Dialog main = ShadowDialog.getLatestDialog();
            shadowOf(RuntimeEnvironment.getApplication()).checkActivities(true);
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                rows.getChildAt(1).performClick();
                Dialog code = ShadowDialog.getLatestDialog();
                assertNotSame("no browser must show a QR dialog", main, code);
                assertTrue(code.isShowing());
                assertNull(findText(main.getWindow().getDecorView(), "Could not open the link"));
                assertNotNull(findText(code.getWindow().getDecorView(),
                        "Scan this code with your phone to sign in."));
                assertNotNull("the dialog offers a close button for a remote",
                        findText(code.getWindow().getDecorView(), "Close"));
                ImageView picture = code.findViewById(R.id.network_login_code);
                assertNotNull(picture);
                Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
                assertEquals(url, decode(bitmap));

                code.onBackPressed();
                ShadowLooper.idleMainLooper();
                assertFalse(code.isShowing());
                assertTrue(main.isShowing());
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertFalse(ShadowDialog.getLatestDialog().isShowing());
                assertFalse(code.isShowing());
            } finally {
                shadowOf(RuntimeEnvironment.getApplication()).checkActivities(false);
                main.dismiss();
            }
        }
    }

    @Test public void signInSuccessAndReplacedLinkCloseTheQRCode() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            AtomicReference<String> status = new AtomicReference<>(login("https://example.invalid/one"));
            new PrivateNetworks(screen, false, false, status::get);
            Dialog main = ShadowDialog.getLatestDialog();
            shadowOf(RuntimeEnvironment.getApplication()).checkActivities(true);
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                rows.getChildAt(1).performClick();
                Dialog first = ShadowDialog.getLatestDialog();
                assertNotSame(main, first);
                assertTrue(first.isShowing());

                status.set(online("100.64.0.2"));
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertFalse("sign-in success closes the code", first.isShowing());
                assertTrue(main.isShowing());

                status.set(login("https://example.invalid/two"));
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                rows = main.findViewById(R.id.network_memberships);
                assertEquals(3, rows.getChildCount());
                rows.getChildAt(1).performClick();
                Dialog second = ShadowDialog.getLatestDialog();
                assertNotSame(main, second);
                assertTrue(second.isShowing());

                status.set(login("https://example.invalid/three"));
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertFalse("a replaced or expired link closes the code", second.isShowing());
                assertTrue(main.isShowing());
            } finally {
                shadowOf(RuntimeEnvironment.getApplication()).checkActivities(false);
                main.dismiss();
            }
        }
    }

    @Test public void tvWithAStubBrowserSkipsItAndShowsTheSignInCode() throws Exception {
        ShadowPackageManager pm = shadowOf(RuntimeEnvironment.getApplication().getPackageManager());
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String url = "https://example.invalid/tv";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            rows.getChildAt(1).performClick();
            assertNull("a TV must not open the system stub browser", shadowOf(screen).getNextStartedActivity());
            Dialog code = ShadowDialog.getLatestDialog();
            assertNotSame(main, code);
            assertTrue(code.isShowing());
            ImageView picture = code.findViewById(R.id.network_login_code);
            assertNotNull(picture);
            Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
            assertEquals(url, decode(bitmap));
            main.dismiss();
        } finally {
            pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        }
    }

    @Test public void fireTvWithAStubBrowserAlsoSkipsItAndShowsTheSignInCode() {
        ShadowPackageManager pm = shadowOf(RuntimeEnvironment.getApplication().getPackageManager());
        pm.setSystemFeature("amazon.hardware.fire_tv", true);
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String url = "https://example.invalid/fire";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            rows.getChildAt(1).performClick();
            assertNull("Fire TV must not open the system stub browser", shadowOf(screen).getNextStartedActivity());
            Dialog code = ShadowDialog.getLatestDialog();
            assertNotSame(main, code);
            assertTrue(code.isShowing());
            main.dismiss();
        } finally {
            pm.setSystemFeature("amazon.hardware.fire_tv", false);
        }
    }

    @Test @Config(qualifiers = "television")
    public void televisionUiModeSkipsAStubBrowserAndShowsTheSignInCode() throws Exception {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String url = "https://example.invalid/tv-box";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            rows.getChildAt(1).performClick();
            assertNull("a television uiMode must not open the system stub browser",
                    shadowOf(screen).getNextStartedActivity());
            Dialog code = ShadowDialog.getLatestDialog();
            assertNotSame(main, code);
            assertTrue(code.isShowing());
            ImageView picture = code.findViewById(R.id.network_login_code);
            assertNotNull(picture);
            Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
            assertEquals(url, decode(bitmap));
            main.dismiss();
        }
    }

    @Test
    public void tvLayoutOnAPhoneStillOpensTheSignInLinkInTheBrowser() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(AppTheme.UI_MODE, AppTheme.UI_MODE_TV).commit();
        try (var controller = Robolectric.buildActivity(ScaledScreen.class).setup()) {
            ScaledScreen screen = controller.get();
            assertEquals(Configuration.UI_MODE_TYPE_TELEVISION,
                    screen.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK);
            assertEquals(Configuration.UI_MODE_TYPE_NORMAL,
                    app.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK);
            String url = "https://example.invalid/phone-tv-layout";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            rows.getChildAt(1).performClick();
            Intent opened = shadowOf(screen).getNextStartedActivity();
            assertNotNull("TV layout override on a phone must still open the browser", opened);
            assertEquals(url, opened.getDataString());
            assertSame("TV layout override on a phone must not show a QR dialog", main, ShadowDialog.getLatestDialog());
            main.dismiss();
        } finally {
            PreferenceManager.getDefaultSharedPreferences(app).edit().remove(AppTheme.UI_MODE).commit();
        }
    }

    @Test @Config(qualifiers = "television")
    public void handheldLayoutOnATelevisionStillShowsTheSignInCode() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putString(AppTheme.UI_MODE, AppTheme.UI_MODE_HANDHELD).commit();
        try (var controller = Robolectric.buildActivity(ScaledScreen.class).setup()) {
            ScaledScreen screen = controller.get();
            assertEquals(Configuration.UI_MODE_TYPE_NORMAL,
                    screen.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK);
            assertEquals(Configuration.UI_MODE_TYPE_TELEVISION,
                    app.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK);
            String url = "https://example.invalid/tv-handheld-layout";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            LinearLayout rows = main.findViewById(R.id.network_memberships);
            rows.getChildAt(1).performClick();
            assertNull("handheld layout override on a TV must still skip the stub browser",
                    shadowOf(screen).getNextStartedActivity());
            Dialog code = ShadowDialog.getLatestDialog();
            assertNotSame(main, code);
            assertTrue(code.isShowing());
            ImageView picture = code.findViewById(R.id.network_login_code);
            assertNotNull(picture);
            Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
            assertEquals(url, decode(bitmap));
            main.dismiss();
        } finally {
            PreferenceManager.getDefaultSharedPreferences(app).edit().remove(AppTheme.UI_MODE).commit();
        }
    }

    @Test public void tvWithoutABrowserShowsTheSignInCode() throws Exception {
        ShadowPackageManager pm = shadowOf(RuntimeEnvironment.getApplication().getPackageManager());
        pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        shadowOf(RuntimeEnvironment.getApplication()).checkActivities(true);
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String url = "https://example.invalid/tv-no-browser";
            new PrivateNetworks(screen, false, false, () -> login(url));
            Dialog main = ShadowDialog.getLatestDialog();
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                rows.getChildAt(1).performClick();
                assertNull(shadowOf(screen).getNextStartedActivity());
                Dialog code = ShadowDialog.getLatestDialog();
                assertNotSame(main, code);
                assertTrue(code.isShowing());
                ImageView picture = code.findViewById(R.id.network_login_code);
                assertNotNull(picture);
                Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
                assertEquals(url, decode(bitmap));
            } finally {
                main.dismiss();
            }
        } finally {
            shadowOf(RuntimeEnvironment.getApplication()).checkActivities(false);
            pm.setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        }
    }

    @Test public void signInCodeIsHiddenFromRecentApps() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            new PrivateNetworks(screen, false, false, () -> login("https://example.invalid/once"));
            Dialog main = ShadowDialog.getLatestDialog();
            shadowOf(RuntimeEnvironment.getApplication()).checkActivities(true);
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                rows.getChildAt(1).performClick();
                Dialog code = ShadowDialog.getLatestDialog();
                assertNotSame(main, code);
                assertTrue(code.isShowing());
                assertTrue("the sign-in code must stay out of recent apps",
                        (code.getWindow().getAttributes().flags & WindowManager.LayoutParams.FLAG_SECURE) != 0);
            } finally {
                shadowOf(RuntimeEnvironment.getApplication()).checkActivities(false);
                main.dismiss();
            }
        }
    }

    @Test public void recreatingActivityClosesTheSignInQRCode() {
        AtomicReference<String> status = new AtomicReference<>(login("https://example.invalid/once"));
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            new PrivateNetworks(controller.get(), false, false, status::get);
            Dialog main = ShadowDialog.getLatestDialog();
            shadowOf(RuntimeEnvironment.getApplication()).checkActivities(true);
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                rows.getChildAt(1).performClick();
                Dialog code = ShadowDialog.getLatestDialog();
                assertNotSame(main, code);
                assertTrue(code.isShowing());

                controller.recreate();
                assertFalse(code.isShowing());
                assertFalse(main.isShowing());
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertFalse(ShadowDialog.getLatestDialog().isShowing());
            } finally {
                shadowOf(RuntimeEnvironment.getApplication()).checkActivities(false);
            }
        }
    }

    @Test public void signingInAgainFetchesAndOpensAFreshLink() throws Exception {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            new PrivateNetworks(screen, false, false, () ->
                    "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"login\",\"again\":true,"
                    + "\"detail\":\"https://example.invalid/old\"}]", id -> {
                assertEquals("a", id);
                return "https://example.invalid/fresh";
            });
            Dialog dialog = ShadowDialog.getLatestDialog();
            LinearLayout rows = dialog.findViewById(R.id.network_memberships);
            assertEquals(screen.getString(R.string.private_networks_login_again),
                    ((TextView) rows.getChildAt(1)).getText().toString());
            rows.getChildAt(1).performClick();
            long deadline = System.currentTimeMillis() + 3000;
            Intent started = null;
            while (started == null && System.currentTimeMillis() < deadline) {
                shadowOf(Looper.getMainLooper()).idle();
                started = shadowOf(screen).getNextStartedActivity();
                if (started == null) Thread.sleep(10);
            }
            assertNotNull(started);
            assertEquals("https://example.invalid/fresh", started.getDataString());
            dialog.dismiss();
        }
    }

    @Test public void signingInAgainShowsErrorsInsteadOfOpeningAnExpiredLink() throws Exception {
        for (String reply : new String[] {"Invalid sign-in address", ""}) {
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                Screen screen = controller.get();
                new PrivateNetworks(screen, false, false, () ->
                        "[{\"id\":\"a\",\"provider\":\"tailscale\",\"state\":\"login\",\"again\":true,"
                        + "\"detail\":\"https://example.invalid/expired\"}]", id -> {
                    assertEquals("a", id);
                    return reply;
                });
                Dialog dialog = ShadowDialog.getLatestDialog();
                LinearLayout rows = dialog.findViewById(R.id.network_memberships);
                TextView problem = dialog.findViewById(R.id.network_problem);
                rows.getChildAt(1).performClick();
                long deadline = System.currentTimeMillis() + 3000;
                while (problem.getVisibility() != View.VISIBLE
                        && shadowOf(screen).getNextStartedActivity() == null
                        && System.currentTimeMillis() < deadline) {
                    shadowOf(Looper.getMainLooper()).idle();
                    Thread.sleep(10);
                }
                shadowOf(Looper.getMainLooper()).idle();
                assertNull("must not open stale link for reply: " + reply,
                        shadowOf(screen).getNextStartedActivity());
                assertEquals(View.VISIBLE, problem.getVisibility());
                assertEquals(
                        reply.isEmpty()
                                ? screen.getString(R.string.private_networks_browser)
                                : screen.getString(R.string.private_networks_error_login),
                        problem.getText().toString());
                dialog.dismiss();
            }
        }
    }

    @Test @Config(qualifiers = "television")
    public void tvQrSignInWithRefreshOpensFreshLinkAndStaysOpen() throws Exception {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String oldUrl = "https://example.invalid/tv-old";
            String freshUrl = "https://example.invalid/tv-fresh";
            AtomicReference<String> status = new AtomicReference<>(login(oldUrl));
            new PrivateNetworks(screen, false, false, status::get, id -> {
                assertEquals("a", id);
                status.set(login(freshUrl));
                return freshUrl;
            });
            Dialog main = ShadowDialog.getLatestDialog();
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                rows.getChildAt(1).performClick();
                long deadline = System.currentTimeMillis() + 3000;
                Dialog code = main;
                while (code == main && System.currentTimeMillis() < deadline) {
                    shadowOf(Looper.getMainLooper()).idle();
                    code = ShadowDialog.getLatestDialog();
                    if (code == main) Thread.sleep(10);
                }
                assertNotSame("TV sign-in must open a QR dialog", main, code);
                assertTrue(code.isShowing());
                assertNull(shadowOf(screen).getNextStartedActivity());
                ImageView picture = code.findViewById(R.id.network_login_code);
                assertNotNull(picture);
                Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
                assertEquals(freshUrl, decode(bitmap));

                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertTrue("refresh with matching fresh URL must keep the QR dialog open", code.isShowing());

                status.set(online("100.64.0.2"));
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertFalse("sign-in completion closes the QR dialog", code.isShowing());
                assertTrue(main.isShowing());
            } finally {
                main.dismiss();
            }
        }
    }

    @Test @Config(qualifiers = "television")
    public void rapidDoubleClickOnSignInTriggersLoginOnlyOnce() throws Exception {
        CountDownLatch entered = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        AtomicInteger calls = new AtomicInteger();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            String freshUrl = "https://example.invalid/tv-once";
            AtomicReference<String> status = new AtomicReference<>(login("https://example.invalid/tv-old"));
            new PrivateNetworks(screen, false, false, status::get, id -> {
                calls.incrementAndGet();
                entered.countDown();
                try {
                    release.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                status.set(login(freshUrl));
                return freshUrl;
            });
            Dialog main = ShadowDialog.getLatestDialog();
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                View signIn = rows.getChildAt(1);
                signIn.performClick();
                assertFalse("sign-in button should disable while a request is in flight", signIn.isEnabled());
                signIn.performClick();
                signIn.performClick();
                assertTrue(entered.await(5, TimeUnit.SECONDS));

                // A polling tick while login.apply is in flight must neither re-enable nor cancel it.
                ShadowLooper.idleMainLooper(1100, TimeUnit.MILLISECONDS);
                assertFalse(signIn.isEnabled());

                release.countDown();
                long deadline = System.currentTimeMillis() + 3000;
                Dialog code = main;
                while (code == main && System.currentTimeMillis() < deadline) {
                    shadowOf(Looper.getMainLooper()).idle();
                    code = ShadowDialog.getLatestDialog();
                    if (code == main) Thread.sleep(10);
                }
                shadowOf(Looper.getMainLooper()).idle();
                assertEquals(1, calls.get());
                assertNotSame(main, code);
                assertTrue(code.isShowing());
                assertTrue("sign-in button re-enables once login.apply finishes", signIn.isEnabled());
                ImageView picture = code.findViewById(R.id.network_login_code);
                assertNotNull(picture);
                Bitmap bitmap = ((BitmapDrawable) picture.getDrawable()).getBitmap();
                assertEquals(freshUrl, decode(bitmap));
            } finally {
                release.countDown();
                main.dismiss();
            }
        }
    }

    @Test @Config(qualifiers = "television")
    public void removingProfileWhileSignInIsInFlightSuppressesStaleQrDialog() throws Exception {
        CountDownLatch loginEntered = new CountDownLatch(1);
        CountDownLatch releaseLogin = new CountDownLatch(1);
        CountDownLatch removeDone = new CountDownLatch(1);
        AtomicInteger removeCalls = new AtomicInteger();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen screen = controller.get();
            AtomicReference<String> status = new AtomicReference<>(login("https://example.invalid/tv-old"));
            new PrivateNetworks(screen, false, false, status::get, id -> {
                loginEntered.countDown();
                try {
                    releaseLogin.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                return "https://example.invalid/tv-stale";
            }, id -> {
                assertEquals("a", id);
                removeCalls.incrementAndGet();
                status.set("[]");
                removeDone.countDown();
                return "";
            });
            Dialog main = ShadowDialog.getLatestDialog();
            try {
                LinearLayout rows = main.findViewById(R.id.network_memberships);
                TextView problem = main.findViewById(R.id.network_problem);
                rows.getChildAt(1).performClick();
                assertTrue(loginEntered.await(5, TimeUnit.SECONDS));

                // Click Remove and confirm while login.apply is still blocked on EDITS.
                rows.getChildAt(2).performClick();
                Dialog confirm = ShadowDialog.getLatestDialog();
                assertNotSame(main, confirm);
                assertTrue(confirm instanceof AlertDialog);
                ((AlertDialog) confirm).getButton(AlertDialog.BUTTON_POSITIVE).performClick();
                shadowOf(Looper.getMainLooper()).idle();
                assertEquals(View.GONE, rows.getVisibility());
                assertEquals(View.VISIBLE, problem.getVisibility());
                assertEquals(screen.getString(R.string.native_applying), problem.getText().toString());

                releaseLogin.countDown();
                assertTrue(removeDone.await(5, TimeUnit.SECONDS));
                long deadline = System.currentTimeMillis() + 3000;
                while (rows.getVisibility() != View.VISIBLE && System.currentTimeMillis() < deadline) {
                    shadowOf(Looper.getMainLooper()).idle();
                    Thread.sleep(10);
                }
                shadowOf(Looper.getMainLooper()).idle();
                assertEquals(1, removeCalls.get());
                assertEquals(View.VISIBLE, rows.getVisibility());
                assertEquals(0, rows.getChildCount());
                for (Dialog shown : ShadowDialog.getShownDialogs()) {
                    assertNull("stale login.apply must never open a QR dialog after edit()",
                            shown.findViewById(R.id.network_login_code));
                }
                assertTrue(main.isShowing());
            } finally {
                releaseLogin.countDown();
                main.dismiss();
            }
        }
    }
}
