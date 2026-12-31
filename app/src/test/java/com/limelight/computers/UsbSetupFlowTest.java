package com.limelight.computers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.content.pm.PackageManager;
import android.os.Looper;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.ToolbarIconTintTest;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowToast;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/** Set up USB devices in a PC's menu, and the installation followed over the usb_setup ops' envelopes. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class UsbSetupFlowTest {
    private static final PcGridAdapter.RowState READY = PcGridAdapter.RowState.READY;
    private static final String AWAY = "{\"error\":{\"kind\":\"network\",\"message\":\"connection refused\"}}";

    private final Map<String, ArrayDeque<String>> replies = new HashMap<>();
    private final List<String> calls = new ArrayList<>();
    private final List<Long> slept = new ArrayList<>();

    private static ComputerDetails pc() {
        ComputerDetails details = new ComputerDetails();
        details.uuid = "pc";
        details.name = "Couch";
        details.state = ComputerDetails.State.ONLINE;
        details.caps = TestHosts.caps("<root status_code=\"200\"><RustHostVersion>3.3.0</RustHostVersion>"
                + "<PairStatus>1</PairStatus><NativeApiVersion>1</NativeApiVersion></root>");
        return details;
    }

    private static String capabilities(String usb) {
        return "{\"ok\":{\"api_version\":1,\"host\":{\"name\":\"PC\",\"version\":\"3.3.0\",\"unique_id\":\"U\"},"
                + "\"features\":[\"usb\"],\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,"
                + "\"host_control\":false}" + (usb == null ? "" : ",\"usb\":{\"version\":2,\"state\":\"" + usb + "\"}")
                + "}}";
    }

    private static String setup(String state, String error) {
        return "{\"ok\":{\"state\":\"" + state + "\",\"error\":" + (error == null ? "null" : "\"" + error + "\"") + "}}";
    }

    private void script(String op, String... envelopes) {
        replies.computeIfAbsent(op, k -> new ArrayDeque<>()).addAll(Arrays.asList(envelopes));
    }

    private NativeApiClient client() {
        return new NativeApiClient((host, op, argument) -> {
            calls.add(op);
            ArrayDeque<String> queue = replies.get(op);
            if (queue == null || queue.isEmpty()) return AWAY;
            return queue.poll();
        }, new HostEndpoint("pc", "10.0.0.2", 47989, 47984, "pem", "unique", new byte[1], new byte[1]));
    }

    private void read(String usb) throws Exception {
        script("capabilities", capabilities(usb));
        client().capabilities();
    }

    private static final class Recorder implements UsbSetupFlow.Ui {
        final List<String> events = new ArrayList<>();

        @Override public void settingUp() { events.add("setting up"); }
        @Override public void ended(UsbHostState state) { events.add("ended " + state); }
        @Override public void timedOut() { events.add("timeout"); }
        @Override public void refused(String message) { events.add("refused " + message); }
        @Override public void failed(NativeApiException error) { events.add("failed " + error.getKind()); }
    }

    private List<String> follow() {
        NativeApiClient api = client();
        Recorder ui = new Recorder();
        new UsbSetupFlow(() -> api, ui, Runnable::run, Runnable::run, slept::add).start();
        return ui.events;
    }

    @Before
    public void forget() {
        KnownCapabilities.clear();
    }

    private static ActivityController<ToolbarIconTintTest.Screen> screen(boolean usbHost) {
        ActivityController<ToolbarIconTintTest.Screen> controller =
                Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible();
        Shadows.shadowOf(controller.get().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_USB_HOST, usbHost);
        return controller;
    }

    @Test
    public void theMenuOffersItOnAReadyPcOneStepAway() throws Exception {
        try (ActivityController<ToolbarIconTintTest.Screen> controller = screen(true)) {
            Activity screen = controller.get();
            assertNull("Not read yet", HostMenu.usbSetup(screen, pc(), READY));
            read("needs_setup");
            assertEquals(UsbHostState.NEEDS_SETUP, HostMenu.usbSetup(screen, pc(), READY));
            assertNull(HostMenu.usbSetup(screen, pc(), PcGridAdapter.RowState.OFFLINE));
            for (String state : new String[] {"setting_up", "needs_restart", "needs_administrator"}) {
                read(state);
                UsbHostState shown = HostMenu.usbSetup(screen, pc(), READY);
                assertNotNull(state, shown);
                assertTrue(state, shown.waitsFor != 0);
            }
            // Nothing is missing, or nothing this device could do about it.
            for (String state : new String[] {"ready", "off", "not_allowed", "later", null}) {
                read(state);
                assertNull(state, HostMenu.usbSetup(screen, pc(), READY));
            }
            read("needs_setup");
            List<Integer> chosen = new ArrayList<>();
            ActionSheet menu = HostMenu.build(screen, pc(), READY, null, chosen::add);
            menu.show();
            assertNull("On its own page, not among the first actions", HostMenuFixture.button(menu, R.string.usb_setup));
            HostMenuFixture.open(menu, R.string.host_menu_manage);
            MaterialButton row = HostMenuFixture.button(menu, R.string.usb_setup);
            assertEquals(screen.getString(R.string.usb_setup), row.getText().toString());
            row.performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertEquals(List.of(HostMenu.SET_UP_USB), chosen);

            read("needs_restart");
            menu = HostMenu.build(screen, pc(), READY, null, chosen::add);
            menu.show();
            HostMenuFixture.open(menu, R.string.host_menu_manage);
            row = HostMenuFixture.button(menu, R.string.usb_setup);
            assertTrue(row.getText().toString().contains(screen.getString(R.string.usb_setup_note_restart)));
        }
        try (ActivityController<ToolbarIconTintTest.Screen> controller = screen(false)) {
            assertNull("No USB devices to hand over", HostMenu.usbSetup(controller.get(), pc(), READY));
        }
    }

    @Test
    public void anInstallationIsFollowedAndTheMenuReadsThePcAgain() throws Exception {
        read("needs_setup");
        calls.clear();
        script("usb_setup.start", setup("setting_up", null));
        // The PC's network adapter may be on a USB port that restarts.
        script("usb_setup", setup("setting_up", null), AWAY, setup("ready", null));
        script("capabilities", capabilities("ready"));
        assertEquals(List.of("setting up", "ended READY"), follow());
        assertEquals(List.of("usb_setup.start", "usb_setup", "usb_setup", "usb_setup", "capabilities"), calls);
        assertEquals(3, slept.size());
        try (ActivityController<ToolbarIconTintTest.Screen> controller = screen(true)) {
            assertNull(HostMenu.usbSetup(controller.get(), pc(), READY));
        }
    }

    @Test
    public void theDriverThatIsThereNeedsNoInstallation() {
        script("usb_setup.start", setup("ready", null));
        assertEquals(List.of("ended READY"), follow());
        assertTrue(slept.isEmpty());
    }

    @Test
    public void aRefusalAndAFailureKeepThePcsWords() {
        script("usb_setup.start", "{\"error\":{\"kind\":\"api\",\"message\":\"Somebody is streaming.\","
                + "\"http_status\":409,\"code\":\"host_in_use\",\"setting\":null,\"retry_after_ms\":null}}");
        assertEquals(List.of("refused Somebody is streaming."), follow());
        script("usb_setup.start", setup("setting_up", null));
        script("usb_setup", setup("needs_setup", "The driver did not start."));
        assertEquals(List.of("setting up", "refused The driver did not start."), follow());
        assertEquals(List.of("failed NETWORK"), follow());
    }

    @Test
    public void aCancelledWaitAsksAndSaysNothingMore() {
        script("usb_setup.start", setup("setting_up", null));
        NativeApiClient api = client();
        Recorder ui = new Recorder();
        UsbSetupFlow[] flow = new UsbSetupFlow[1];
        flow[0] = new UsbSetupFlow(() -> api, ui, Runnable::run, Runnable::run, ms -> flow[0].cancel());
        flow[0].start();
        assertEquals(List.of("setting up"), ui.events);
        assertEquals(List.of("usb_setup.start"), calls);
    }

    private static AlertDialog latestDialog() {
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        return (AlertDialog) ShadowDialog.getLatestDialog();
    }

    private static String message(AlertDialog dialog) {
        return ((TextView) dialog.findViewById(android.R.id.message)).getText().toString();
    }

    @Test
    public void theScreenAsksFirstAndSaysHowItEnded() throws Exception {
        try (ActivityController<ToolbarIconTintTest.Screen> controller = screen(true)) {
            Activity screen = controller.get();
            HostActions actions = new HostActions(screen, new NoPairing());
            // The PC waits for something else: said, not asked.
            read("needs_restart");
            actions.setUpUsb(pc());
            assertEquals(screen.getString(R.string.usb_state_needs_restart), message(latestDialog()));

            List<String> pressed = new ArrayList<>();
            actions.confirmUsbSetup(pc(), () -> pressed.add("set up"));
            AlertDialog ask = latestDialog();
            assertEquals(screen.getString(R.string.usb_setup_message), message(ask));
            assertTrue(ask.getButton(AlertDialog.BUTTON_NEGATIVE).isFocused());
            ask.getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertTrue("Cancel sets up nothing", pressed.isEmpty());

            NativeApiClient api = client();
            ArrayDeque<Runnable> worker = new ArrayDeque<>();
            script("usb_setup.start", setup("setting_up", null));
            script("usb_setup", setup("ready", null));
            actions.startUsbSetup(pc(), () -> api, worker::add, slept::add);
            AlertDialog asking = latestDialog();
            assertEquals(screen.getString(R.string.host_sleep_asking), message(asking));
            worker.poll().run();
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertFalse(latestDialog().isShowing());
            assertEquals(screen.getString(R.string.usb_setup_ready, "Couch"), ShadowToast.getTextOfLatestToast());

            UsbSetupFlow.Ui ui = HostFlowRoutes.usbSetupUi(pc(), new HostActions.Route(screen, actions, "test"));
            ui.settingUp();
            assertEquals(screen.getString(R.string.usb_setup_started, "Couch"), message(latestDialog()));
            ui.ended(UsbHostState.NEEDS_RESTART);
            assertEquals(screen.getString(R.string.usb_setup_restart), message(latestDialog()));
            ui.refused("The driver did not start.");
            assertEquals("The driver did not start.", message(latestDialog()));
            ui.timedOut();
            // One sentence, with the rest behind Details.
            AlertDialog late = latestDialog();
            String whole = screen.getString(R.string.usb_setup_timeout);
            assertTrue(message(late), whole.startsWith(message(late)));
            late.findViewById(R.id.conn_error_details).performClick();
            assertEquals(whole, message(late));
        }
    }

    static final class NoPairing implements HostActions.Callbacks {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return null; }
        @Override public boolean isForeground() { return true; }
        @Override public void onPaired(ComputerDetails computer) { }
        @Override public void onRemoved(ComputerDetails computer) { }
        @Override public void onRenamed(ComputerDetails computer) { }
        @Override public void onWakeSent(ComputerDetails computer) { }
        @Override public void pausePolling() { }
        @Override public void resumePolling() { }
    }
}
