/** Robolectric tests for the Nightjar Android Work destination actions, PC switching, focus, phone scaling and lifecycle. */
package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.graphics.Rect;
import android.os.Looper;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.AppView;
import com.limelight.PcView;
import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.DesktopGestures;
import com.limelight.ui.ScreenShots;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nvstream.jni.Json;
import com.limelight.workstation.WorkHostState;
import com.limelight.workstation.WorkInputRouter;
import com.limelight.workstation.WorkSessionBridge;
import com.limelight.workstation.WorkSurfaceHost;
import com.limelight.workstation.WorkTestBridge;
import com.limelight.workstation.WorkspaceBindings;
import com.limelight.workstation.WorkspacePanel;

import org.json.JSONObject;
import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.atomic.AtomicReference;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class WorkDestinationTest extends HomeShellCase {
    private static final String READY_SNAPSHOT = "{\"version\":\"1\",\"state\":\"ready\","
            + "\"can_save\":false,\"can_update\":false,\"can_restore\":false,\"entries\":[]}";
    static final String SAVED_WORKSPACE = "{\"version\":\"2\",\"state\":\"ready\","
            + "\"can_save\":true,\"can_update\":true,\"can_restore\":true,\"entries\":["
            + "{\"key\":\"desk\",\"name\":\"Editing suite\",\"template\":\"creative\",\"apps\":3,\"displays\":2}]}";
    static final String INTERRUPTED = "{\"version\":\"3\",\"state\":\"retry\",\"entries\":[]}";

    @After
    public void clearWorkState() {
        KnownCapabilities.clear();
        RuntimeEnvironment.setFontScale(1.0f);
        if (context != null) {
            context.getSharedPreferences("home_destinations", Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    static ComputerManagerService.ComputerManagerBinder trackingBinder(List<String> invalidated,
                                                                       ComputerDetails... paired) {
        return new ComputerManagerService().new ComputerManagerBinder() {
            // Home prunes PCs removed from the manager when the activity resumes.
            @Override public ComputerDetails getComputer(String uuid) {
                for (ComputerDetails pc : paired) if (pc.uuid.equals(uuid)) return pc;
                return null;
            }
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(ComputerManagerListener listener) { }
            @Override public void stopPolling() { }
            @Override public void invalidateStateForComputer(String uuid) { invalidated.add(uuid); }
            @Override public String getUniqueId() { return null; }
            @Override public void waitForPollingStopped() { }
        };
    }

    private HostFeed showHostsOnHome(HomeShellTest.Home screen, List<String> invalidated,
                                     ComputerDetails... pcs) throws Exception {
        return showHostsOnHome(screen, temporary.newFolder(), invalidated, pcs);
    }

    static HostFeed showHostsOnHome(HomeShellTest.Home screen, File directory, List<String> invalidated,
                                    ComputerDetails... pcs) throws Exception {
        HostFeed feed = ReflectionHelpers.getField(screen, "feed");
        ReflectionHelpers.setField(feed, "binder", trackingBinder(invalidated, pcs));
        Set<String> online = new HashSet<>();
        ConsoleRig rig = new ConsoleRig(directory);
        try {
            for (ComputerDetails pc : pcs) {
                feed.update(pc);
                if (pc.state == ComputerDetails.State.ONLINE) online.add(pc.uuid);
                boolean running = pc.hasRunningGame();
                rig.transport.reply(pc.uuid, "library", ok(library("r",
                        game(pc.uuid + "-g1", running ? pc.runningGameId : 1,
                                running ? "Redline" : "Orbit", null, running))));
                rig.transport.reply(pc.uuid, "session", ok(running
                        ? NativeApiFixtures.session("streaming", "you",
                                "{\"install_id\":\"" + pc.uuid + "-g1\",\"app_id\":" + pc.runningGameId
                                        + ",\"title\":\"Redline\"}", "[]")
                        : NativeApiFixtures.IDLE));
            }
            ConsoleSnapshot snapshot = rig.repository.refresh(Arrays.asList(pcs));
            HomeModel model = HomeModel.of(snapshot, online);
            int generation = ReflectionHelpers.getField(screen, "generation");
            ReflectionHelpers.callInstanceMethod(screen, "show", from(int.class, generation),
                    from(ConsoleSnapshot.class, snapshot), from(HomeModel.class, model),
                    from(boolean.class, false), from(boolean.class, true));
        } finally {
            rig.close();
        }
        return feed;
    }

    static HomeDestinations destinationsOf(Object owner) {
        return ReflectionHelpers.getField(owner, "destinations");
    }

    static void press(Activity screen, int key) {
        assertTrue(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key)));
        screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
        shadowOf(Looper.getMainLooper()).idle();
    }

    static View panelButton(WorkDestinationView work, int label) {
        ArrayList<View> matches = new ArrayList<>();
        String text = work.contentSlot().getContext().getString(label);
        work.contentSlot().findViewsWithText(matches, text, View.FIND_VIEWS_WITH_TEXT);
        for (View candidate : matches) {
            if (candidate.isShown() && candidate.isClickable() && candidate instanceof TextView
                    && text.contentEquals(((TextView) candidate).getText())) return candidate;
        }
        throw new AssertionError("Missing workspace action " + text);
    }

    static WorkHostState connectedWork(Context context, ComputerDetails pc, NativeApiFixtures.FakeTransport transport)
            throws Exception {
        return startWork(context, pc, transport, null);
    }

    private static WorkHostState startWork(Context context, ComputerDetails pc,
                                            NativeApiFixtures.FakeTransport transport, WorkDestinationView desktop)
            throws Exception {
        HostEndpoint endpoint = HostEndpoint.of(pc, "unique", NativeApiFixtures.crypto());
        NativeApiClient client = new NativeApiClient(transport, endpoint);
        WorkHostState state = new WorkHostState(client, Runnable::run, Runnable::run);
        state.setTextProvider((key, args) -> {
            int resource = context.getResources().getIdentifier(key, "string", context.getPackageName());
            assertTrue("Missing Work message " + key, resource != 0);
            return context.getString(resource, args);
        });
        state.applyStatusJson(Json.parseObject("{"
                + "\"revision\":7,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
                + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1},"
                + "\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,\"terminal\":true,"
                + "\"clipboard_read\":true,\"clipboard_write\":true,\"files_read\":true,\"files_write\":true,"
                + "\"notifications\":true,\"approval_required\":false,\"peripherals\":[\"playback\"]},"
                + "\"capabilities\":{\"files_download\":true,\"desktop_presentation\":true,\"browser_code_expiry\":true,"
                + "\"clipboard_image\":true,\"multi_app\":true},\"displays\":1,\"apps\":2}"));
        if (desktop != null) desktop.bindHostState(state);
        String scope = desktop != null ? "desktop" : "apps";
        transport.reply("studio", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
                        + "\"attachment_token\":\"preview-token\",\"generation\":2,\"role\":\"control\","
                        + "\"scope\":\"" + scope + "\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        state.start();
        assertTrue(state.hasAttachment());
        return state;
    }

    @Test @Config(qualifiers = "w393dp-h851dp-port-xhdpi")
    public void freshDesktopOpensOnItsFirstPictureAndBackStaysOnThePage() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            shadowOf(screen.getPackageManager()).setSystemFeature(
                    android.content.pm.PackageManager.FEATURE_TOUCHSCREEN, true);
            showHostsOnHome(screen, new ArrayList<>(), pc);
            screen.findViewById(R.id.shell_work).performClick();
            WorkDestinationView view = destinationsOf(screen).workView();
            WorkHostState state = startWork(context, pc, new NativeApiFixtures.FakeTransport(), view);
            WorkSurfaceHost host = view.primarySurfaceHost();
            ScreenShots.fit(screen, 786, 1702);
            assertFalse(view.viewport.full());
            host.setSurfaceTarget(1, 1, 786, 1702);
            host.setBlanked(false);
            ScreenShots.fit(screen, 786, 1702);
            assertTrue(view.viewport.full());
            press(screen, KeyEvent.KEYCODE_BACK);
            assertFalse(view.viewport.full());
            host.setSurfaceTarget(1, 1, 1702, 786);
            ScreenShots.fit(screen, 1702, 786);
            assertFalse(view.viewport.full());
            assertTrue(state.hasAttachment());
            assertTrue(view.viewport.expandButton().performClick());
            controller.pause();
            assertFalse(view.viewport.full());
        }
    }

    private static int top(View view) {
        int[] location = new int[2];
        view.getLocationInWindow(location);
        return location[1];
    }

    private void firstPage(boolean large) throws Exception {
        RuntimeEnvironment.setFontScale(large ? 1.3f : 1f);
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), pc);
            screen.findViewById(R.id.shell_work).performClick();
            WorkDestinationView view = destinationsOf(screen).workView();
            view.bindHostState(connectedWork(context, pc, new NativeApiFixtures.FakeTransport()));
            var size = screen.getResources().getDisplayMetrics();
            WorkSurfaceHost host = view.primarySurfaceHost();
            host.setSurfaceTarget(1, 1, size.widthPixels, size.heightPixels);
            host.setBlanked(false);
            ScreenShots.fit(screen, size.widthPixels, size.heightPixels);

            assertEquals(0, view.viewport.getScrollY());
            int start = top(view.viewport), end = start + view.viewport.getHeight();
            if (view.sessionStatusView().isShown()) assertTrue(top(view.sessionStatusView()) >= start);
            assertTrue(top(host) >= start);
            var bar = view.workToolbar();
            assertTrue(top(bar) + bar.getHeight() <= end);
            var overview = view.workSubViews().overviewView();
            View buttons = (View) overview.primaryButton().getParent();
            assertTrue("session actions at " + top(buttons) + "…" + (top(buttons) + buttons.getHeight())
                    + ", page ends at " + end, top(buttons) >= end || top(buttons) + buttons.getHeight() <= end);
            View leave = overview.primaryButton(), handoff = overview.handoffButton();
            int gap = leave.getTop() == handoff.getTop() ? handoff.getLeft() - leave.getRight()
                    : handoff.getTop() - leave.getBottom();
            assertTrue(gap > 0);
            View previous = null;
            for (View button : List.of(bar.switcherButton(), bar.releaseInputButton(),
                    bar.restartButton(), bar.toggleButton())) {
                if (!button.isShown()) continue;
                if (previous != null) assertEquals(gap, button.getLeft() - previous.getRight());
                assertTrue(button.getRight() + gap <= view.detailsButton().getLeft());
                previous = button;
            }
            assertNotNull(previous);
        } finally {
            RuntimeEnvironment.setFontScale(1f);
        }
    }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = 34, qualifiers = "w393dp-h851dp-port-xhdpi")
    public void firstPagePhone() throws Exception { firstPage(false); }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = 34, qualifiers = "de-w393dp-h851dp-port-xhdpi")
    public void firstPagePhoneGerman() throws Exception { firstPage(true); }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = 34, qualifiers = "w737dp-h829dp-port-xhdpi")
    public void firstPageFold() throws Exception { firstPage(false); }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = 34, qualifiers = "de-w737dp-h829dp-port-xhdpi")
    public void firstPageFoldGerman() throws Exception { firstPage(true); }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = 34, qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void firstPageTv() throws Exception { firstPage(false); }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(sdk = 34, qualifiers = "de-w960dp-h540dp-land-television-xhdpi")
    public void firstPageTvGerman() throws Exception { firstPage(true); }

    @Test @Config(sdk = 34, qualifiers = "w393dp-h851dp-port-xhdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void shortRowKeepsWholeActionsInPriorityOrderAndOffersTheRestInThePcMenu() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), pc);
            screen.findViewById(R.id.shell_work).performClick();
            WorkDestinationView view = destinationsOf(screen).workView();
            view.bindHostState(connectedWork(context, pc, new NativeApiFixtures.FakeTransport()));
            ScreenShots.fit(screen, 786, 1702);
            var bar = view.workToolbar();
            assertTrue(bar.switcherButton().isShown());
            assertFalse(bar.toggleButton().isShown());
            assertTrue(view.detailsButton().isShown());
            assertTrue(view.detailsButton().performClick());
            ActionSheet options = openSheet();
            List<String> menu = labels(options);
            assertTrue(menu.contains(screen.getString(R.string.pc_menu_settings)));
            boolean overflow = false;
            for (var button : List.of(bar.switcherButton(), bar.releaseInputButton(),
                    bar.restartButton(), bar.toggleButton())) {
                if (button.isShown()) {
                    assertFalse(overflow);
                    assertTrue(button.getRight() <= view.detailsButton().getLeft());
                    assertEquals(0, button.getLayout().getEllipsisCount(0));
                } else {
                    overflow = true;
                    assertTrue(menu.contains(button.getText().toString()));
                }
            }
            closeSheet(options);
            ScreenShots.fit(screen, 2560, 1708);
            assertTrue(bar.toggleButton().isShown());
            assertTrue(bar.toggleButton().performClick());
            ScreenShots.fit(screen, 2560, 1708);
            assertFalse(bar.switcherButton().isShown());
            assertTrue(bar.releaseInputButton().isShown());
            assertTrue(bar.toggleButton().isShown());
        }
    }

    private WorkDestinationView attachedPage(HomeShellTest.Home screen) throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        showHostsOnHome(screen, new ArrayList<>(), pc);
        screen.findViewById(R.id.shell_work).performClick();
        WorkDestinationView view = destinationsOf(screen).workView();
        view.bindHostState(connectedWork(context, pc, new NativeApiFixtures.FakeTransport()));
        view.primarySurfaceHost().setSurfaceTarget(1, 1, 1920, 1080);
        view.primarySurfaceHost().setBlanked(false);
        ScreenShots.fit(screen, 1920, 1080);
        return view;
    }

    private static void showSystemBars(HomeShellTest.Home screen) {
        View content = screen.findViewById(android.R.id.content);
        WindowInsetsCompat shown = new WindowInsetsCompat.Builder()
                .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, 52, 0, 0))
                .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, 96))
                .setVisible(WindowInsetsCompat.Type.systemBars(), true).build();
        ViewCompat.dispatchApplyWindowInsets(content, shown);
        content.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        content.layout(0, 0, 1920, 1080);
    }

    @Test @Config(sdk = 34, qualifiers = "w960dp-h540dp-land-xhdpi")
    public void visibleBarsKeepTheWholeDesktopInsideTheWindow() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = attachedPage(screen);
            shadowOf(screen).setInMultiWindowMode(true);
            assertTrue(view.viewport.expandButton().performClick());
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(view.viewport.full());
            // The window occupies half of a wider display.
            Object config = ReflectionHelpers.getField(screen.getResources().getConfiguration(), "windowConfiguration");
            ReflectionHelpers.callInstanceMethod(config, "setMaxBounds", from(Rect.class, new Rect(0, 0, 3840, 1080)));
            showSystemBars(screen);
            View picture = (View) view.primarySurfaceHost().getParent();
            assertEquals(52, picture.getTop());
            assertEquals(1080 - 96, picture.getBottom());
        }
    }

    @Test @Config(sdk = 34, qualifiers = "w960dp-h540dp-land-xhdpi")
    public void transientBarsLeaveTheZoomedDesktopInPlace() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = attachedPage(screen);
            assertTrue(view.viewport.expandButton().performClick());
            ScreenShots.fit(screen, 1920, 1080);
            WorkSurfaceHost host = view.primarySurfaceHost();
            DesktopGestures zoom = ReflectionHelpers.getField(host, "zoom");
            zoom.viewport().zoom(2, 650, 310);
            zoom.syncBounds();
            float offset = host.surfaceView().getTranslationY();
            showSystemBars(screen);
            assertEquals(1080, host.getHeight());
            assertEquals(offset, host.surfaceView().getTranslationY(), .01f);
        }
    }

    @Test public void fullScreenShouldersStayOnTheDesktop() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = attachedPage(screen);
            view.primarySurfaceHost().setInputRouter(new WorkInputRouter(new WorkTestBridge(), null));
            assertTrue(view.viewport.expandButton().performClick());
            for (int code : new int[]{KeyEvent.KEYCODE_BUTTON_L1, KeyEvent.KEYCODE_BUTTON_R1,
                    KeyEvent.KEYCODE_BUTTON_L2, KeyEvent.KEYCODE_BUTTON_R2}) {
                press(screen, code);
                assertTrue(KeyEvent.keyCodeToString(code), destinationsOf(screen).workFullScreen());
            }
        }
    }

    @Test public void fullScreenDeliversUnhandledKeysOnlyOnce() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = attachedPage(screen);
            WorkSurfaceHost host = view.primarySurfaceHost();
            host.setInputRouter(new WorkInputRouter(new WorkTestBridge(), null));
            assertTrue(view.viewport.expandButton().performClick());
            int[] delivered = {0};
            host.setOnKeyListener((v, code, event) -> {
                delivered[0]++;
                return false;
            });
            assertFalse(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_UNKNOWN)));
            assertEquals(1, delivered[0]);
            assertFalse(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_VOLUME_UP)));
            assertFalse(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)));
        }
    }

    @Test @Config(sdk = 29)
    public void localShortcutsAndMediaKeysLeaveTheFullScreenRouter() throws Exception {
        try (var controller = home()) {
            WorkDestinationView view = attachedPage(controller.get());
            WorkInputRouter router = new WorkInputRouter(new WorkTestBridge(), null);
            view.primarySurfaceHost().setInputRouter(router);
            view.viewport.expandButton().performClick();
            assertTrue(view.primarySurfaceHost().hasFocus());
            assertFalse(view.viewport.key(new KeyEvent(1, 2, KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_TAB, 0, KeyEvent.META_ALT_ON)));
            router.setShortcutMode(WorkInputRouter.ShortcutMode.LOCAL);
            assertFalse(view.viewport.key(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT)));
            assertFalse(view.viewport.key(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)));
            assertTrue(view.viewport.key(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ESCAPE)));
        }
    }

    @Test @Config(sdk = 34, qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void attachedMenuNavigatesVerticallyBetweenRows() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = attachedPage(screen);
            View menu = view.detailsButton();
            assertTrue(menu.requestFocusFromTouch());
            assertTrue(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN)));
            assertFalse("Down should leave the toolbar", view.workToolbar().hasFocus());
            View next = view.viewport.findFocus();
            assertNotNull(next);
            assertTrue(top(next) > top(menu));
            assertEquals(view.viewport.expandButton(), menu.focusSearch(View.FOCUS_UP));
        }
    }

    @Test @Config(sdk = 34, qualifiers = "w960dp-h540dp-land-xhdpi")
    public void leavingFullScreenCancelsAnUnfinishedDrag() throws Exception {
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            WorkDestinationView view = attachedPage(screen);
            WorkSurfaceHost host = view.primarySurfaceHost();
            List<Integer> actions = new ArrayList<>();
            host.setInputRouter(new WorkInputRouter(new WorkTestBridge() {
                @Override public void sendPointer(int action, long id, long incarnation,
                        float x, float y, int buttons, float pressure) {
                    actions.add(action);
                }
            }, null));
            view.viewport.expandButton().performClick();
            ScreenShots.fit(screen, 1920, 1080);
            MotionEvent down = MotionEvent.obtain(0, 1, MotionEvent.ACTION_DOWN, 960, 540, 0);
            assertTrue(host.dispatchTouchEvent(down));
            down.recycle();
            assertEquals(List.of(WorkSessionBridge.INPUT_DOWN), actions);
            press(screen, KeyEvent.KEYCODE_BACK);
            assertFalse(view.viewport.full());
            assertEquals(List.of(WorkSessionBridge.INPUT_DOWN, WorkSessionBridge.INPUT_CANCEL), actions);
        }
    }

    @Test @Config(sdk = 34, qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void pictureTracksWindowAndAppShapeAndExitsBeforeHome() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        try (var controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), pc);
            screen.findViewById(R.id.shell_work).performClick();
            HomeDestinations destinations = destinationsOf(screen);
            WorkDestinationView view = destinations.workView();
            WorkHostState state = connectedWork(context, pc, new NativeApiFixtures.FakeTransport());
            view.bindHostState(state);
            WorkSurfaceHost host = view.primarySurfaceHost();
            host.setInputRouter(new WorkInputRouter(new WorkTestBridge(), null));
            host.setSurfaceTarget(1, 1, 1024, 768);
            host.setFrameSize(1920, 1080);
            host.setBlanked(false);
            View output = host.surfaceView();
            int[] detached = {0};
            output.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
                @Override public void onViewAttachedToWindow(View v) { }
                @Override public void onViewDetachedFromWindow(View v) { detached[0]++; }
            });
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(host.getHeight() <= view.viewport.getHeight() * .70 + 1);
            assertTrue(host.getHeight() >= view.viewport.getHeight() * .50);
            assertEquals(host.getHeight() * 4f / 3, host.getWidth(), 1);
            host.setSurfaceTarget(1, 1, 1920, 1080);
            ScreenShots.fit(screen, 1920, 1080);
            assertEquals(host.getHeight() * 16f / 9, host.getWidth(), 1);
            View expand = view.viewport.expandButton();
            assertTrue(expand.requestFocus());
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(destinations.workFullScreen());
            assertEquals(1920, host.getWidth());
            assertEquals(1080, host.getHeight());
            assertFalse(expand.isShown());
            View content = screen.findViewById(android.R.id.content);
            ViewCompat.dispatchApplyWindowInsets(content, new WindowInsetsCompat.Builder()
                    .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, 400))
                    .setInsets(WindowInsetsCompat.Type.displayCutout(), Insets.of(60, 0, 0, 0)).build());
            ScreenShots.fit(screen, 1920, 1080);
            assertEquals(1860, host.getWidth());
            assertEquals(680, host.getHeight());
            assertEquals(680, output.getHeight());
            assertEquals(1209, output.getWidth(), 1);
            ViewCompat.dispatchApplyWindowInsets(content, new WindowInsetsCompat.Builder().build());
            ScreenShots.fit(screen, 1920, 1080);
            assertEquals(1920, output.getWidth());
            assertEquals(1080, output.getHeight());
            press(screen, KeyEvent.KEYCODE_ESCAPE);
            assertTrue(destinations.workFullScreen());

            ScreenShots.fit(screen, 1080, 1920);
            assertEquals(1080, host.getWidth());
            assertEquals(1920, host.getHeight());
            assertEquals(1080, output.getWidth());
            assertEquals(608, output.getHeight(), 1);
            press(screen, KeyEvent.KEYCODE_BUTTON_B);
            ScreenShots.fit(screen, 1080, 1920);
            assertFalse(destinations.workFullScreen());
            assertTrue(destinations.showingWork());
            assertTrue(expand.isShown());
            assertEquals(host.getWidth() * 9f / 16, host.getHeight(), 1);
            assertTrue(expand.performClick());
            press(screen, KeyEvent.KEYCODE_BACK);
            assertFalse(destinations.workFullScreen());
            assertTrue(destinations.showingWork());
            assertTrue(expand.performClick());
            screen.getOnBackPressedDispatcher().onBackPressed();
            assertFalse(destinations.workFullScreen());
            assertTrue(state.hasAttachment());
            assertEquals(0, detached[0]);
            assertFalse(host.isBlanked());
            assertTrue(expand.performClick());
            state.markTransportLost();
            assertFalse(destinations.workFullScreen());
            assertFalse(host.isShown());
            assertTrue(destinations.showingWork());
        }
    }

    @Test
    public void unboundWorkShowsTruthfulGuidanceAndActionsWithoutAutostart() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        List<String> invalidated = new ArrayList<>();
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, invalidated, pc);
            screen.findViewById(R.id.shell_work).performClick();

            WorkDestinationView workView = destinationsOf(screen).workView();
            assertTrue(screen.findViewById(R.id.home_work_area).isShown());
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            assertEquals("Studio PC", workView.titleView().getText().toString());
            assertEquals(screen.getString(R.string.pc_status_online), workView.onlineView().getText().toString());
            assertEquals(screen.getString(R.string.ws_no_active_session),
                    workView.sessionStatusView().getText().toString());
            assertEquals(screen.getString(R.string.home_workspaces),
                    workView.workspacesTitleView().getText().toString());
            assertEquals(screen.getString(R.string.ws_cannot_start),
                    workView.limitationView().getText().toString());
            assertEquals(screen.getString(R.string.ws_check_device, "Studio PC"),
                    workView.hostStepView().getText().toString());

            assertTrue(ViewCompat.isAccessibilityHeading(workView.titleView()));
            assertTrue(ViewCompat.isAccessibilityHeading(workView.workspacesTitleView()));
            assertEquals(ViewCompat.ACCESSIBILITY_LIVE_REGION_POLITE,
                    ViewCompat.getAccessibilityLiveRegion(workView.sessionStatusView()));
            assertFalse(workView.detailsButton().isSaveEnabled());
            assertFalse(workView.refreshButton().isSaveEnabled());
            assertTrue(workView.detailsButton().isShown());
            assertTrue(workView.refreshButton().isShown());
            assertTrue(workView.gamesButton().isShown());
            assertTrue(workView.pcsButton().isShown());
            assertEquals(screen.getString(R.string.console_empty_open_hosts),
                    workView.pcsButton().getText().toString());
            assertNull(nextStarted(screen));
            assertTrue(screen.woken.isEmpty());

            // Refresh triggers a live recheck without faking a connected Work session.
            workView.refreshButton().performClick();
            assertEquals(Arrays.asList("studio"), invalidated);
            assertEquals(screen.getString(R.string.ws_no_active_session),
                    workView.sessionStatusView().getText().toString());
            assertNull(nextStarted(screen));
            assertTrue(screen.woken.isEmpty());

            // Details opens the PC's existing options sheet without starting a game.
            workView.detailsButton().performClick();
            ActionSheet detailsSheet = openSheet();
            assertNotNull("Details should open the PC options sheet", detailsSheet);
            List<String> sheetLabels = labels(detailsSheet);
            assertTrue(sheetLabels.contains(screen.getString(R.string.library_open)));
            assertTrue(sheetLabels.contains(screen.getString(R.string.pc_menu_settings)));
            closeSheet(detailsSheet);
            assertNull(nextStarted(screen));

            // Single-PC Open PCs navigates to the PCs list.
            workView.pcsButton().performClick();
            Intent pcsIntent = nextStarted(screen);
            assertNotNull(pcsIntent);
            assertEquals(PcView.class.getName(), pcsIntent.getComponent().getClassName());

            // Games returns directly to Games and remembers the choice.
            workView.gamesButton().performClick();
            assertFalse(screen.findViewById(R.id.home_work_area).isShown());
            assertTrue(screen.findViewById(R.id.home_content).isShown());
            assertTrue(screen.findViewById(R.id.shell_home).isSelected());
            assertFalse(context.getSharedPreferences("home_destinations", Context.MODE_PRIVATE)
                    .getBoolean("studio", true));
        }
    }

    @Test
    public void renamingActiveHostUpdatesWorkHeaderAndHostStepInPlace() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        List<String> invalidated = new ArrayList<>();
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            HostFeed feed = showHostsOnHome(screen, invalidated, pc);
            screen.findViewById(R.id.shell_work).performClick();

            WorkDestinationView workView = destinationsOf(screen).workView();
            assertEquals("Studio PC", workView.titleView().getText().toString());
            assertEquals(screen.getString(R.string.ws_check_device, "Studio PC"),
                    workView.hostStepView().getText().toString());

            pc.name = "Desk Workstation";
            feed.update(pc);
            assertEquals("Desk Workstation", workView.titleView().getText().toString());
            assertEquals(screen.getString(R.string.ws_check_device, "Desk Workstation"),
                    workView.hostStepView().getText().toString());
        }
    }

    @Test
    public void selectingDifferentPcWithRunningGameFromWorkSwitcherNeverAutoresumesAndShowsItsWork() throws Exception {
        // Enable quick resume so any accidental auto-resume path would fire.
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putBoolean("checkbox_quick_resume", true).commit();

        ComputerDetails studio = nativeHost("studio", "Studio PC", true);
        ComputerDetails gaming = nativeHost("gaming", "Gaming PC", true);
        gaming.runningGameId = 7;
        gaming.runningGameUuid = "g7";
        HomeDestinationsTest.capabilities(studio, true, true);
        HomeDestinationsTest.capabilities(gaming, true, true);

        // Gaming PC was left on its games: choosing it on Work's page still means its Work.
        context.getSharedPreferences("home_destinations", Context.MODE_PRIVATE).edit()
                .putBoolean("studio", true)
                .putBoolean("gaming", false)
                .commit();

        List<String> invalidated = new ArrayList<>();
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, invalidated, studio, gaming);
            WorkDestinationView workView = destinationsOf(screen).workView();
            assertTrue(screen.findViewById(R.id.home_work_area).isShown());
            assertEquals(screen.getString(R.string.console_section_hosts),
                    workView.pcsButton().getText().toString());

            // Open Work's PC switcher and choose Gaming PC (which has a running game).
            workView.pcsButton().performClick();
            shadowOf(Looper.getMainLooper()).idle();
            HostSheet sheet = screen.findViewById(R.id.host_sheet);
            assertNotNull("PC switcher sheet should be attached", sheet);
            assertTrue("PC switcher sheet should be open", sheet.isOpen());
            ViewGroup rows = sheet.findViewById(R.id.host_sheet_rows);
            assertEquals(2, rows.getChildCount());

            View gamingRow = null;
            for (int i = 0; i < rows.getChildCount(); i++) {
                View row = rows.getChildAt(i);
                TextView name = row.findViewById(R.id.host_row_name);
                if ("Gaming PC".equals(name.getText().toString())) {
                    gamingRow = row;
                    break;
                }
            }
            assertNotNull("Gaming PC should be listed in Work's PC switcher", gamingRow);
            assertEquals("Redline",
                    ((TextView) gamingRow.findViewById(R.id.host_row_status)).getText().toString());
            gamingRow.performClick();
            shadowOf(Looper.getMainLooper()).idle();

            assertFalse(sheet.isOpen());
            // Only Home can start a session, so the switch stays on this page.
            assertNull("Must never open a game or another page from Work's PC switcher", nextStarted(screen));
            assertTrue(screen.findViewById(R.id.home_work_area).isShown());
            assertEquals("Gaming PC", workView.titleView().getText().toString());
            assertEquals("Gaming PC", ((TextView) screen.findViewById(R.id.home_pc_name)).getText().toString());
            assertNull("Home still shows every PC's games", HomeHostFilter.chosen(context));
            assertTrue(screen.woken.isEmpty());

            // Games on that page stays Games, whatever the other PC was left on.
            screen.findViewById(R.id.shell_home).performClick();
            showHostsOnHome(screen, invalidated, studio, gaming);
            assertFalse(screen.findViewById(R.id.home_work_area).isShown());
            assertNull(nextStarted(screen));
        }
    }

    @Test
    public void aPcWithoutWorkOpensItsLibraryFromWorksSwitcher() throws Exception {
        ComputerDetails studio = nativeHost("studio", "Studio PC", true);
        ComputerDetails gaming = nativeHost("gaming", "Gaming PC", true);
        HomeDestinationsTest.capabilities(studio, true, true);
        HomeDestinationsTest.capabilities(gaming, false, true);
        context.getSharedPreferences("home_destinations", Context.MODE_PRIVATE).edit().putBoolean("studio", true).commit();
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), studio, gaming);
            destinationsOf(screen).workView().pcsButton().performClick();
            shadowOf(Looper.getMainLooper()).idle();
            HostSheet sheet = screen.findViewById(R.id.host_sheet);
            ViewGroup rows = sheet.findViewById(R.id.host_sheet_rows);
            for (int i = 0; i < rows.getChildCount(); i++) {
                View row = rows.getChildAt(i);
                if ("Gaming PC".contentEquals(((TextView) row.findViewById(R.id.host_row_name)).getText())) {
                    row.performClick();
                    break;
                }
            }
            Intent opened = nextStarted(screen);
            assertNotNull(opened);
            assertEquals(AppView.class.getName(), opened.getComponent().getClassName());
            assertEquals("gaming", opened.getStringExtra(AppView.UUID_EXTRA));
        }
    }

    @Test
    public void liveBindingLifecycleUpdatesHeaderAndCleansUpOnMalformedPauseAndRevocation() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        List<String> invalidated = new ArrayList<>();
        AtomicReference<String> projection = new AtomicReference<>(READY_SNAPSHOT);

        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, invalidated, pc);
            HomeDestinations destinations = destinationsOf(screen);
            destinations.setBindingFactory((activity, handle) ->
                    WorkspaceBindings.fake(activity, handle, action -> projection.get()));

            screen.findViewById(R.id.shell_work).performClick();
            WorkDestinationView workView = destinations.workView();

            // Wrong host or zero handle stays unbound.
            destinations.workspaceChanged("other", 42);
            destinations.workspaceChanged("studio", 0);
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            assertEquals(screen.getString(R.string.ws_no_active_session),
                    workView.sessionStatusView().getText().toString());

            // Valid handle binds panel, hides unbound status, and updates header continuity pill.
            destinations.workspaceChanged("studio", 42);
            assertFalse(screen.findViewById(R.id.home_work_status).isShown());
            assertEquals(screen.getString(R.string.ws_session_connected),
                    workView.sessionStatusView().getText().toString());
            assertTrue(workView.detailsButton().isShown());
            boolean panelVisible = false;
            for (int i = 0; i < workView.contentSlot().getChildCount(); i++) {
                View child = workView.contentSlot().getChildAt(i);
                if (child instanceof WorkspacePanel && child.isShown()) panelVisible = true;
            }
            assertTrue("Live WorkspacePanel should be mounted and visible", panelVisible);

            // Retired/malformed projection detaches panel and restores truthful unbound state.
            projection.set("{");
            destinations.workspaceChanged("studio", 42);
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            assertEquals(screen.getString(R.string.ws_no_active_session),
                    workView.sessionStatusView().getText().toString());

            // Pause tears down a live binding and ignores queued action clicks while paused.
            projection.set(READY_SNAPSHOT);
            destinations.workspaceChanged("studio", 43);
            assertEquals(screen.getString(R.string.ws_session_connected),
                    workView.sessionStatusView().getText().toString());
            controller.pause();
            assertEquals(screen.getString(R.string.ws_no_active_session),
                    workView.sessionStatusView().getText().toString());
            int beforePauseClicks = invalidated.size();
            workView.refreshButton().performClick();
            assertEquals(beforePauseClicks, invalidated.size());

            // Resume + rebind + revocation tears down Work completely.
            controller.resume();
            assertTrue(destinations.showingWork());
            assertEquals(screen.getString(R.string.ws_no_active_session),
                    workView.sessionStatusView().getText().toString());
            destinations.workspaceChanged("studio", 44);
            assertEquals(screen.getString(R.string.ws_session_connected),
                    workView.sessionStatusView().getText().toString());
            HomeDestinationsTest.capabilities(pc, false, true);
            assertFalse(screen.findViewById(R.id.shell_work).isShown());
            assertFalse(screen.findViewById(R.id.home_work_area).isShown());
            assertTrue(screen.findViewById(R.id.home_content).isShown());
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void actionRepliesCanInterruptRecoverOrRetireThePanelWithoutAnotherWake() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        AtomicReference<String> projection = new AtomicReference<>(SAVED_WORKSPACE);
        List<String> calls = new ArrayList<>();
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), pc);
            HomeDestinations destinations = destinationsOf(screen);
            destinations.setBindingFactory((activity, handle) -> WorkspaceBindings.fake(activity, handle, action -> {
                calls.add(action);
                return projection.get();
            }));
            screen.findViewById(R.id.shell_work).performClick();
            WorkDestinationView view = destinations.workView();
            layOut(screen);
            assertTrue(view.refreshButton().requestFocusFromTouch());
            destinations.workspaceChanged(pc.uuid, 17);
            layOut(screen);
            assertEquals(Arrays.asList("open"), calls);
            assertTrue(view.contentSlot().hasFocus());

            View refresh = panelButton(view, R.string.ws_refresh);
            assertTrue(refresh.requestFocus());
            projection.set(INTERRUPTED);
            refresh.performClick();
            assertEquals("refresh", new JSONObject(calls.get(1)).getJSONObject("action").getString("op"));
            assertEquals(screen.getString(R.string.ws_interrupted), view.sessionStatusView().getText().toString());
            View retry = panelButton(view, R.string.ws_retry);
            assertTrue("Retry should have focus, current focus is " + screen.getCurrentFocus(), retry.hasFocus());
            projection.set(SAVED_WORKSPACE);
            retry.performClick();
            assertEquals("retry", new JSONObject(calls.get(2)).getJSONObject("action").getString("op"));
            assertEquals(screen.getString(R.string.ws_session_connected), view.sessionStatusView().getText().toString());
            assertTrue(view.contentSlot().hasFocus());

            projection.set("{");
            View retiredAction = panelButton(view, R.string.ws_refresh);
            retiredAction.performClick();
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            assertTrue(view.refreshButton().hasFocus());
            assertEquals(screen.getString(R.string.ws_no_active_session), view.sessionStatusView().getText().toString());
            projection.set(SAVED_WORKSPACE);
            retiredAction.performClick();
            assertEquals(4, calls.size());

            // A new wake can re-open even the same handle. Taking access away also retires these actions.
            destinations.workspaceChanged(pc.uuid, 17);
            assertEquals("open", calls.get(4));
            View stale = panelButton(view, R.string.ws_refresh);
            assertTrue(stale.requestFocus());
            HomeDestinationsTest.capabilities(pc, true, false);
            // Work is gone from the bar with its page: the keys stand on the page that shows instead, not nowhere.
            assertFalse(destinations.available());
            assertTrue("The keys are on " + screen.getCurrentFocus(), screen.findViewById(R.id.shell_home).hasFocus());
            stale.performClick();
            destinations.workspaceChanged(pc.uuid, 17);
            assertEquals(5, calls.size());
            HomeDestinationsTest.capabilities(pc, true, true);
            assertTrue(screen.findViewById(R.id.home_work_status).isShown());
            assertNull(nextStarted(screen));
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void gamesFromInsideWorkReturnsDpadToTheSelectedTab() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), pc);
            screen.findViewById(R.id.shell_work).performClick();
            // Deliver the initial window focus and pending Home layout before sending the remote key.
            ScreenShots.fit(screen, 1920, 1080);
            WorkDestinationView view = destinationsOf(screen).workView();
            assertTrue(view.gamesButton().requestFocusFromTouch());
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            ScreenShots.fit(screen, 1920, 1080);
            assertTrue(screen.findViewById(R.id.shell_home).isSelected());
            assertTrue("Games tab should have focus, current focus is " + screen.getCurrentFocus(),
                    screen.findViewById(R.id.shell_home).hasFocus());
            assertFalse(screen.findViewById(R.id.home_work_area).isShown());
            assertNull(nextStarted(screen));
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void tvDpadNavigationReachesWorkControlsReturnsToTabAndRecoversAfterRevocation() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        List<String> invalidated = new ArrayList<>();
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, invalidated, pc);
            screen.findViewById(R.id.shell_work).performClick();
            layOut(screen);

            WorkDestinationView workView = destinationsOf(screen).workView();
            int minTarget = screen.getResources().getDimensionPixelSize(R.dimen.touch_target);
            for (View control : Arrays.asList(workView.detailsButton(), workView.refreshButton(),
                    workView.gamesButton(), workView.pcsButton())) {
                assertTrue("Work control must be D-pad focusable", control.isFocusable());
                assertFalse("Work control must not steal touch-mode focus", control.isFocusableInTouchMode());
                assertTrue("Work control height >= touch target", control.getMeasuredHeight() >= minTarget);
            }

            View workTab = screen.findViewById(R.id.shell_work);
            assertTrue(workTab.requestFocus());
            assertTrue(screen.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN)));
            assertTrue("D-pad down from Work tab enters Work actions", workView.detailsButton().hasFocus());
            assertEquals(workTab, workView.detailsButton().focusSearch(View.FOCUS_UP));
            assertEquals(workView.detailsButton(), workView.refreshButton().focusSearch(View.FOCUS_UP));

            // Revoking Work while focus is inside it moves the focus to Games, the page that shows then.
            assertTrue(workView.refreshButton().requestFocus());
            assertTrue(screen.findViewById(R.id.home_work_area).hasFocus());
            HomeDestinationsTest.capabilities(pc, false, true);
            assertFalse(screen.findViewById(R.id.home_work_area).isShown());
            assertTrue("Focus recovers to Games on revocation", screen.findViewById(R.id.shell_home).hasFocus());
        }
    }

    @Test
    @Config(qualifiers = "de-w480dp-h280dp-land-night-xhdpi")
    public void aTouchSwipeCanReachTheLastActionWithLargeTextAndLittleHeight() throws Exception {
        RuntimeEnvironment.setFontScale(2f);
        ComputerDetails pc = nativeHost("studio", "Studio PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, new ArrayList<>(), pc);
            screen.findViewById(R.id.shell_work).performClick();
            layOut(screen);
            View area = screen.findViewById(R.id.home_work_area);
            WorkDestinationView view = destinationsOf(screen).workView();
            View last = view.pcsButton();
            Rect visible = new Rect();
            boolean seen = last.getGlobalVisibleRect(visible);
            assertFalse("The last action should start below the fold or on it: " + visible + " of " + last.getHeight(),
                    seen && visible.height() == last.getHeight());
            int top = area.getPaddingTop() + 16;
            int bottom = area.getHeight() - area.getPaddingBottom() - 16;
            for (int swipe = 0; swipe < 6; swipe++) {
                if (last.getGlobalVisibleRect(visible) && visible.height() == last.getHeight()) break;
                long down = SystemClock.uptimeMillis();
                for (int i = 0; i <= 5; i++) {
                    int action = i == 0 ? MotionEvent.ACTION_DOWN
                            : i == 5 ? MotionEvent.ACTION_UP : MotionEvent.ACTION_MOVE;
                    float y = bottom - (bottom - top) * Math.min(i, 4) / 4f;
                    MotionEvent event = MotionEvent.obtain(down, down + 70L * i, action, area.getWidth() / 2f, y, 0);
                    try {
                        area.dispatchTouchEvent(event);
                    } finally {
                        event.recycle();
                    }
                }
            }
            assertTrue("Open PCs should be visible after swiping", last.getGlobalVisibleRect(visible));
            assertEquals(last.getHeight(), visible.height());
            Rect page = new Rect();
            assertTrue(area.getGlobalVisibleRect(page));
            assertTrue("Scrolled content must not draw behind the tabs: " + visible + " in " + page, !view.titleView().getGlobalVisibleRect(visible)
                    || visible.top >= page.top + area.getPaddingTop());
            last.performClick();
            assertEquals(PcView.class.getName(), nextStarted(screen).getComponent().getClassName());
        }
    }

    @Test
    @Config(qualifiers = "w360dp-h800dp-port-night-xhdpi")
    public void narrowPhoneLayoutAndTitleScalingStayReadableWithinBounds() throws Exception {
        ComputerDetails pc = nativeHost("studio", "Studio Workstation Living Room PC", true);
        HomeDestinationsTest.capabilities(pc, true, true);
        List<String> invalidated = new ArrayList<>();

        float normalTitleSize;
        int normalTitleHeight;
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, invalidated, pc);
            screen.findViewById(R.id.shell_work).performClick();
            layOut(screen);

            WorkDestinationView workView = destinationsOf(screen).workView();
            int screenW = screen.getResources().getDisplayMetrics().widthPixels;
            int minTarget = screen.getResources().getDimensionPixelSize(R.dimen.touch_target);
            normalTitleSize = workView.titleView().getTextSize();
            normalTitleHeight = workView.titleView().getHeight();
            assertTrue(normalTitleHeight > 0);
            assertTrue(workView.titleView().getWidth() > 0);
            assertTrue(workView.limitationView().getHeight() > 0);
            assertTrue(workView.hostStepView().getHeight() > 0);
            for (View control : Arrays.asList(workView.detailsButton(), workView.refreshButton(),
                    workView.gamesButton(), workView.pcsButton())) {
                int[] pos = new int[2];
                control.getLocationInWindow(pos);
                assertTrue("Control fits within 360dp phone width", pos[0] + control.getWidth() <= screenW);
                assertTrue("Control meets touch target height", control.getHeight() >= minTarget);
            }
        }

        // At 2.0x font scale on the same 360dp phone, title scales up cleanly and header/actions remain within bounds.
        RuntimeEnvironment.setFontScale(2.0f);
        try (ActivityController<HomeShellTest.Home> controller = home()) {
            HomeShellTest.Home screen = controller.get();
            showHostsOnHome(screen, invalidated, pc);
            screen.findViewById(R.id.shell_work).performClick();
            layOut(screen);

            WorkDestinationView workView = destinationsOf(screen).workView();
            int screenW = screen.getResources().getDisplayMetrics().widthPixels;
            int minTarget = screen.getResources().getDimensionPixelSize(R.dimen.touch_target);
            assertTrue("Title text size scales with fontScale",
                    workView.titleView().getTextSize() > normalTitleSize * 1.5f);
            assertTrue("Title grows vertically instead of clipping",
                    workView.titleView().getHeight() >= normalTitleHeight);
            for (View control : Arrays.asList(workView.detailsButton(), workView.refreshButton(),
                    workView.gamesButton(), workView.pcsButton())) {
                int[] pos = new int[2];
                control.getLocationInWindow(pos);
                assertTrue("Scaled control fits within 360dp phone width", pos[0] + control.getWidth() <= screenW);
                assertTrue("Scaled control keeps touch target height", control.getHeight() >= minTarget);
            }
        }
    }
}
