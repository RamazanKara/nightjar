/** Opt-in whole-screen captures of Work reached through the actual Home and PC library controls. */
package com.limelight.console;

import static com.limelight.console.HomeDestinationsTest.capabilities;
import static com.limelight.console.WorkDestinationTest.INTERRUPTED;
import static com.limelight.console.WorkDestinationTest.SAVED_WORKSPACE;
import static com.limelight.console.WorkDestinationTest.destinationsOf;
import static com.limelight.console.WorkDestinationTest.showHostsOnHome;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.preference.PreferenceManager;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Gravity;
import android.view.inputmethod.EditorInfo;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.Json;
import com.limelight.ui.AppTheme;
import com.limelight.ui.Motion;
import com.limelight.ui.ScreenShots;
import com.limelight.workstation.WorkHostState;
import com.limelight.workstation.WorkInputRouter;
import com.limelight.workstation.WorkLifecycleDialogs;
import com.limelight.workstation.WorkSessionBridge;
import com.limelight.workstation.WorkSubViews;
import com.limelight.workstation.WorkSurfaceHost;
import com.limelight.workstation.WorkTestBridge;
import com.limelight.workstation.WorkspaceBindings;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.io.File;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class WorkDestinationPreviewTest extends HomeShellCase {
    private static final String PHONE = "w393dp-h851dp-port";
    private static final String HANDHELD = "w960dp-h540dp-land";
    private final List<String> invalidated = new ArrayList<>();
    private File directory;

    @Before public void captures() {
        directory = ScreenShots.directory("work");
    }

    @After public void resetWork() {
        KnownCapabilities.clear();
        RuntimeEnvironment.setFontScale(1f);
        context.getSharedPreferences("home_destinations", Context.MODE_PRIVATE).edit().clear().commit();
    }

    private void capture(Activity screen, String name) throws IOException {
        DisplayMetrics size = screen.getResources().getDisplayMetrics();
        ScreenShots.capture(screen, size.widthPixels, size.heightPixels, new File(directory, name + ".png"));
    }

    private HomeDestinations open(HomeShellTest.Home screen, ComputerDetails... pcs) throws Exception {
        for (ComputerDetails pc : pcs) capabilities(pc, true, true);
        showHostsOnHome(screen, temporary.newFolder(), invalidated, pcs);
        screen.findViewById(R.id.shell_work).performClick();
        HomeDestinations destinations = destinationsOf(screen);
        assertTrue(destinations.showingWork());
        assertTrue(screen.findViewById(R.id.home_work_status).isShown());
        assertEquals(screen.getString(R.string.ws_no_active_session),
                destinations.workView().sessionStatusView().getText().toString());
        assertNull(nextStarted(screen));
        return destinations;
    }

    private void guidance(String name, float scale, boolean landscape) throws Exception {
        RuntimeEnvironment.setFontScale(scale);
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = open(screen, nativeHost("studio", "Studio PC", true)).workView();
            if (landscape) {
                // In reverse landscape the camera inset is on the right.
                ViewCompat.dispatchApplyWindowInsets(screen.getWindow().getDecorView(), new WindowInsetsCompat.Builder()
                        .setInsets(WindowInsetsCompat.Type.systemBars(), Insets.of(0, 0, 96, 32)).build());
            }
            capture(screen, name);
            if (scale >= 2f) {
                View last = view.pcsButton();
                last.requestRectangleOnScreen(new Rect(0, 0, last.getWidth(), last.getHeight()), true);
                capture(screen, name + "-actions");
                Rect visible = new Rect();
                assertTrue(last.getGlobalVisibleRect(visible));
                assertTrue(visible.height() >= last.getHeight());
            }
            view.refreshButton().performClick();
            assertEquals(List.of("studio"), invalidated);
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            assertNull(nextStarted(screen));
        }
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void phoneNight() throws Exception {
        guidance("phone-night", 1f, false);
    }

    @Test @Config(qualifiers = PHONE + "-notnight-xhdpi")
    public void phoneDay() throws Exception {
        guidance("phone-day", 1f, false);
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void phoneHighContrast() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        guidance("phone-high-contrast", 1.3f, false);
    }

    @Test @Config(qualifiers = "de-" + PHONE + "-night-xhdpi")
    public void phoneGerman() throws Exception {
        guidance("phone-de-large", 2f, false);
    }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void phoneReverseInsets() throws Exception {
        guidance("phone-landscape-de-large", 2f, true);
    }

    @Test @Config(qualifiers = "ja-" + HANDHELD + "-night-xhdpi")
    public void handheldJapanese() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString(AppTheme.THEME, AppTheme.THEME_OLED_BLACK)
                .putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        guidance("handheld-ja-oled", 1f, false);
    }

    @Test @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void switchToAnotherOnlinePc() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString(Motion.REDUCE_MOTION, Motion.REDUCE).putBoolean("checkbox_quick_resume", true).commit();
        ComputerDetails studio = nativeHost("studio", "Studio PC", true);
        ComputerDetails gaming = nativeHost("gaming", "Gaming PC", true);
        gaming.runningGameId = 7;
        gaming.runningGameUuid = "g7";
        context.getSharedPreferences("home_destinations", Context.MODE_PRIVATE).edit()
                .putBoolean(gaming.uuid, true).commit();
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView work = open(screen, studio, gaming).workView();
            assertEquals(studio.name, work.titleView().getText().toString());
            capture(screen, "phone-multiple-pcs");
            work.pcsButton().performClick();
            capture(screen, "phone-switcher");
            HostSheet sheet = screen.findViewById(R.id.host_sheet);
            assertTrue(sheet.isOpen());
            ViewGroup rows = sheet.findViewById(R.id.host_sheet_rows);
            assertEquals(2, rows.getChildCount());
            for (int i = 0; i < rows.getChildCount(); i++) {
                View row = rows.getChildAt(i);
                TextView name = row.findViewById(R.id.host_row_name);
                if (gaming.name.contentEquals(name.getText())) {
                    row.performClick();
                    break;
                }
            }
            assertFalse(sheet.isOpen());
            assertNull(nextStarted(screen));
            assertTrue(screen.woken.isEmpty());
            assertTrue(destinationsOf(screen).showingWork());
            assertEquals(gaming.name, work.titleView().getText().toString());
            capture(screen, "phone-switched-pc");
            HomeDestinations switched = destinationsOf(screen);
            switched.setBindingFactory((activity, handle) ->
                    WorkspaceBindings.fake(activity, handle, action -> SAVED_WORKSPACE));
            switched.workspaceChanged(gaming.uuid, 82);
            capture(screen, "phone-fixture-workspace");
            WorkDestinationTest.panelButton(switched.workView(), R.string.ws_rename).performClick();
            capture(screen, "phone-fixture-rename");
            WorkDestinationTest.panelButton(switched.workView(), R.string.ws_cancel).performClick();
            assertNull(nextStarted(screen));
        }
    }

    @Test @Config(qualifiers = HANDHELD + "-night-xhdpi")
    public void handheldLivePanelFixture() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            HomeDestinations destinations = open(screen, pc);
            capture(screen, "handheld");
            // Only the bridge is a fixture. The binding, action dispatch and UI are the shipping code.
            AtomicReference<String> projection = new AtomicReference<>(SAVED_WORKSPACE);
            destinations.setBindingFactory((activity, handle) ->
                    WorkspaceBindings.fake(activity, handle, action -> projection.get()));
            destinations.workspaceChanged(pc.uuid, 41);
            capture(screen, "handheld-fixture-workspace");
            projection.set(INTERRUPTED);
            WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_refresh).performClick();
            capture(screen, "handheld-fixture-interrupted");
            projection.set(SAVED_WORKSPACE);
            WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_retry).performClick();
            WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_restore).performClick();
            capture(screen, "handheld-fixture-confirm");
            WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_cancel).performClick();
            projection.set(null);
            WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_refresh).performClick();
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            capture(screen, "handheld-fixture-lost");
        }
    }

    @Test @Config(qualifiers = HANDHELD + "-television-night-xhdpi")
    public void tvHighContrastFocus() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = open(screen, nativeHost("studio", "Studio PC", true)).workView();
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(view.detailsButton().requestFocusFromTouch());
            capture(screen, "tv-high-contrast-focus");
            WorkDestinationTest.press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(view.refreshButton().hasFocus());
            capture(screen, "tv-high-contrast-refresh");
        }
    }

    @Test @Config(qualifiers = HANDHELD + "-television-night-xhdpi")
    public void tvDpadAndRevocation() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            HomeDestinations destinations = open(screen, pc);
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(screen.findViewById(R.id.shell_work).requestFocusFromTouch());
            WorkDestinationTest.press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(destinations.workView().detailsButton().hasFocus());
            capture(screen, "tv-details-focus");
            WorkDestinationTest.press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(destinations.workView().refreshButton().hasFocus());
            capture(screen, "tv-refresh-focus");
            capabilities(pc, false, true);
            assertTrue(screen.findViewById(R.id.shell_home).hasFocus());
            capture(screen, "tv-revoked");
            capabilities(pc, true, true);
            assertTrue(destinations.showingWork());
            capture(screen, "tv-recovered");
            AtomicReference<String> projection = new AtomicReference<>(SAVED_WORKSPACE);
            destinations.setBindingFactory((activity, handle) ->
                    WorkspaceBindings.fake(activity, handle, action -> projection.get()));
            destinations.workspaceChanged(pc.uuid, 47);
            View refresh = WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_refresh);
            assertTrue(refresh.requestFocus());
            capture(screen, "tv-fixture-workspace");
            View restore = WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_restore);
            Rect available = new Rect();
            assertTrue(restore.getGlobalVisibleRect(available));
            assertEquals(restore.getHeight(), available.height());
            projection.set(INTERRUPTED);
            refresh.performClick();
            capture(screen, "tv-fixture-retry");
            assertTrue(WorkDestinationTest.panelButton(destinations.workView(), R.string.ws_retry).hasFocus());
            destinations.workspaceChanged(pc.uuid, 0);
            assertTrue(destinations.workView().gamesButton().requestFocus());
            WorkDestinationTest.press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            capture(screen, "tv-games-focus");
            assertTrue(screen.findViewById(R.id.shell_home).hasFocus());
        }
    }

    private void picture(String name) throws Exception {
        // Capture the selected Work tab after its pill has reached it.
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        if (name.endsWith("-DE")) RuntimeEnvironment.setFontScale(1.3f);
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            WorkDestinationView view = open(screen, pc).workView();
            view.bindHostState(WorkDestinationTest.connectedWork(context, pc, new NativeApiFixtures.FakeTransport()));
            WorkSurfaceHost host = view.primarySurfaceHost();
            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            boolean phone = name.equals("Phone-Dark");
            boolean hint = phone || name.equals("Tv-Dark");
            context.getSharedPreferences("FirstRun", Context.MODE_PRIVATE).edit()
                    .putBoolean("work_full_screen_seen", !hint).commit();
            org.robolectric.Shadows.shadowOf(screen.getPackageManager()).setSystemFeature(
                    PackageManager.FEATURE_TOUCHSCREEN, !name.startsWith("Tv"));
            boolean fixed = name.contains("Fixed");
            int width = fixed ? 1920 : size.widthPixels;
            int height = fixed ? 1080 : size.heightPixels;
            host.setSurfaceTarget(1, 1, width, height);
            host.setFrameSize(width, height);
            host.setBlanked(false);
            // There is no decoder in these captures. Draw only in the actual output rectangle.
            host.addView(new View(screen) {
                @Override protected void onDraw(Canvas canvas) {
                    View video = host.surfaceView();
                    canvas.translate(video.getLeft(), video.getTop());
                    canvas.scale(video.getWidth() / (float) width, video.getHeight() / (float) height);
                    float unit = Math.min(width, height) / 9f;
                    Paint brush = new Paint(Paint.ANTI_ALIAS_FLAG);
                    brush.setColor(0xff324754);
                    canvas.drawRect(0, 0, width, height, brush);
                    brush.setStrokeWidth(3);
                    brush.setColor(0xff55717b);
                    for (float x = 0; x <= width; x += unit) canvas.drawLine(x, 0, x, height, brush);
                    for (float y = 0; y <= height; y += unit) canvas.drawLine(0, y, width, y, brush);
                    brush.setStyle(Paint.Style.STROKE);
                    brush.setColor(0xffbdd3d9);
                    canvas.drawCircle(width / 2f, height / 2f, unit * 2.5f, brush);
                    brush.setStyle(Paint.Style.FILL);
                    brush.setTextSize(unit * .55f);
                    brush.setTextAlign(Paint.Align.CENTER);
                    canvas.drawText(width + " × " + height, width / 2f, height / 2f + unit * .18f, brush);
                    if (host.isTextInputEnabled()) {
                        brush.setColor(0xfff2f4f6);
                        canvas.drawRect(0, height - unit, width, height, brush);
                        brush.setColor(0xff1a252c);
                        canvas.drawText("Typing here|", width / 2f, height - unit * .3f, brush);
                    }
                }
            });
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            capture(screen, name + "-page");
            View expand = view.viewport.expandButton();
            assertTrue(expand.isShown());
            assertTrue(expand.performClick());
            if (hint) {
                capture(screen, name + "-hint");
                assertTrue(screen.findViewById(R.id.streamMenuHint).performClick());
            }
            capture(screen, name + "-full");
            assertTrue(view.viewport.full());
            if (phone) {
                host.setInputRouter(new WorkInputRouter(new WorkTestBridge(), null));
                host.toggleKeyboard();
                assertTrue(host.onCreateInputConnection(new EditorInfo()).commitText("Typing here", 1));
                // Robolectric has no IME window. Reserve and label its inset over the actual page.
                int heightIme = Math.round(320 * size.density);
                ViewCompat.dispatchApplyWindowInsets(screen.findViewById(android.R.id.content),
                        new WindowInsetsCompat.Builder()
                                .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, heightIme)).build());
                TextView keyboard = new TextView(screen);
                keyboard.setBackgroundColor(0xff292932);
                keyboard.setTextColor(0xfff4f4f6);
                keyboard.setGravity(Gravity.CENTER);
                keyboard.setText("System keyboard area · 320 dp");
                ((FrameLayout) screen.getWindow().getDecorView()).addView(keyboard,
                        new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, heightIme, Gravity.BOTTOM));
                capture(screen, name + "-keyboard");
                assertEquals(size.heightPixels - heightIme, host.getHeight());
            }
            screen.getOnBackPressedDispatcher().onBackPressed();
            assertFalse(view.viewport.full());
        }
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-night-xhdpi")
    public void picturePhoneDark() throws Exception { picture("Phone-Dark"); }

    @Test @Config(qualifiers = "w393dp-h851dp-port-notnight-xhdpi")
    public void picturePhoneLight() throws Exception { picture("Phone-Light"); }

    @Test @Config(qualifiers = "w851dp-h393dp-land-night-xhdpi")
    public void picturePhoneWideDark() throws Exception { picture("PhoneWide-Dark"); }

    @Test @Config(qualifiers = "w851dp-h393dp-land-notnight-xhdpi")
    public void picturePhoneWideLight() throws Exception { picture("PhoneWide-Light"); }

    @Test @Config(qualifiers = "w854dp-h1280dp-port-night-xhdpi")
    public void pictureTabletDark() throws Exception { picture("Tablet-Dark"); }

    @Test @Config(qualifiers = "w854dp-h1280dp-port-notnight-xhdpi")
    public void pictureTabletLight() throws Exception { picture("Tablet-Light"); }

    @Test @Config(qualifiers = "w1280dp-h854dp-land-night-xhdpi")
    public void pictureTabletWideDark() throws Exception { picture("TabletWide-Dark"); }

    @Test @Config(qualifiers = "w1280dp-h854dp-land-notnight-xhdpi")
    public void pictureTabletWideLight() throws Exception { picture("TabletWide-Light"); }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void pictureTvDark() throws Exception { picture("Tv-Dark"); }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-notnight-xhdpi")
    public void pictureTvLight() throws Exception { picture("Tv-Light"); }

    @Test @Config(qualifiers = "de-w393dp-h851dp-port-night-xhdpi")
    public void picturePhoneDarkGerman() throws Exception { picture("Phone-Dark-DE"); }

    @Test @Config(qualifiers = "de-w393dp-h851dp-port-notnight-xhdpi")
    public void picturePhoneLightGerman() throws Exception { picture("Phone-Light-DE"); }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void picturePhoneWideDarkGerman() throws Exception { picture("PhoneWide-Dark-DE"); }

    @Test @Config(qualifiers = "de-w851dp-h393dp-land-notnight-xhdpi")
    public void picturePhoneWideLightGerman() throws Exception { picture("PhoneWide-Light-DE"); }

    @Test @Config(qualifiers = "de-w854dp-h1280dp-port-night-xhdpi")
    public void pictureTabletDarkGerman() throws Exception { picture("Tablet-Dark-DE"); }

    @Test @Config(qualifiers = "de-w854dp-h1280dp-port-notnight-xhdpi")
    public void pictureTabletLightGerman() throws Exception { picture("Tablet-Light-DE"); }

    @Test @Config(qualifiers = "de-w1280dp-h854dp-land-night-xhdpi")
    public void pictureTabletWideDarkGerman() throws Exception { picture("TabletWide-Dark-DE"); }

    @Test @Config(qualifiers = "de-w1280dp-h854dp-land-notnight-xhdpi")
    public void pictureTabletWideLightGerman() throws Exception { picture("TabletWide-Light-DE"); }

    @Test @Config(qualifiers = "w737dp-h829dp-port-night-xhdpi")
    public void pictureFoldDark() throws Exception { picture("Fold-Dark"); }

    @Test @Config(qualifiers = "de-w737dp-h829dp-port-night-xhdpi")
    public void pictureFoldDarkGerman() throws Exception { picture("Fold-Dark-DE"); }

    @Test @Config(qualifiers = "w737dp-h829dp-port-notnight-xhdpi")
    public void pictureFoldLight() throws Exception { picture("Fold-Light"); }

    @Test @Config(qualifiers = "de-w737dp-h829dp-port-notnight-xhdpi")
    public void pictureFoldLightGerman() throws Exception { picture("Fold-Light-DE"); }

    @Test @Config(qualifiers = "de-w960dp-h540dp-land-television-night-xhdpi")
    public void pictureTvDarkGerman() throws Exception { picture("Tv-Dark-DE"); }

    @Test @Config(qualifiers = "de-w960dp-h540dp-land-television-notnight-xhdpi")
    public void pictureTvLightGerman() throws Exception { picture("Tv-Light-DE"); }

    @Test @Config(qualifiers = "w1280dp-h854dp-land-night-xhdpi")
    public void pictureTabletFixedDesktop() throws Exception { picture("TabletWide-Fixed-Dark"); }

    private void browserInvite(String name) throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            WorkDestinationView work = open(screen, pc).workView();
            NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
            WorkHostState state = WorkDestinationTest.connectedWork(context, pc, transport);
            work.bindHostState(state);
            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            View toggle = WorkDestinationTest.panelButton(work, R.string.ws_browser_invite);
            assertTrue(toggle.performClick());
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            View create = WorkDestinationTest.panelButton(work, R.string.ws_browser_create);
            assertTrue(create.isEnabled());
            View panel = (View) toggle.getParent();
            panel.requestRectangleOnScreen(new Rect(0, 0, panel.getWidth(), panel.getHeight()), true);
            capture(screen, name);
            transport.reply("studio", "workstation.browser", NativeApiFixtures.ok(
                    "{\"generation\":2,\"revision\":8,\"request_id\":2,\"grants\":[],"
                            + "\"issued\":{\"token\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"expires_unix_ms\":"
                            + (System.currentTimeMillis() + 3_600_000L) + "}}"));
            assertTrue(create.performClick());
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            View reveal = WorkDestinationTest.panelButton(work, R.string.ws_browser_show);
            assertTrue(reveal.isEnabled());
            assertTrue(reveal.performClick());
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            work.contentSlot().getViewTreeObserver().dispatchOnPreDraw();
            java.util.ArrayList<View> codes = new java.util.ArrayList<>();
            work.contentSlot().findViewsWithText(codes, "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", View.FIND_VIEWS_WITH_TEXT);
            assertEquals(1, codes.size());
            View code = codes.get(0);
            Rect visible = new Rect();
            assertTrue(code.getGlobalVisibleRect(visible));
            assertEquals(code.getHeight(), visible.height());
            capture(screen, name + "-revealed");
            org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofHours(1));
            work.workSubViews().overviewView().render();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            assertNull(state.issuedBrowserGrant());
            assertFalse(code.isShown());
            assertEquals("", ((TextView) code).getText().toString());
            assertTrue(WorkDestinationTest.panelButton(work, R.string.ws_browser_create).isEnabled());
            capture(screen, name + "-expired");
            assertTrue(WorkDestinationTest.panelButton(work, R.string.ws_browser_7_days).performClick());
            transport.reply("studio", "workstation.browser", NativeApiFixtures.ok(
                    "{\"generation\":2,\"revision\":8,\"request_id\":3,\"grants\":[],"
                            + "\"issued\":{\"token\":\"week\",\"expires_unix_ms\":1}}"));
            assertTrue(WorkDestinationTest.panelButton(work, R.string.ws_browser_create).performClick());
            org.robolectric.shadows.ShadowSystemClock.advanceBy(java.time.Duration.ofHours(2));
            work.workSubViews().overviewView().render();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            capture(screen, name + "-lapsed");
            assertTrue(toggle.performClick());
            transport.reply("studio", "workstation.viewers", NativeApiFixtures.ok(
                    "{\"revision\":9,\"generation\":2,\"request_id\":4,"
                            + "\"viewers\":[{\"visit\":9,\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":1}],"
                            + "\"invitees\":[{\"device\":\"preview-one\",\"name\":\"Studio laptop\"},"
                            + "{\"device\":\"preview-two\",\"name\":\"Alex’s office desktop\",\"invited\":true}]}"));
            assertTrue(WorkDestinationTest.panelButton(work, R.string.ws_viewers_invite).performClick());
            assertEquals(2, state.invitees().size());
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            View invited = WorkDestinationTest.panelButton(work, R.string.ws_viewers_invited);
            invited.requestRectangleOnScreen(new Rect(0, 0, invited.getWidth(), invited.getHeight()), true);
            capture(screen, name + "-viewers");
        }
    }

    /** Every section of a running session, each from its first line. */
    private void sections(String name) throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            HomeDestinations destinations = open(screen, pc);
            WorkDestinationView work = destinations.workView();
            NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
            WorkHostState state = WorkDestinationTest.connectedWork(context, pc, transport);
            state.applyAppsJson(Json.parseObject("{\"revision\":4,\"generation\":2,\"request_id\":3,\"apps\":["
                    + "{\"app_id\":101,\"state\":\"running\",\"presentation\":1},{\"app_id\":202,\"state\":\"closed\"}]}"));
            state.applyManageJson(Json.parseObject("{\"revision\":6,\"generation\":2,\"request_id\":3,"
                    + "\"processes\":[{\"pid\":4298,\"created_unix_ms\":1792303200100,\"kind\":\"app\"}],"
                    + "\"peripherals\":[{\"id\":11,\"class\":\"playback\",\"attached\":true}]}"));
            state.applyDisplaysJson(Json.parseObject("{\"revision\":5,\"generation\":2,\"request_id\":3,\"displays\":["
                    + "{\"id\":1,\"x\":0,\"y\":0,\"width\":1920,\"height\":1080,\"scale_pct\":100,"
                    + "\"orientation\":\"landscape\",\"primary\":true}]}"));
            state.setResourceProfile(WorkHostState.ResourceProfile.CUSTOM);
            destinations.setBindingFactory((activity, handle) ->
                    WorkspaceBindings.fake(activity, handle, action -> SAVED_WORKSPACE));
            destinations.workspaceChanged(pc.uuid, 41);
            work.bindHostState(state);
            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            capture(screen, name + "-top");
            WorkSubViews subViews = work.workSubViews();
            for (String tab : List.of(WorkSubViews.TAB_OVERVIEW, WorkSubViews.TAB_APPLICATIONS, WorkSubViews.TAB_DISPLAYS,
                    WorkSubViews.TAB_DEVICES, WorkSubViews.TAB_PERFORMANCE)) {
                subViews.selectTab(tab);
                ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
                subViews.requestRectangleOnScreen(new Rect(0, 0, subViews.getWidth(), size.heightPixels), true);
                capture(screen, name + "-" + tab.toLowerCase(java.util.Locale.ROOT));
                assertTrue(subViews.tabButton(tab).isSelected());
            }
        }
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void phoneSections() throws Exception {
        sections("phone-sections");
    }

    @Test @Config(qualifiers = "de-" + PHONE + "-notnight-xhdpi")
    public void phoneSectionsGerman() throws Exception {
        RuntimeEnvironment.setFontScale(1.3f);
        sections("phone-sections-de");
    }

    @Test @Config(qualifiers = HANDHELD + "-television-night-xhdpi")
    public void tvSections() throws Exception {
        sections("tv-sections");
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void phoneWorkInvite() throws Exception {
        browserInvite("phone-work-invite");
    }

    @Test @Config(qualifiers = "de-" + PHONE + "-notnight-xhdpi")
    public void phoneWorkInviteGerman() throws Exception {
        RuntimeEnvironment.setFontScale(1.3f);
        browserInvite("phone-work-invite-de");
    }

    /** An opened Fold. */
    @Test @Config(qualifiers = "w768dp-h855dp-port-night-xhdpi")
    public void foldWorkInvite() throws Exception {
        browserInvite("fold-work-invite");
    }

    @Test @Config(qualifiers = "ja-" + HANDHELD + "-night-xhdpi")
    public void handheldWorkInviteJapanese() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString(AppTheme.THEME, AppTheme.THEME_OLED_BLACK).commit();
        browserInvite("handheld-work-invite-ja");
    }

    @Test @Config(qualifiers = HANDHELD + "-television-night-xhdpi")
    public void tvWorkInvite() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        browserInvite("tv-work-invite-hc");
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void phoneWorkFilesWorkflow() throws Exception {
        filesWorkflow("phone-work-files");
    }

    @Test @Config(qualifiers = "de-" + PHONE + "-notnight-xhdpi")
    public void phoneWorkFilesWorkflowGerman() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        filesWorkflow("phone-work-files-de");
    }

    @Test @Config(qualifiers = HANDHELD + "-television-night-xhdpi")
    public void phoneWorkFilesWorkflowTv() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        filesWorkflow("tv-work-files-hc");
    }

    private void filesWorkflow(String name) throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            HomeDestinations destinations = open(screen, pc);
            WorkDestinationView workView = destinations.workView();

            NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
            WorkHostState state = WorkDestinationTest.connectedWork(context, pc, transport);
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            transport.reply("studio", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Project Docs\",\"read_only\":false}]}"));
            state.refreshShares();
            transport.reply("studio", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"entries\":["
                            + "{\"entry_id\":55,\"name\":\"report.pdf\",\"is_dir\":false,\"size\":48120,\"version\":4,\"sha256\":\"" + sha + "\"},"
                            + "{\"entry_id\":56,\"name\":\"Invoices\",\"is_dir\":true}]}"));
            state.openShare(state.shares().get(0));
            state.upsertClipboardFileOffer(new WorkSessionBridge.ClipboardFileOffer(5L,
                    List.of(new WorkSessionBridge.ClipboardFileEntry(3L, 88L, 1L, 128000L, sha, "slides.pdf"))));
            state.applyFileEvent(new WorkSessionBridge.FileEvent(7L, "draft.txt", "download",
                    "resumable", 4096, 16384, null));

            workView.bindHostState(state);
            WorkSubViews subViews = workView.workSubViews();
            assertNotNull(subViews);
            subViews.selectTab(WorkSubViews.TAB_FILES);
            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            // Scroll past the blanked video surface so the Files workflow fills the viewport.
            View filesPage = subViews.filesPage();
            filesPage.requestRectangleOnScreen(
                    new Rect(0, 0, filesPage.getWidth(), Math.min(filesPage.getHeight(), size.heightPixels)),
                    true);
            capture(screen, name + "-workflow");
            int bottom = filesPage.getHeight();
            filesPage.requestRectangleOnScreen(
                    new Rect(0, Math.max(0, bottom - size.heightPixels / 2), filesPage.getWidth(), bottom),
                    true);
            capture(screen, name + "-transfers");
        }
    }

    @Test @Config(qualifiers = PHONE + "-night-xhdpi")
    public void phoneFullDesktopConfirmationDialog() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            ComputerDetails pc = nativeHost("studio", "Studio PC", true);
            HomeDestinations destinations = open(screen, pc);
            WorkDestinationView workView = destinations.workView();

            NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
            HostEndpoint endpoint = HostEndpoint.of(pc, "unique", NativeApiFixtures.crypto());
            WorkHostState state = new WorkHostState(new NativeApiClient(transport, endpoint),
                    Runnable::run, Runnable::run);
            state.applyStatusJson(Json.parseObject("{"
                    + "\"revision\":7,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
                    + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1},"
                    + "\"viewers\":[{\"visit\":9,\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":1},"
                    + "{\"visit\":10,\"role\":\"viewer\",\"device\":\"TV\",\"since_unix_ms\":2}],"
                    + "\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,\"terminal\":true,"
                    + "\"clipboard_read\":true,\"clipboard_write\":true,\"files_read\":true,\"files_write\":true,"
                    + "\"notifications\":true,\"approval_required\":false,\"peripherals\":[\"playback\"]},"
                    + "\"capabilities\":{\"desktop_presentation\":true,\"multi_app\":true},\"displays\":1,\"apps\":2}"));
            // Activate a real controller attachment ticket so the background reflects a live
            // active session rather than a contradictory "No active session" header.
            transport.reply("studio", "workstation.session", NativeApiFixtures.ok(
                    "{\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
                            + "\"attachment_token\":\"preview-token\",\"generation\":2,\"role\":\"control\","
                            + "\"scope\":\"apps\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
            state.start();
            transport.reply("studio", "workstation.viewers", NativeApiFixtures.ok(
                    "{\"revision\":7,\"generation\":2,\"request_id\":2,\"viewers\":["
                            + "{\"visit\":9,\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":1},"
                            + "{\"visit\":10,\"role\":\"viewer\",\"device\":\"TV\",\"since_unix_ms\":2}]}"));
            state.refreshViewers();
            assertTrue(state.hasAttachment());
            assertEquals(2, state.audienceCount());
            workView.bindHostState(state);
            WorkSubViews subViews = workView.workSubViews();
            assertNotNull(subViews);
            subViews.selectTab(WorkSubViews.TAB_APPLICATIONS);

            DisplayMetrics size = screen.getResources().getDisplayMetrics();
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);
            androidx.appcompat.app.AlertDialog dialog = WorkLifecycleDialogs.confirmViewerSharing(
                    screen, state.audienceCount(), () -> { });
            ScreenShots.capture(screen, dialog, size.widthPixels, size.heightPixels,
                    new File(directory, "phone-work-full-desktop-confirm.png"));
            dialog.dismiss();
        }
    }
}
