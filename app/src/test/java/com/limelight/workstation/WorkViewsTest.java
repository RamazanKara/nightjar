/** Offline Robolectric tests for the Work destination views, toolbar, switcher and dialogs. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Application;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.Looper;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.materialswitch.MaterialSwitch;
import com.limelight.R;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.Json;
import com.limelight.ui.StepSlider;
import com.limelight.ui.WrapRow;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;

/** Verifies Work sub-views, explicit host actions, confirmations, grant gates and freeform intent. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkViewsTest {
    public static final class TestScreen extends AppCompatActivity {
        @Override
        protected void onCreate(Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
            setContentView(new FrameLayout(this));
        }
    }

    private static final String STATUS_JSON = "{"
            + "\"revision\":7,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
            + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1792303200000},"
            + "\"viewers\":[{\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":1792303212000}],"
            + "\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,\"terminal\":true,"
            + "\"clipboard_read\":true,\"clipboard_write\":false,\"files_read\":true,\"files_write\":false,"
            + "\"notifications\":true,\"approval_required\":false,"
            + "\"peripherals\":[\"playback\",\"microphone\"]},"
            + "\"displays\":2,\"apps\":3,\"peripherals_attached\":2,"
            + "\"telemetry\":{\"video_rate_millihz\":60000,\"bitrate_kbps\":45000,\"sample_age_ms\":120}}";

    private static final String TICKET_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":3,\"ticket\":{"
            + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,\"role\":\"control\","
            + "\"scope\":\"e3f9c2a1b6d548e0\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final String APPS_JSON = "{"
            + "\"revision\":4,\"generation\":2,\"request_id\":3,\"apps\":["
            + "{\"app_id\":101,\"state\":\"running\",\"presentation\":1},"
            + "{\"app_id\":202,\"state\":\"closed\"},"
            + "{\"app_id\":303,\"state\":\"preparing\",\"presentation\":2}]}";

    private static final String DISPLAYS_JSON = "{"
            + "\"revision\":5,\"generation\":2,\"request_id\":3,\"displays\":["
            + "{\"id\":1,\"x\":0,\"y\":0,\"width\":1920,\"height\":1080,\"scale_pct\":100,"
            + "\"orientation\":\"landscape\",\"primary\":true},"
            + "{\"id\":2,\"x\":1920,\"y\":0,\"width\":1080,\"height\":1920,\"scale_pct\":125,"
            + "\"orientation\":\"portrait\",\"primary\":false}]}";

    private static final String MANAGE_JSON = "{"
            + "\"revision\":6,\"generation\":2,\"request_id\":3,"
            + "\"processes\":[{\"pid\":4298,\"created_unix_ms\":1792303200100,\"kind\":\"app\"},"
            + "{\"pid\":1884,\"created_unix_ms\":1792303190000,\"kind\":\"worker\"}],"
            + "\"peripherals\":[{\"id\":11,\"class\":\"playback\",\"attached\":true},"
            + "{\"id\":12,\"class\":\"microphone\",\"attached\":true},"
            + "{\"id\":13,\"class\":\"webcam\",\"attached\":false}],"
            + "\"terminal\":{\"app_id\":404,\"since_unix_ms\":1792303220000}}";

    private final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();

    private NativeApiClient client() {
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        HostEndpoint endpoint = HostEndpoint.of(host, "unique", NativeApiFixtures.crypto());
        return new NativeApiClient(transport, endpoint);
    }

    private WorkHostState connectedState() {
        WorkHostState state = new WorkHostState(client(), Runnable::run, Runnable::run);
        state.applyStatusJson(Json.parseObject(STATUS_JSON));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        state.start();
        transport.calls.clear();
        transport.arguments.clear();
        return state;
    }

    /** A status refresh leaves a folded failure alone. A new failure gets a fresh summary. */
    @Test
    public void liveWorkUpdatesKeepTheExplanationOpenOnlyForTheSameFailure() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkHostState state = connectedState();
            WorkOverviewView overview = new WorkOverviewView(controller.get(), state);
            View actions = overview.releaseActions();
            String message = "The transfer stopped.\n\nCode 204";
            state.failLocal("files", message);
            overview.render();
            assertEquals("The transfer stopped.", overview.statusMessageView().getText().toString());
            View details = actions.findViewById(R.id.conn_error_details);
            details.performClick();
            overview.render();
            assertSame(details, actions.findViewById(R.id.conn_error_details));
            assertEquals(message, overview.statusMessageView().getText().toString());
            state.failLocal("files", "Connect to Work first.");
            overview.render();
            assertEquals("Connect to Work first.", overview.statusMessageView().getText().toString());
            assertNull(actions.findViewById(R.id.conn_error_details));
        }
    }

    /** While the PC ends Work, no button offers to go on with it or to end it once more. */
    @Test
    public void whileWorkEndsNoButtonOffersToGoOn() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            List<Runnable> waiting = new ArrayList<>();
            boolean[] wait = {false};
            WorkHostState state = new WorkHostState(client(), step -> {
                if (wait[0]) waiting.add(step); else step.run();
            }, Runnable::run);
            state.applyStatusJson(Json.parseObject(STATUS_JSON));
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            state.start();
            WorkToolbar toolbar = new WorkToolbar(activity, state, () -> { });
            WorkOverviewView overview = new WorkOverviewView(activity, state);
            assertEquals("Who is connected needs no word about connecting",
                    View.GONE, overview.noticeView().getVisibility());
            List<View> buttons = Arrays.asList(toolbar.disconnectButton(), toolbar.endButton(),
                    toolbar.restartButton(), button(overview, "Leave"), overview.endButton());
            for (View button : buttons) assertEquals(View.VISIBLE, button.getVisibility());

            wait[0] = true;
            state.end(true);
            assertEquals(1, waiting.size());
            toolbar.render();
            overview.render();
            for (int i = 0; i < 2; i++) {
                for (View button : buttons) assertEquals(View.GONE, button.getVisibility());
                assertEquals(View.GONE, toolbar.continueButton().getVisibility());
                assertEquals(View.GONE, overview.primaryButton().getVisibility());
                assertEquals(View.GONE, overview.watchButton().getVisibility());
                assertEquals(View.GONE, button(overview, "Hand off control").getVisibility());
                toolbar.setActionsInHead();
            }

            transport.reply("pc", "workstation.session", NativeApiFixtures.ok("{\"result\":\"refused\","
                    + "\"request_id\":2,\"reason\":\"revision_conflict\",\"message\":\"Look again.\"}"));
            waiting.remove(0).run();
            overview.render();
            assertEquals("Look again.", state.lastError());
            assertEquals(View.VISIBLE, button(overview, "Leave").getVisibility());
            assertEquals(View.VISIBLE, overview.endButton().getVisibility());
        }
    }

    /** A virtual display's number on the PC is large, and reads as a negative one in Java. */
    @Test
    public void displaysAreCountedAndNotNamedByTheirNumberOnThePc() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            String odd = DISPLAYS_JSON.replace("\"id\":1,", "\"id\":13472555396238087564,")
                    .replace("\"id\":2,", "\"id\":65537,");
            transport.reply("pc", "workstation.displays", NativeApiFixtures.ok(odd));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_DISPLAYS);
                state.applyDisplaysJson(Json.parseObjectWithUnsignedLongs(odd));
                List<String> page = texts(views.displaysList());
                assertTrue(page.toString(), page.contains("Display 1 (Primary)"));
                assertTrue(page.toString(), page.contains("Display 2"));
                WorkWindowSwitcher switcher = new WorkWindowSwitcher(activity, state);
                switcher.show();
                List<String> strip = texts(switcher);
                assertTrue(strip.toString(), strip.contains("Display 1 · 1920 × 1080"));
                assertTrue(strip.toString(), strip.contains("Display 2 · 1080 × 1920"));
            } finally {
                views.dispose();
            }
        }
    }

    private static void idle() {
        shadowOf(Looper.getMainLooper()).idle();
    }

    private static void collectText(View view, List<String> out) {
        if (view instanceof TextView) {
            CharSequence text = ((TextView) view).getText();
            if (text != null) out.add(text.toString());
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) collectText(group.getChildAt(i), out);
        }
    }

    private static List<String> texts(View root) {
        List<String> out = new ArrayList<>();
        collectText(root, out);
        return out;
    }

    private static MaterialButton findButton(View root, String label) {
        if (root instanceof MaterialButton
                && label.contentEquals(((MaterialButton) root).getText())) {
            return (MaterialButton) root;
        }
        if (root instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                MaterialButton found = findButton(group.getChildAt(i), label);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static MaterialButton button(View root, String label) {
        MaterialButton found = findButton(root, label);
        assertNotNull("Missing button: " + label, found);
        return found;
    }

    private static void click(View root, String label) {
        button(root, label).performClick();
        idle();
    }

    private static StepSlider firstSlider(View root) {
        if (root instanceof StepSlider) return (StepSlider) root;
        if (root instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                StepSlider found = firstSlider(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    /** Opens the More of the row called {@code name} and chooses {@code label} in it. */
    private static void clickMore(View root, String name, String label) {
        View more = findByDescription(root, "More options for " + name);
        assertNotNull("Missing More for " + name, more);
        more.performClick();
        idle();
        android.app.Dialog menu = ShadowDialog.getLatestDialog();
        assertNotNull(menu);
        click(menu.getWindow().getDecorView(), label);
        assertFalse("the menu closes before it acts", menu.isShowing());
    }

    private static View findByDescription(View root, String description) {
        if (description.contentEquals(String.valueOf(root.getContentDescription()))) return root;
        if (root instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                View found = findByDescription(group.getChildAt(i), description);
                if (found != null) return found;
            }
        }
        return null;
    }

    private static AlertDialog latestDialog() {
        idle();
        Object dialog = ShadowDialog.getLatestDialog();
        assertNotNull("Expected a confirmation dialog", dialog);
        assertTrue(dialog instanceof AlertDialog);
        return (AlertDialog) dialog;
    }

    private static String dialogMessage(AlertDialog dialog) {
        TextView message = dialog.findViewById(android.R.id.message);
        return message == null ? "" : message.getText().toString();
    }

    private Json.Obj body(int index) {
        return Json.parseObject(transport.arguments.get(index));
    }

    @Test
    @Config(sdk = {25, 29, 35})
    public void browserInvitationRequiresExplicitActionsAndNeverMirrorsTheCode() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            List<String> outbound = new ArrayList<>();
            WorkClipboardBridge bridge = new WorkClipboardBridge(activity, outbound::add);
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                MaterialButton browserToggle = button(overview, "Invite browser");
                assertEquals("Collapsed", String.valueOf(ViewCompat.getStateDescription(browserToggle)));
                browserToggle.performClick();
                idle();
                assertEquals("Expanded", String.valueOf(ViewCompat.getStateDescription(browserToggle)));
                assertTrue(transport.calls.isEmpty());
                TextView addressView = findTextStartingWith(overview, "https://");
                assertNotNull("Browser invite address must be displayed", addressView);
                assertTrue("Browser invite address must be selectable", addressView.isTextSelectable());
                assertTrue(addressView.getText().toString().endsWith(":47991/work/"));
                String receipt = "{\"generation\":2,\"revision\":8,\"request_id\":2,\"grants\":[],"
                        + "\"issued\":{\"token\":\"sample-invitation\",\"expires_unix_ms\":"
                        + (System.currentTimeMillis() + 3_600_000L) + "}}";
                transport.reply("pc", "workstation.browser", NativeApiFixtures.ok(receipt));
                click(overview, "Create code");
                assertEquals(3600, body(0).getObject("operation").getInt("seconds"));
                assertFalse(texts(overview).contains("sample-invitation"));
                click(overview, "Show code");
                assertTrue(texts(overview).contains("sample-invitation"));
                views.selectTab(WorkSubViews.TAB_FILES);
                assertFalse(texts(overview).contains("sample-invitation"));
                views.selectTab(WorkSubViews.TAB_OVERVIEW);
                click(overview, "Show code");
                shadowOf(Looper.getMainLooper()).idleFor(31, java.util.concurrent.TimeUnit.SECONDS);
                assertFalse(texts(overview).contains("sample-invitation"));

                ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
                WorkHostState.AttachmentIdentity expectedIdentity =
                        state.currentAttachmentIdentity();
                WorkHostState.AttachmentIdentity[] fenced =
                        new WorkHostState.AttachmentIdentity[1];
                state.setLocalClipboardCopyHandler(identity -> fenced[0] = identity);
                bridge.updateGrants(false, true);
                click(overview, "Copy code");
                assertEquals("Explicit copy fences at the current attachment identity",
                        expectedIdentity, fenced[0]);
                assertTrue(clipboard.getPrimaryClipDescription().getExtras()
                        .getBoolean("android.content.extra.IS_SENSITIVE"));
                assertEquals("sample-invitation", clipboard.getPrimaryClip().getItemAt(0).getText().toString());
                bridge.onLocalClipboardChanged();
                bridge.detach();
                bridge.updateGrants(false, true);
                bridge.onLocalClipboardChanged();
                assertTrue(outbound.isEmpty());
                clipboard.setPrimaryClip(ClipData.newPlainText("Example", "ordinary text"));
                bridge.onLocalClipboardChanged();
                assertEquals(Collections.singletonList("ordinary text"), outbound);
                assertEquals(1, transport.calls.size());
                transport.reply("pc", "workstation.browser", NativeApiFixtures.ok(
                        "{\"generation\":2,\"revision\":9,\"request_id\":3,\"grants\":[]}"));
                click(overview, "End browser access");
                assertEquals("revoke", body(1).getObject("operation").getString("op"));
                assertNull(state.issuedBrowserGrant());
                assertTrue(button(overview, "Create code").isShown());
                // The host's wall-clock expiry is far in this device's past (clock skew);
                // the code stays valid for the requested lifetime measured locally.
                String expiring = "{\"generation\":2,\"revision\":10,\"request_id\":4,\"grants\":[],"
                        + "\"issued\":{\"token\":\"short-invitation\",\"expires_unix_ms\":1}}";
                transport.reply("pc", "workstation.browser", NativeApiFixtures.ok(expiring));
                assertTrue(button(overview, "1 hour").isSelected());
                click(overview, "Create code");
                assertFalse(button(overview, "1 hour").isShown());
                click(overview, "Show code");
                assertTrue(texts(overview).contains("short-invitation"));
                shadowOf(Looper.getMainLooper()).idleFor(3, java.util.concurrent.TimeUnit.SECONDS);
                assertTrue("Host clock skew must not hide a valid code",
                        texts(overview).contains("short-invitation"));
                shadowOf(Looper.getMainLooper()).idleFor(3601, java.util.concurrent.TimeUnit.SECONDS);
                assertFalse(texts(overview).contains("short-invitation"));
                assertTrue(texts(overview).contains("Browser access ended."));
                assertTrue(button(overview, "Create code").isShown());
                state.applyStatusJson(Json.parseObject(
                        STATUS_JSON.replace("\"control\":true", "\"control\":false")));
                assertFalse(button(overview, "Invite browser").isShown());
            } finally {
                bridge.detach();
                views.dispose();
            }
        }
    }

    @Test
    public void theChosenLengthIsRememberedSentAndCountedForThatVisitOnly() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            android.content.SharedPreferences prefs =
                    android.preference.PreferenceManager.getDefaultSharedPreferences(activity);
            prefs.edit().putString(WorkBrowserInviteView.LENGTH_PREF, "damaged").commit();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"displays\":2",
                    "\"capabilities\":{\"browser_code_expiry\":true},\"displays\":2")));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                click(overview, "Invite browser");
                assertTrue("A damaged choice means an hour", button(overview, "1 hour").isSelected());
                android.view.accessibility.AccessibilityNodeInfo read =
                        button(overview, "1 hour").createAccessibilityNodeInfo();
                assertTrue(read.isCheckable() && read.isChecked());
                for (String length : List.of("4 hours", "8 hours", "1 day", "7 days")) {
                    click(overview, length);
                    assertTrue(button(overview, length).isSelected());
                    assertFalse(button(overview, "1 hour").isSelected());
                }
                assertEquals(604_800, prefs.getInt(WorkBrowserInviteView.LENGTH_PREF, 0));
                transport.reply("pc", "workstation.browser", NativeApiFixtures.ok(
                        "{\"generation\":2,\"revision\":8,\"request_id\":2,\"grants\":[],"
                                + "\"issued\":{\"token\":\"week-invitation\",\"expires_unix_ms\":1}}"));
                click(overview, "Create code");
                assertEquals(604_800, body(0).getObject("operation").getInt("seconds"));
                assertTrue(button(overview, "Browser access · 7 d left").isShown());

                // The next visit's length changes nothing about this one.
                prefs.edit().putInt(WorkBrowserInviteView.LENGTH_PREF, 7200).commit();
                click(overview, "Show code");
                shadowOf(Looper.getMainLooper()).idleFor(1, java.util.concurrent.TimeUnit.HOURS);
                assertTrue(button(overview, "Browser access · 6 d 23 h left").isShown());
                assertFalse(texts(overview).contains("week-invitation"));
                assertFalse(button(overview, "Show code").isShown());
                assertFalse(button(overview, "Copy code").isShown());
                assertTrue(findTextStartingWith(overview, "If nobody entered").isShown());

                transport.reply("pc", "workstation.browser", NativeApiFixtures.ok(
                        "{\"generation\":2,\"revision\":9,\"request_id\":3,\"grants\":[]}"));
                click(overview, "End browser access");
                assertNull(state.issuedBrowserGrant());
                assertNull(state.lastError());
                assertTrue("An unknown choice means an hour", button(overview, "1 hour").isSelected());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void aPcWhoseUnusedCodesStayGoodGetsAnHourAndTheChoiceStays() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            android.content.SharedPreferences prefs =
                    android.preference.PreferenceManager.getDefaultSharedPreferences(activity);
            prefs.edit().putInt(WorkBrowserInviteView.LENGTH_PREF, 604_800).commit();
            WorkSubViews views = new WorkSubViews(activity, connectedState());
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                click(overview, "Invite browser");
                assertTrue(button(overview, "1 hour").isSelected());
                for (String length : List.of("4 hours", "8 hours", "1 day", "7 days")) {
                    assertFalse(button(overview, length).isShown());
                }
                click(overview, "1 hour");
                transport.reply("pc", "workstation.browser", NativeApiFixtures.ok(
                        "{\"generation\":2,\"revision\":8,\"request_id\":2,\"grants\":[],"
                                + "\"issued\":{\"token\":\"invitation\",\"expires_unix_ms\":1}}"));
                click(overview, "Create code");
                assertEquals(3600, body(0).getObject("operation").getInt("seconds"));
                assertEquals(604_800, prefs.getInt(WorkBrowserInviteView.LENGTH_PREF, 0));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void tabsAndOverviewNeverStartAStreamUntilAnExplicitPrimaryAction() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                assertEquals(6, views.tabRow().getChildCount());
                assertTrue(transport.calls.isEmpty());
                for (String tab : Arrays.asList(WorkSubViews.TAB_OVERVIEW, WorkSubViews.TAB_APPLICATIONS,
                        WorkSubViews.TAB_DISPLAYS, WorkSubViews.TAB_DEVICES, WorkSubViews.TAB_FILES,
                        WorkSubViews.TAB_PERFORMANCE, WorkSubViews.TAB_OVERVIEW)) {
                    views.selectTab(tab);
                    assertEquals(tab, views.selectedTab());
                }
                assertTrue("Switching tabs never contacts the host", transport.calls.isEmpty());

                assertTrue(texts(views.overviewView()).contains("Second desktop · Active and ready"));
                assertTrue(texts(views.overviewView()).contains("Device in control · Laptop"));
                assertTrue(texts(views.overviewView()).contains("Viewers: Tablet"));
                assertTrue(texts(views.overviewView()).stream()
                        .anyMatch(text -> text.contains("biometric or PIN")));
                assertEquals("Leave", views.overviewView().primaryButton().getText().toString());
                assertEquals("Watch", views.overviewView().watchButton().getText().toString());

                String detached = STATUS_JSON.replace("\"phase\":\"active\"", "\"phase\":\"detached\"");
                state.applyStatusJson(Json.parseObject(detached));
                assertEquals("Resume", views.overviewView().primaryButton().getText().toString());
                transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
                views.overviewView().primaryButton().performClick();
                idle();
                assertEquals(Arrays.asList("pc|workstation.session"), transport.calls);
                assertEquals("resume", body(0).getObject("action").getString("action"));

                transport.calls.clear();
                transport.arguments.clear();
                String ended = STATUS_JSON.replace("\"phase\":\"active\"", "\"phase\":\"ended\"");
                state.applyStatusJson(Json.parseObject(ended));
                assertEquals("Start", views.overviewView().primaryButton().getText().toString());
                views.overviewView().primaryButton().performClick();
                idle();
                assertEquals(Arrays.asList("pc|workstation.session"), transport.calls);
                assertEquals("start", body(0).getObject("action").getString("action"));
            } finally {
                views.dispose();
            }
        }
    }

    /** The page's head has the session's actions whatever section is open; the bar then leaves them out and shows only in a session. */
    @Test
    public void theHeadsActionsStayUpToDateAndTheBarLeavesThemOut() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            WorkToolbar toolbar = new WorkToolbar(activity, state, () -> { });
            try {
                View head = views.overviewView().releaseActions();
                assertNull(head.getParent());
                toolbar.setActionsInHead();
                assertTrue(toolbar.isNeeded());
                assertEquals(View.GONE, toolbar.disconnectButton().getVisibility());
                assertEquals(View.GONE, toolbar.endButton().getVisibility());
                assertEquals(View.GONE, toolbar.continueButton().getVisibility());
                assertEquals(View.VISIBLE, toolbar.restartButton().getVisibility());
                assertEquals("Leave", views.overviewView().primaryButton().getText().toString());
                assertEquals(View.VISIBLE, views.overviewView().endButton().getVisibility());

                views.selectTab(WorkSubViews.TAB_APPLICATIONS);
                transport.calls.clear();
                views.overviewView().endButton().performClick();
                AlertDialog end = latestDialog();
                end.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
                idle();
                assertTrue("Cancel never ends the workstation", transport.calls.isEmpty());

                state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"phase\":\"active\"", "\"phase\":\"ended\"")));
                assertEquals("Start", views.overviewView().primaryButton().getText().toString());
                assertEquals("nothing to end", View.GONE, views.overviewView().endButton().getVisibility());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    @Config(qualifiers = "w400dp-h800dp-port-mdpi")
    public void onAPhoneTheFirstActionFillsItsOwnLine() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            View[] actions = new View[3];
            for (int i = 0; i < 3; i++) {
                // As a button does, a Space takes what it needs of the width it may have; a plain View would take all of it.
                actions[i] = new android.widget.Space(controller.get());
                actions[i].setMinimumWidth(100);
                actions[i].setMinimumHeight(50);
            }
            WorkActions row = new WorkActions(controller.get(), actions);
            row.measure(View.MeasureSpec.makeMeasureSpec(368, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            row.layout(0, 0, row.getMeasuredWidth(), row.getMeasuredHeight());
            assertEquals(368, actions[0].getWidth());
            assertTrue(actions[1].getTop() > actions[0].getBottom());
            assertEquals("the others share the next", actions[1].getTop(), actions[2].getTop());
            assertEquals(0, actions[1].getLeft());
            assertEquals(368, actions[2].getRight());
            assertEquals(actions[2].getBottom(), row.getMeasuredHeight());
        }
    }

    @Test
    public void activeOverviewContinueHereTakesOverWithoutAttachmentInsteadOfResuming() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = new WorkHostState(client(), Runnable::run, Runnable::run);
            state.applyStatusJson(Json.parseObject(STATUS_JSON));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                assertFalse(state.hasAttachment());
                assertEquals("Continue here", views.overviewView().primaryButton().getText().toString());
                assertEquals(View.GONE, views.overviewView().handoffButton().getVisibility());
                transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
                views.overviewView().primaryButton().performClick();
                idle();
                assertEquals(Arrays.asList("pc|workstation.session"), transport.calls);
                Json.Obj sent = body(0);
                assertEquals("handoff", sent.getObject("action").getString("action"));
                assertFalse("Continue here must not send an attachment", sent.has("attachment"));
                assertTrue(state.hasAttachment());
                assertEquals("control", state.role());
                assertEquals("active", state.phase());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void applicationsSupportSearchPinLaunchTransferTaskManagerAndGatedTerminal() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            transport.reply("pc", "workstation.apps", NativeApiFixtures.ok(APPS_JSON));
            transport.reply("pc", "workstation.manage", NativeApiFixtures.ok(MANAGE_JSON));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_APPLICATIONS);
                state.applyAppsJson(Json.parseObject(APPS_JSON));
                state.applyManageJson(Json.parseObject(MANAGE_JSON));
                List<String> appTexts = texts(views.appsList());
                assertTrue(appTexts.stream().anyMatch(text -> text.contains("App 101")));
                assertTrue(appTexts.stream().anyMatch(text -> text.contains("Pinned") == false));

                views.appSearch().setText("303");
                List<String> filtered = texts(views.appsList());
                assertTrue(filtered.stream().anyMatch(text -> text.contains("App 303")));
                assertFalse(filtered.stream().anyMatch(text -> text.contains("App 101")));
                views.appSearch().setText("");

                clickMore(views.appsList(), "App 101", "Pin");
                assertTrue(state.isPinned(101));
                clickMore(views.appsList(), "App 101", "Unpin");
                assertFalse(state.isPinned(101));

                click(views.appsList(), "Launch");
                assertEquals("launch", body(0).getObject("operation").getString("op"));
                assertEquals(101, body(0).getObject("operation").getUnsignedLong("app_id"));
                clickMore(views.appsList(), "App 101", "Close window");
                assertEquals("close_window", body(1).getObject("operation").getString("op"));

                clickMore(views.appsList(), "App 101", "Transfer…");
                AlertDialog transfer = latestDialog();
                assertTrue(dialogMessage(transfer).contains("Nothing moves silently"));
                assertEquals(2, transport.calls.size());
                transfer.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertEquals(3, transport.calls.size());
                Json.Obj transferOp = body(2).getObject("operation");
                assertEquals("transfer", transferOp.getString("op"));
                assertEquals(101, transferOp.getUnsignedLong("app_id"));
                assertEquals(2, transferOp.getUnsignedLong("presentation"));

                List<String> taskTexts = texts(views.taskManagerList());
                assertTrue(taskTexts.stream().anyMatch(text -> text.contains("PID 4298")));
                assertTrue(taskTexts.stream().anyMatch(text -> text.contains("1792303200100")));
                click(views.taskManagerList(), "End process");
                Json.Obj terminate = body(3).getObject("operation");
                assertEquals("terminate_process", terminate.getString("op"));
                assertEquals(4298, terminate.getInt("pid"));
                assertEquals(1792303200100L, terminate.getUnsignedLong("created_unix_ms"));

                // The terminal grant gates the integrated terminal strictly.
                state.applyStatusJson(Json.parseObject(
                        STATUS_JSON.replace("\"terminal\":true", "\"terminal\":false")));
                assertNull(findButton(views.terminalSection(), "Open Terminal"));
                assertTrue(texts(views.terminalSection()).stream()
                        .anyMatch(text -> text.contains("“Integrated terminal” must be on for this device")));
                state.applyStatusJson(Json.parseObject(STATUS_JSON));
                assertNotNull(findButton(views.terminalSection(), "Open Terminal"));
                int before = transport.calls.size();
                click(views.terminalSection(), "Open Terminal");
                assertEquals(before + 1, transport.calls.size());
                assertEquals("open_terminal", body(before).getObject("operation").getString("op"));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void displaysDraftScaleRotateApplyMatchClientAndExternalMapping() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            transport.reply("pc", "workstation.displays", NativeApiFixtures.ok(DISPLAYS_JSON));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_DISPLAYS);
                state.applyDisplaysJson(Json.parseObject(DISPLAYS_JSON));
                List<String> displayTexts = texts(views.displaysList());
                assertTrue(displayTexts.stream().anyMatch(text -> text.contains("Display 1 (Primary)")));
                assertTrue(displayTexts.stream().anyMatch(text -> text.contains("1920 × 1080")));
                assertTrue(displayTexts.stream().anyMatch(text -> text.contains("Portrait")));
                assertEquals(2, views.displayDraft().size());

                click(views.displaysList(), "Scale +");
                assertEquals(125, views.displayDraft().get(0).scalePct);
                click(views.displaysList(), "Rotate");
                assertEquals("portrait", views.displayDraft().get(0).orientation);
                assertEquals(1080, views.displayDraft().get(0).width);
                assertEquals(1920, views.displayDraft().get(0).height);

                // Windows 8.0 refuses >1 virtual display with a clear message.
                click(views.displaysList(), "Apply displays");
                assertTrue(state.lastError().contains("one virtual display"));
                assertTrue(transport.calls.isEmpty());
                views.displayDraft().remove(1);
                views.selectTab(WorkSubViews.TAB_DISPLAYS);
                click(views.displaysList(), "Apply displays");
                assertEquals(Arrays.asList("pc|workstation.displays"), transport.calls);
                Json.Obj apply = body(0).getObject("operation");
                assertEquals("apply", apply.getString("op"));
                assertEquals("the newest number the PC gave", 7,
                        apply.getUnsignedLong("expected_revision"));
                assertEquals(1, apply.getArray("displays").length());
                assertEquals(125, apply.getArray("displays").getObject(0).getInt("scale_pct"));
                assertEquals("portrait", apply.getArray("displays").getObject(0).getString("orientation"));

                click(views.displaysPage(), "Match client display");
                assertEquals(2, transport.calls.size());
                Json.Obj match = body(1).getObject("operation");
                assertEquals("match_client", match.getString("op"));
                assertTrue(match.getObject("preferred").getInt("width") > 0);
                assertTrue(match.getObject("preferred").getInt("height") > 0);
                assertTrue(match.getObject("preferred").getInt("refresh_millihz") >= 1000);

                boolean hasExternal = views.externalDisplayCount() > 0;
                assertEquals(hasExternal, views.externalDisplayButton().isEnabled());
                if (!hasExternal) {
                    assertEquals("No external display detected.",
                            views.externalDisplayView().getText().toString());
                }
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void pcAccessSummariesNeverPromoteAPartialGrant() {
        WorkHostState state = connectedState();
        assertEquals(R.string.ws_profile_custom, WorkDeviceAccess.level(state.grants()));
        assertEquals(0, WorkDeviceAccess.level(WorkHostState.Grants.NONE));
        java.util.Set<String> none = java.util.Collections.emptySet();
        assertEquals(R.string.ws_access_view, WorkDeviceAccess.level(new WorkHostState.Grants(
                "viewer", false, false, false, false, false, false, false, false, true, none)));
        assertEquals(R.string.ws_access_control, WorkDeviceAccess.level(new WorkHostState.Grants(
                "control", false, true, false, false, false, false, false, false, true, none)));
        java.util.Set<String> all = new java.util.HashSet<>(Arrays.asList(
                "playback", "microphone", "webcam", "printer", "usb", "tablet", "security_key"));
        assertEquals(R.string.ws_access_full, WorkDeviceAccess.level(new WorkHostState.Grants(
                "control", false, true, true, true, true, true, true, true, true, all)));
        assertEquals(R.string.ws_profile_custom, WorkDeviceAccess.level(new WorkHostState.Grants(
                "control", true, true, true, true, true, true, true, true, true, all)));
        all.remove("security_key");
        assertEquals(R.string.ws_profile_custom, WorkDeviceAccess.level(new WorkHostState.Grants(
                "control", false, true, true, true, true, true, true, true, true, all)));
    }

    @Test
    public void openingCustomDoesNotEnableSharingAndConsentCannotOutliveTheAttachment() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.setClipboardReadEnabled(false);
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_DEVICES);
                MaterialSwitch read = views.clipboardReadSwitch();
                assertFalse(read.isShown());
                assertTrue(texts(views.devicesPage()).contains("Device access · Custom"));
                click(views.devicesPage(), "Custom");
                assertTrue(read.isShown());
                assertFalse(read.isChecked());
                assertTrue(transport.calls.isEmpty());
                read.performClick();
                assertFalse(state.clipboardReadEnabled());
                AlertDialog ask = latestDialog();
                assertTrue(ask.getButton(DialogInterface.BUTTON_NEGATIVE).hasFocus());
                assertTrue(dialogMessage(ask).contains("Read clipboard"));
                ask.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
                idle();
                assertFalse(state.clipboardReadEnabled());
                read.performClick();
                latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertTrue(state.clipboardReadEnabled());
                read.performClick();
                assertFalse(state.clipboardReadEnabled());
                read.performClick();
                AlertDialog expired = latestDialog();
                state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"phase\":\"active\"", "\"phase\":\"ended\"")));
                idle();
                assertFalse(expired.isShowing());
                expired.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertFalse(state.clipboardReadEnabled());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void devicesGatePeripheralClipboardAndNotificationTogglesOnLiveGrants() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"displays\":2",
                    "\"capabilities\":{\"microphone\":true},\"displays\":2")));
            transport.reply("pc", "workstation.manage", NativeApiFixtures.ok(MANAGE_JSON));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_DEVICES);
                state.applyManageJson(Json.parseObject(MANAGE_JSON));
                assertTrue(views.peripheralSwitch("playback").isEnabled());
                assertTrue(views.peripheralSwitch("playback").isChecked());
                assertTrue(views.peripheralSwitch("microphone").isEnabled());
                assertFalse(views.peripheralSwitch("webcam").isEnabled());
                assertFalse(views.peripheralSwitch("webcam").isChecked());
                assertFalse(views.peripheralSwitch("printer").isEnabled());
                assertTrue(views.clipboardReadSwitch().isEnabled());
                assertTrue(views.clipboardReadSwitch().isChecked());
                assertFalse(views.clipboardWriteSwitch().isEnabled());
                assertFalse(views.clipboardWriteSwitch().isChecked());
                assertTrue(views.notificationsSwitch().isEnabled());
                assertTrue(views.notificationsSwitch().isChecked());

                views.peripheralSwitch("playback").performClick();
                idle();
                assertFalse(state.isPeripheralClassEnabled("playback"));
                assertEquals(Arrays.asList("pc|workstation.manage"), transport.calls);
                Json.Obj detach = body(0).getObject("operation");
                assertEquals("detach_peripheral", detach.getString("op"));
                assertEquals(11, detach.getUnsignedLong("peripheral"));

                views.clipboardReadSwitch().performClick();
                idle();
                assertFalse(state.clipboardReadEnabled());
                views.notificationsSwitch().performClick();
                idle();
                assertFalse(state.notificationsEnabled());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void declineOnlyDismissesTheDisplayedOfferWithoutStartingATransfer() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            WorkHostState state = connectedState();
            WorkHostState.FileOffer first = new WorkHostState.FileOffer(
                    "offer-1", "report.pdf", "incoming", 4096, true);
            WorkHostState.FileOffer replacement = new WorkHostState.FileOffer(
                    "offer-1", "revision.pdf", "incoming", 8000, true);
            state.setFileOffers(Collections.singletonList(first));
            WorkSubViews views = new WorkSubViews(controller.get(), state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                click(views.filesPage(), "Decline");
                assertTrue(state.fileOffers().isEmpty());
                state.setFileOffers(Collections.singletonList(replacement));
                state.declineFileOffer(first);
                assertEquals(Collections.singletonList(replacement), state.fileOffers());
                assertTrue(state.transfers().isEmpty());
                assertTrue(transport.calls.isEmpty());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void filesShowOffersMountsTransfersAndRequireConsentToAcceptOrResume() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON
                    .replace("\"files_write\":false", "\"files_write\":true")));
            state.setFileOffers(Collections.singletonList(
                    new WorkHostState.FileOffer("offer-1", "report.pdf", "incoming", 4096, true)));
            state.setMounts(Collections.singletonList(
                    new WorkHostState.MountSummary("Shared", "/work/shared", "read/write")));
            state.setTransfers(Collections.singletonList(
                    new WorkHostState.FileTransfer("old", "draft.txt", "outgoing", 10, 100, "resumable", true)));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                List<String> texts = texts(views.filesPage());
                assertTrue(texts.stream().anyMatch(text -> text.contains("report.pdf")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("Consent required")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("Shared")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("/work/shared")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("draft.txt")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("resumable")));

                click(views.filesPage(), "Accept");
                AlertDialog accept = latestDialog();
                assertTrue(dialogMessage(accept).contains("Only this file offer is approved"));
                accept.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
                idle();
                assertEquals(1, state.fileOffers().size());
                click(views.filesPage(), "Accept");
                latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertTrue(state.fileOffers().isEmpty());
                assertEquals(2, state.transfers().size());

                // Cancel the active offer-1 transfer first (single active transfer exclusivity).
                state.cancelTransfer("offer-1");
                views.render();
                click(views.filesPage(), "Resume");
                AlertDialog resume = latestDialog();
                assertTrue(dialogMessage(resume).contains("fresh consent is required"));
                resume.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertEquals("active", state.transfers().get(0).state);

                click(views.filesPage(), "Cancel");
                assertTrue(state.transfers().get(0).isCancelled());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void performanceOffersQualityModesProfilesCustomLimitsAndScopedTelemetry() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_PERFORMANCE);
                List<String> texts = texts(views.performancePage());
                for (WorkHostState.QualityMode mode : WorkHostState.QualityMode.values()) {
                    assertTrue("Missing quality mode " + mode.label,
                            texts.stream().anyMatch(text -> text.equals(mode.label)));
                }
                assertTrue(texts.stream().anyMatch(text -> text.contains("Compatibility badge")));
                assertTrue(texts.stream().anyMatch(text -> text.startsWith("Second desktop · Video rate")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("60.000 fps")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("45.0 Mbps")));
                assertTrue(texts.stream().anyMatch(text -> text.contains("120 ms")));

                click(views.performancePage(), "Lossless desktop");
                assertEquals(WorkHostState.QualityMode.LOSSLESS_DESKTOP, state.qualityMode());

                click(views.performancePage(), "Custom");
                assertEquals(WorkHostState.ResourceProfile.CUSTOM, state.resourceProfile());
                assertNotNull(button(views.performancePage(), "Save limits on this device"));
                StepSlider cpu = firstSlider(views.performancePage());
                assertNotNull(cpu);
                assertEquals("CPU limit", String.valueOf(cpu.getContentDescription()));
                cpu.setPosition(20 - cpu.getKeyStep());
                cpu.onKeyDown(KeyEvent.KEYCODE_DPAD_RIGHT, new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT));
                click(views.performancePage(), "Save limits on this device");
                assertEquals(25, state.customCpuLimitPercent());

                click(views.performancePage(), "Second desktop priority");
                assertEquals(WorkHostState.ResourceProfile.WORKSTATION_PRIORITY, state.resourceProfile());
                assertNull(findButton(views.performancePage(), "Save limits on this device"));
                assertTrue(transport.calls.isEmpty());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void toolbarAutoHidesKeepsReleaseVisibleAndConfirmsRestartAndEnd() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            AtomicInteger switches = new AtomicInteger();
            WorkToolbar toolbar = new WorkToolbar(activity, state, switches::incrementAndGet);
            state.applyAppsJson(Json.parseObject(APPS_JSON));

            assertEquals(View.VISIBLE, toolbar.releaseInputButton().getVisibility());
            assertTrue(texts(toolbar).contains("Sharing · 1"));
            assertTrue(texts(toolbar).contains("Not recording"));
            assertTrue(texts(toolbar).contains("Audience 1"));
            assertEquals("Release input", toolbar.releaseInputButton().getText().toString());

            toolbar.releaseInputButton().performClick();
            idle();
            assertTrue(state.isInputReleased());
            assertEquals("Input released", toolbar.releaseInputButton().getText().toString());

            state.setRecording(true);
            toolbar.render();
            assertTrue(texts(toolbar).contains("Recording"));

            toolbar.hideControls();
            assertEquals(View.GONE, toolbar.controlsScroll().getVisibility());
            assertTrue(toolbar.isAutoHidden());
            assertEquals(View.VISIBLE, toolbar.releaseInputButton().getVisibility());
            toolbar.showControls();
            assertEquals(View.VISIBLE, toolbar.controlsScroll().getVisibility());
            assertFalse(toolbar.isAutoHidden());

            toolbar.switcherButton().performClick();
            assertEquals(1, switches.get());

            assertEquals("Hand off control", toolbar.continueButton().getText().toString());
            toolbar.continueButton().performClick();
            AlertDialog handoffCancel = latestDialog();
            assertTrue(dialogMessage(handoffCancel).contains("The second desktop keeps running"));
            handoffCancel.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
            idle();
            assertTrue("Cancel never hands off control", transport.calls.isEmpty());
            assertTrue(state.hasAttachment());
            toolbar.continueButton().performClick();
            AlertDialog handoffConfirm = latestDialog();
            handoffConfirm.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals(Arrays.asList("pc|workstation.session"), transport.calls);
            assertEquals("handoff", body(0).getObject("action").getString("action"));

            transport.calls.clear();
            transport.arguments.clear();
            toolbar.disconnectButton().performClick();
            idle();
            assertEquals("disconnect", body(0).getObject("action").getString("action"));
            assertFalse(state.hasAttachment());

            // Reconnect for restart/end which need the live attachment.
            state.start();
            idle();
            transport.calls.clear();
            transport.arguments.clear();

            toolbar.restartButton().performClick();
            AlertDialog restart = latestDialog();
            String restartMessage = dialogMessage(restart);
            assertTrue(restartMessage.contains("leaves the PC running"));
            assertTrue(restartMessage.contains("App 101"));
            restart.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
            idle();
            assertTrue("Cancel never restarts", transport.calls.isEmpty());
            toolbar.restartButton().performClick();
            AlertDialog restartAgain = latestDialog();
            restartAgain.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals("restart", body(0).getObject("action").getString("action"));
            assertTrue(body(0).getObject("action").getBoolean("confirm_restart"));

            transport.calls.clear();
            transport.arguments.clear();
            toolbar.endButton().performClick();
            AlertDialog end = latestDialog();
            String endMessage = dialogMessage(end);
            assertTrue(endMessage.contains("may lose unsaved changes"));
            assertTrue(endMessage.contains("Leave"));
            assertTrue("Cancel holds focus by default",
                    end.getButton(DialogInterface.BUTTON_NEGATIVE).hasFocus());
            end.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
            idle();
            assertTrue("Cancel never ends the workstation", transport.calls.isEmpty());
            toolbar.endButton().performClick();
            AlertDialog endAgain = latestDialog();
            endAgain.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals("end", body(0).getObject("action").getString("action"));
            assertTrue(body(0).getObject("action").getBoolean("confirm_end"));
            assertEquals("ended", state.phase());
        }
    }

    @Test
    public void windowSwitcherShowsSurfacesSelectsAndExposesFreeformHook() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            transport.reply("pc", "workstation.apps", NativeApiFixtures.ok(APPS_JSON));
            state.applyAppsJson(Json.parseObject(APPS_JSON));
            state.applyDisplaysJson(Json.parseObject(DISPLAYS_JSON));
            WorkWindowSwitcher switcher = new WorkWindowSwitcher(activity, state);
            assertEquals(View.GONE, switcher.getVisibility());
            assertFalse(switcher.isOpen());
            assertEquals(5, switcher.surfaceCount());

            List<String> selected = new ArrayList<>();
            switcher.setSelectionListener(new WorkWindowSwitcher.SelectionListener() {
                @Override public void onSelectApp(WorkHostState.App app) {
                    selected.add("app:" + app.appId);
                }
                @Override public void onSelectDisplay(WorkHostState.Display display) {
                    selected.add("display:" + display.id);
                }
                @Override public void onNextWindow() {
                    selected.add("next");
                }
            });
            switcher.setWindows(1, 1);
            switcher.show();
            assertFalse(texts(switcher).stream().anyMatch(text -> text.startsWith("Window")));
            switcher.setWindows(2, 3);
            click(switcher, "Window 2 of 3, show the next one");
            assertEquals(Collections.singletonList("next"), selected);
            selected.clear();
            assertEquals(View.VISIBLE, switcher.getVisibility());
            assertTrue(switcher.isOpen());
            assertTrue(texts(switcher).stream().anyMatch(text -> text.contains("App 101")));
            assertTrue(texts(switcher).stream().anyMatch(text -> text.contains("Display 2")));
            click(switcher, "App 101 · Running");
            click(switcher, "Display 2 · 1080 × 1920");
            assertEquals(Arrays.asList("app:101", "display:2"), selected);
            assertTrue("Selecting a surface does not start an app by itself", transport.calls.isEmpty());
            switcher.toggle();
            assertEquals(View.GONE, switcher.getVisibility());

            Intent intent = WorkWindowSwitcher.freeformWindowIntent(activity, 303);
            assertEquals(WorkWindowSwitcher.ACTION_WORK_APP_WINDOW, intent.getAction());
            assertEquals(activity.getPackageName(), intent.getPackage());
            assertEquals(303, intent.getLongExtra(WorkWindowSwitcher.EXTRA_APP_ID, 0));
            assertFalse(intent.toUri(Intent.URI_INTENT_SCHEME).contains("opaque-attachment"));

            shadowOf(activity.getPackageManager()).setSystemFeature(
                    PackageManager.FEATURE_FREEFORM_WINDOW_MANAGEMENT, false);
            assertFalse(WorkWindowSwitcher.supportsFreeformWindows(activity));
            assertFalse(WorkWindowSwitcher.launchInFreeformWindow(activity, 101, null));
            shadowOf(activity.getPackageManager()).setSystemFeature(
                    PackageManager.FEATURE_FREEFORM_WINDOW_MANAGEMENT, true);
            assertTrue(WorkWindowSwitcher.supportsFreeformWindows(activity));
        }
    }

    @Test
    public void devicesShowsSecurityKeysAndWebAuthnBannerRequiresExplicitApproval() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON
                    .replace("\"peripherals\":[\"playback\",\"microphone\"]",
                            "\"peripherals\":[\"playback\",\"microphone\",\"security_key\"]")
                    .replace("\"telemetry\":{",
                            "\"capabilities\":{\"security_key\":true},\"telemetry\":{")));
            final byte[] ceremony = new byte[16];
            java.util.Arrays.fill(ceremony, (byte) 0x5c);
            final byte[] cbor = new byte[]{
                    0x02, (byte) 0xa1, 0x01, 0x6a, 'g', 'i', 't', 'h', 'u', 'b', '.', 'c', 'o', 'm'
            };
            final byte[] response = new byte[]{0x00, (byte) 0xa1, 0x02, 0x03};
            final java.util.ArrayDeque<WorkSessionBridge.WebAuthnMessage> queue =
                    new java.util.ArrayDeque<>();
            final int[] cancelCount = {0};
            final byte[][] responded = {null};
            WorkTestBridge webAuthnTransport = new WorkTestBridge() {
                @Override
                public WorkSessionBridge.WebAuthnMessage pollWebAuthn() {
                    return queue.pollFirst();
                }

                @Override
                public boolean respondWebAuthn(byte[] ceremonyId, byte[] cborResponse) {
                    if (!java.util.Arrays.equals(ceremony, ceremonyId)) return false;
                    responded[0] = cborResponse.clone();
                    return true;
                }

                @Override
                public boolean cancelWebAuthn(byte[] ceremonyId) {
                    if (!java.util.Arrays.equals(ceremony, ceremonyId)) return false;
                    cancelCount[0]++;
                    return true;
                }
            };
            final int[] approved = {0};
            WorkWebAuthnBridge.Authenticator auth = new WorkWebAuthnBridge.Authenticator() {
                @Override
                public void perform(WorkWebAuthnBridge.Request request,
                                    WorkWebAuthnBridge.Authenticator.Callback callback) {
                    approved[0]++;
                    callback.onResponse(response.clone());
                }

                @Override
                public void cancel() {
                }
            };
            WorkWebAuthnBridge bridge = new WorkWebAuthnBridge(
                    webAuthnTransport, auth, "Studio PC");
            bridge.setEnabled(true);
            WorkSubViews views = new WorkSubViews(activity, state, bridge);
            try {
                views.selectTab(WorkSubViews.TAB_DEVICES);
                MaterialSwitch securityKeys = views.peripheralSwitch("security_key");
                assertNotNull(securityKeys);
                assertTrue(securityKeys.isEnabled());
                assertEquals(View.GONE, views.webAuthnBanner().getVisibility());

                queue.addLast(WorkSessionBridge.WebAuthnMessage.request(
                        ceremony, "github.com", 30_000, cbor));
                bridge.poll();
                idle();
                assertEquals(View.VISIBLE, views.webAuthnBanner().getVisibility());
                assertEquals("Studio PC is asking for a security key for github.com",
                        views.webAuthnMessage().getText().toString());
                assertEquals(View.VISIBLE, views.webAuthnApproveButton().getVisibility());
                assertEquals("Use security key", views.webAuthnApproveButton().getText().toString());
                assertEquals("Cancel", views.webAuthnCancelButton().getText().toString());
                assertEquals(0, approved[0]);

                views.webAuthnApproveButton().performClick();
                idle();
                assertEquals(1, approved[0]);
                assertNotNull(responded[0]);
                assertTrue(java.util.Arrays.equals(response, responded[0]));
                assertEquals(View.GONE, views.webAuthnBanner().getVisibility());

                // A second request cancelled from the banner never invokes the authenticator.
                queue.addLast(WorkSessionBridge.WebAuthnMessage.request(
                        ceremony, "github.com", 30_000, cbor));
                bridge.poll();
                idle();
                assertEquals(View.VISIBLE, views.webAuthnBanner().getVisibility());
                views.webAuthnCancelButton().performClick();
                idle();
                assertEquals(1, approved[0]);
                assertEquals(1, cancelCount[0]);
                assertEquals(View.GONE, views.webAuthnBanner().getVisibility());
            } finally {
                views.dispose();
            }

            // Without the capability the Security keys switch stays disabled.
            WorkHostState legacy = connectedState();
            legacy.applyStatusJson(Json.parseObject(STATUS_JSON));
            WorkSubViews legacyViews = new WorkSubViews(activity, legacy);
            try {
                legacyViews.selectTab(WorkSubViews.TAB_DEVICES);
                MaterialSwitch legacySwitch = legacyViews.peripheralSwitch("security_key");
                assertNotNull(legacySwitch);
                assertFalse(legacySwitch.isEnabled());
                assertTrue(texts(legacyViews.devicesPage()).contains("Security keys"));
                assertTrue(texts(legacyViews.devicesPage()).stream()
                        .noneMatch(text -> text.toLowerCase(java.util.Locale.ROOT)
                                .contains("experimental")));
                assertFalse(texts(legacyViews.devicesPage()).stream()
                        .anyMatch(text -> text.toLowerCase(java.util.Locale.ROOT)
                                .contains("dvcs")));
            } finally {
                legacyViews.dispose();
            }
        }
    }

    @Test
    public void lifecycleDialogsAlwaysRequireExplicitConfirmation() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            AtomicInteger confirmed = new AtomicInteger();

            AlertDialog restart = WorkLifecycleDialogs.confirmRestart(activity,
                    Arrays.asList("App 101", "App 303"), confirmed::incrementAndGet);
            String restartMessage = dialogMessage(restart);
            assertTrue(restartMessage.contains("leaves the PC running"));
            assertTrue(restartMessage.contains("App 101, App 303"));
            restart.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
            idle();
            assertEquals(0, confirmed.get());

            AlertDialog end = WorkLifecycleDialogs.confirmEnd(activity, confirmed::incrementAndGet);
            assertTrue(dialogMessage(end).contains("may lose unsaved changes"));
            idle();
            assertTrue("Cancel is the default", end.getButton(DialogInterface.BUTTON_NEGATIVE).hasFocus());
            end.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals(1, confirmed.get());

            AlertDialog handoff = WorkLifecycleDialogs.confirmHandoff(activity, confirmed::incrementAndGet);
            assertTrue(dialogMessage(handoff).contains("The second desktop keeps running"));
            handoff.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals(2, confirmed.get());

            AlertDialog transfer = WorkLifecycleDialogs.confirmTransfer(activity, 101, 2,
                    confirmed::incrementAndGet);
            assertTrue(dialogMessage(transfer).contains("original window may close"));
            transfer.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals(3, confirmed.get());

            AlertDialog accept = WorkLifecycleDialogs.confirmFileTransfer(activity, "report.pdf",
                    false, confirmed::incrementAndGet);
            assertTrue(dialogMessage(accept).contains("Only this file offer is approved"));
            accept.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            idle();
            assertEquals(4, confirmed.get());

            AlertDialog resume = WorkLifecycleDialogs.confirmFileTransfer(activity, "draft.txt",
                    true, confirmed::incrementAndGet);
            assertTrue(dialogMessage(resume).contains("fresh consent is required"));
            resume.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
            idle();
            assertEquals(4, confirmed.get());
        }
    }

    @Test
    public void filesViewBrowsesSharedFoldersAndShowsDownloadUploadAvailability() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON
                    .replace("\"files_write\":false", "\"files_write\":true")
                    .replace("\"displays\":2",
                            "\"capabilities\":{\"files_download\":true},\"displays\":2")));
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\","
                            + "\"read_only\":false}]}"));
            state.refreshShares();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                assertTrue(texts(views.filesPage()).stream().anyMatch(t -> t.contains("Docs")));
                assertEquals(Arrays.asList("list_shares"),
                        Collections.singletonList(body(0).getObject("operation").getString("op")));
                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                        "{\"revision\":5,\"generation\":2,\"request_id\":4,"
                                + "\"policy_revision\":9,\"entries\":["
                                + "{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                                + "\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"},"
                                + "{\"entry_id\":56,\"name\":\"Invoices\",\"is_dir\":true}]}"));
                click(views.filesPage(), "Open");
                List<String> folderTexts = texts(views.filesPage());
                assertTrue(folderTexts.stream().anyMatch(t -> t.contains("report.txt")));
                assertTrue(folderTexts.stream().anyMatch(t -> t.contains("Invoices")));
                assertTrue(button(views.filesPage(), "Download").isEnabled());
                assertNotNull(button(views.filesPage(), "Upload file"));
                assertFalse(button(views.filesPage(), "Up").isEnabled());

                // A first page with nothing to show is no empty folder while more follow.
                String empty = activity.getString(R.string.ws_files_empty);
                String page = "{\"revision\":5,\"generation\":2,\"request_id\":5,"
                        + "\"policy_revision\":9,\"entries\":[]";
                transport.reply("pc", "workstation.files",
                        NativeApiFixtures.ok(page + ",\"next_cursor\":\"c1\"}"));
                state.refreshDirectory();
                assertFalse(texts(views.filesPage()).contains(empty));
                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(page + "}"));
                click(views.filesPage(), "Load more");
                assertTrue(texts(views.filesPage()).contains(empty));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void filesClipboardUploadRequiresBothClipboardWriteAndFilesWriteGrants()
            throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            String both = STATUS_JSON
                    .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                    .replace("\"files_write\":false", "\"files_write\":true");
            state.applyStatusJson(Json.parseObject(both));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                MaterialButton upload = button(views.filesPage(), "Send file via clipboard");
                assertTrue("Both live grants must enable the explicit clipboard upload control",
                        upload.isEnabled());

                state.applyStatusJson(Json.parseObject(both
                        .replace("\"clipboard_write\":true", "\"clipboard_write\":false")));
                views.render();
                assertFalse("Missing Clipboard write grant must disable clipboard upload",
                        button(views.filesPage(), "Send file via clipboard").isEnabled());
                assertTrue(texts(views.filesPage()).stream()
                        .anyMatch(t -> t.contains("“Write clipboard”")));

                state.applyStatusJson(Json.parseObject(both
                        .replace("\"files_write\":true", "\"files_write\":false")));
                views.render();
                assertFalse("Missing Files write grant must disable clipboard upload",
                        button(views.filesPage(), "Send file via clipboard").isEnabled());
                assertTrue(texts(views.filesPage()).stream()
                        .anyMatch(t -> t.contains("“Write files”")));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void viewerWithSavedGrantsCannotStartPickersAcceptOrResumeAndCancelStaysAvailable()
            throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            String both = STATUS_JSON
                    .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                    .replace("\"files_write\":false", "\"files_write\":true")
                    .replace("\"displays\":2",
                            "\"capabilities\":{\"files_download\":true},\"displays\":2");
            WorkHostState state = new WorkHostState(client(), Runnable::run, Runnable::run);
            state.applyStatusJson(Json.parseObject(both));
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            state.start();
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\","
                            + "\"read_only\":false}]}"));
            state.refreshShares();
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                            + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\""
                            + sha + "\"}]}"));
            state.openShare(state.shares().get(0));
            state.upsertClipboardFileOffer(new WorkSessionBridge.ClipboardFileOffer(
                    5L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                            1L, 44L, 2L, 12L, sha, "clip.pdf"))));
            state.addFileOffer(new WorkHostState.FileOffer(
                    "offer-1", "report.pdf", "incoming", 4096, true));
            state.setTransfers(Collections.singletonList(new WorkHostState.FileTransfer(
                    "7", "draft.txt", "upload", 0, 10, "resumable", true, true)));
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                    TICKET_JSON.replace("\"role\":\"control\"", "\"role\":\"viewer\"")));
            state.watch();
            assertTrue(state.hasAttachment());
            assertTrue(state.grants().control);
            assertTrue(state.grants().canClipboardWrite());
            assertTrue(state.grants().canFilesWrite());
            assertFalse(state.hasLiveControlAttachment());
            transport.calls.clear();
            transport.arguments.clear();

            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                MaterialButton clipUpload = button(views.filesPage(),
                        "Send file via clipboard");
                assertFalse(clipUpload.isEnabled());
                assertNull("Viewer must not see an active ordinary Download picker control",
                        findButton(views.filesPage(), "Download"));
                assertNull("Viewer must not see an active ordinary Upload picker control",
                        findButton(views.filesPage(), "Upload file"));
                MaterialButton accept = button(views.filesPage(), "Accept");
                assertFalse(accept.isEnabled());
                MaterialButton resume = button(views.filesPage(), "Resume");
                assertFalse(resume.isEnabled());
                assertTrue("Cancelling a retired/suspended transfer stays available",
                        button(views.filesPage(), "Cancel").isEnabled());
                assertTrue(texts(views.filesPage()).stream()
                        .anyMatch(t -> t.contains("second desktop control")));

                clipUpload.performClick();
                accept.performClick();
                resume.performClick();
                idle();
                assertNull("Viewer must never launch the document picker",
                        WorkFilePickerFragment.find(activity));
                assertTrue(transport.calls.isEmpty());

                state.markTransportLost();
                views.render();
                assertNull(findButton(views.filesPage(), "Send file via clipboard"));
                assertFalse(button(views.filesPage(), "Resume").isEnabled());
                assertNull(WorkFilePickerFragment.find(activity));
                assertTrue(transport.calls.isEmpty());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void lossOfControlDuringClipboardUploadPickerRetiresResultAndFreshControllerCanPick()
            throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkSessionController.Host shell = new WorkSessionController.Host() {
                @Override public void bindWorkState(WorkHostState s) { }
                @Override public void onWorkError(String a,
                        com.limelight.nativeapi.NativeApiException e) { }
                @Override public android.content.Context context() { return activity; }
            };
            WorkSessionController session = new WorkSessionController(
                    client(), bridge, new byte[]{1, 2, 3}, shell,
                    Runnable::run, Runnable::run);
            String both = STATUS_JSON
                    .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                    .replace("\"files_write\":false", "\"files_write\":true");
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
            session.refresh(true);
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            session.start();
            WorkSubViews views = new WorkSubViews(activity, session.state());
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_FILES);
                click(views.filesPage(), "Send file via clipboard");
                WorkFilePickerFragment picker = WorkFilePickerFragment.find(activity);
                assertNotNull(picker);
                assertTrue(picker.isPickInFlight());
                java.io.File workDir = new java.io.File(activity.getCacheDir(), "work-files");
                int stagedBefore = workDir.list() == null ? 0 : workDir.list().length;

                session.applyStatusJson(Json.parseObject(both.replace(
                        "\"role\":\"control\"", "\"role\":\"viewer\"")));
                assertTrue(session.state().grants().control);
                assertTrue(session.state().grants().canClipboardWrite());
                assertTrue(session.state().grants().canFilesWrite());
                assertFalse(session.state().canSendClipboardFiles());
                android.content.Intent result = new android.content.Intent();
                result.setData(android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:secret.txt"));
                picker.onActivityResult(8403, android.app.Activity.RESULT_OK, result);
                idle();
                assertFalse(picker.isPickInFlight());
                assertFalse(picker.hasPendingResult());
                assertTrue(bridge.copiedClipboardFiles.isEmpty());
                assertTrue(bridge.clipboardFileBegins.isEmpty());
                assertTrue(session.state().transfers().isEmpty());
                int stagedAfter = workDir.list() == null ? 0 : workDir.list().length;
                assertEquals("Denied picker result must not create staging", stagedBefore, stagedAfter);
                assertTrue(texts(views.filesPage()).stream()
                        .anyMatch(t -> t.contains("second desktop control")));

                // Restoring the fresh controller allows a new explicit picker launch.
                session.applyStatusJson(Json.parseObject(both));
                views.render();
                click(views.filesPage(), "Send file via clipboard");
                assertTrue(picker.isPickInFlight());
                picker.onActivityResult(8403, android.app.Activity.RESULT_OK, result);
                assertTrue("A stale picker cannot finish the new selection", picker.isPickInFlight());
                picker.onActivityResult(8407, android.app.Activity.RESULT_CANCELED, null);
                idle();
                assertFalse(picker.isPickInFlight());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void writeOnlyFolderAllowsRootUploadWithoutListingAndRejectsLatePickerResults() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            String writeOnly = STATUS_JSON.replace("\"files_read\":true", "\"files_read\":false")
                    .replace("\"files_write\":false", "\"files_write\":true");
            state.applyStatusJson(Json.parseObject(writeOnly));
            String folder = "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                    + "\"shares\":[{\"share_id\":3,\"name\":\"Drop box\",\"read_only\":false}]}";
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(folder));
            state.refreshShares();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_FILES);
                assertNull(state.currentShareId());
                assertNull(findButton(views.filesPage(), activity.getString(R.string.ws_files_open)));
                click(views.filesPage(), "Upload file");
                WorkFilePickerFragment picker = WorkFilePickerFragment.find(activity);
                assertNotNull(picker);
                assertTrue(picker.isPickInFlight());
                assertEquals("Only the share list should have been fetched", 1, transport.calls.size());
                android.content.Intent file = new android.content.Intent().setData(android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:note.txt"));
                picker.onActivityResult(8404, android.app.Activity.RESULT_OK, file);
                assertTrue("A result for another operation must be ignored", picker.isPickInFlight());
                state.applyStatusJson(Json.parseObject(STATUS_JSON));
                state.applyStatusJson(Json.parseObject(writeOnly));
                picker.onActivityResult(8401, android.app.Activity.RESULT_OK, file);
                idle();
                assertFalse(picker.isPickInFlight());
                assertEquals(1, transport.calls.size());
                assertTrue(texts(views.filesPage()).contains(activity.getString(R.string.ws_files_state_cancelled)));
                click(views.filesPage(), "Upload file");
                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                        folder.replace("\"request_id\":2", "\"request_id\":3")
                                .replace("\"read_only\":false", "\"read_only\":true")
                                .replace("\"policy_revision\":9", "\"policy_revision\":10")));
                state.refreshShares();
                picker.onActivityResult(8405, android.app.Activity.RESULT_OK, file);
                idle();
                assertNull(findButton(views.filesPage(), "Upload file"));
                assertEquals("No upload after the share became read-only", 2, transport.calls.size());
                assertNull(state.currentShareId());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void finishedTransfersCannotBeCancelledByAnOldButtonOrCommand() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_FILES);
                state.applyFileEvent(new WorkSessionBridge.FileEvent(
                        1L, "memo.pdf", "download", "finishing", 99, 100, null));
                MaterialButton previous = button(views.filesPage(), "Cancel");
                state.applyFileEvent(new WorkSessionBridge.FileEvent(
                        1L, "memo.pdf", "download", "done", 100, 100, null));
                state.applyFileEvent(new WorkSessionBridge.FileEvent(
                        2L, "draft.pdf", "upload", "failed", 1, 100, null));
                assertNull(findButton(views.filesPage(), "Cancel"));
                previous.performClick();
                state.cancelTransfer("1");
                state.cancelTransfer("2");
                assertEquals("done", state.transfers().get(0).state);
                assertEquals("failed", state.transfers().get(1).state);
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void lossOfControlDuringOrdinaryUploadAndDownloadPickersDeniesStagingAndTransfer()
            throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkTestBridge bridge = new WorkTestBridge();
            WorkSessionController.Host shell = new WorkSessionController.Host() {
                @Override public void bindWorkState(WorkHostState s) { }
                @Override public void onWorkError(String a,
                        com.limelight.nativeapi.NativeApiException e) { }
                @Override public android.content.Context context() { return activity; }
            };
            WorkSessionController session = new WorkSessionController(
                    client(), bridge, new byte[]{1, 2, 3}, shell,
                    Runnable::run, Runnable::run);
            String both = STATUS_JSON
                    .replace("\"files_write\":false", "\"files_write\":true")
                    .replace("\"displays\":2",
                            "\"capabilities\":{\"files_download\":true},\"displays\":2");
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
            session.refresh(true);
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            session.start();
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\","
                            + "\"read_only\":false}]}"));
            session.state().refreshShares();
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                            + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\""
                            + sha + "\"}]}"));
            session.state().openShare(session.state().shares().get(0));
            WorkSubViews views = new WorkSubViews(activity, session.state());
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_FILES);
                click(views.filesPage(), "Upload file");
                WorkFilePickerFragment picker = WorkFilePickerFragment.find(activity);
                assertNotNull(picker);
                assertTrue(picker.isPickInFlight());
                int callsBeforeUpload = transport.calls.size();
                session.applyStatusJson(Json.parseObject(both.replace(
                        "\"role\":\"control\"", "\"role\":\"viewer\"")));
                android.content.Intent upload = new android.content.Intent();
                upload.setData(android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:up.txt"));
                picker.onActivityResult(8401, android.app.Activity.RESULT_OK, upload);
                idle();
                assertFalse(picker.isPickInFlight());
                assertEquals("Denied upload picker result must not prepare an upload",
                        callsBeforeUpload, transport.calls.size());
                assertTrue(bridge.fileBegins.isEmpty());
                assertTrue(texts(views.filesPage()).stream()
                        .anyMatch(t -> t.contains("second desktop control")));

                assertTrue(session.state().shares().isEmpty());
                assertTrue(session.state().directoryEntries().isEmpty());
                assertNull(session.state().currentShareId());
                session.applyStatusJson(Json.parseObject(both));
                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                        "{\"revision\":6,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                                + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
                session.state().refreshShares();
                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                        "{\"revision\":7,\"generation\":2,\"request_id\":5,\"policy_revision\":9,"
                                + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                                + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\""
                                + sha + "\"}]}"));
                session.state().openShare(session.state().shares().get(0));
                views.render();
                click(views.filesPage(), "Download");
                assertTrue(picker.isPickInFlight());
                int callsBeforeDownload = transport.calls.size();
                session.applyStatusJson(Json.parseObject(both.replace(
                        "\"role\":\"control\"", "\"role\":\"viewer\"")));
                android.content.Intent download = new android.content.Intent();
                download.setData(android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:report.txt"));
                picker.onActivityResult(8402, android.app.Activity.RESULT_OK, download);
                idle();
                assertFalse(picker.isPickInFlight());
                assertEquals("Denied download picker result must not Stat or start a transfer",
                        callsBeforeDownload, transport.calls.size());
                assertTrue(bridge.fileBegins.isEmpty());
                assertTrue(session.state().transfers().isEmpty());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void fullDesktopSwitchConfirmsDisconnectsViewersAndLocksWithoutCapability() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
            HostEndpoint endpoint = HostEndpoint.of(host, "unique", NativeApiFixtures.crypto());
            List<String> calls = new ArrayList<>();
            List<String> args = new ArrayList<>();
            final List<Runnable> pendingWork = new ArrayList<>();
            final boolean[] manualWorker = {false};
            final String[] switchBehavior = {"desktop"};
            NativeApiClient seqClient = new NativeApiClient((ep, op, arg) -> {
                calls.add(ep.hostUuid + "|" + op);
                args.add(arg);
                if ("workstation.session".equals(op)) {
                    Json.Obj req = Json.parseObject(arg);
                    Json.Obj action = req.getObject("action");
                    if ("switch_presentation".equals(action.getString("action"))) {
                        if ("concurrent_join".equals(switchBehavior[0])) {
                            return NativeApiFixtures.ok("{\"result\":\"refused\",\"request_id\":3,"
                                    + "\"reason\":\"revision_conflict\","
                                    + "\"message\":\"Another viewer joined; confirm again.\"}");
                        }
                        if ("fail".equals(switchBehavior[0])) {
                            throw new com.limelight.nativeapi.NativeApiException(
                                    com.limelight.nativeapi.NativeApiException.Kind.API,
                                    "presentation switch refused");
                        }
                        String target = action.getString("target");
                        return NativeApiFixtures.ok(
                                "{\"result\":\"ticket\",\"request_id\":2,\"ticket\":{"
                                        + "\"attachment_token\":\"opaque\",\"generation\":2,"
                                        + "\"role\":\"control\",\"scope\":\"" + target + "\","
                                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}");
                    }
                    return NativeApiFixtures.ok(
                            "{\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
                                    + "\"attachment_token\":\"opaque\",\"generation\":2,"
                                    + "\"role\":\"control\",\"scope\":\"apps\","
                                    + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}");
                }
                if ("workstation.viewers".equals(op)) {
                    Json.Obj request = Json.parseObject(arg);
                    return NativeApiFixtures.ok(
                            "{\"revision\":9,\"generation\":2,\"request_id\":"
                                    + request.getUnsignedLong("request_id") + ",\"viewers\":["
                                    + "{\"visit\":9,\"role\":\"viewer\",\"device\":\"Tablet\","
                                    + "\"since_unix_ms\":1792303212000},"
                                    + "{\"visit\":15,\"role\":\"viewer\",\"device\":\"Phone\","
                                    + "\"since_unix_ms\":1792303260000}]}");
                }
                throw new com.limelight.nativeapi.NativeApiException(
                        com.limelight.nativeapi.NativeApiException.Kind.UNAVAILABLE, op);
            }, endpoint);
            WorkHostState state = new WorkHostState(seqClient,
                    cmd -> {
                        if (manualWorker[0]) pendingWork.add(cmd);
                        else cmd.run();
                    }, Runnable::run);
            state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"displays\":2",
                    "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2")));
            state.start();
            calls.clear();
            args.clear();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_OVERVIEW);
                click(views.overviewView(), "Full desktop");
                AlertDialog confirm = latestDialog();
                String singularMsg = dialogMessage(confirm);
                assertTrue("Singular viewer copy must be properly pluralized",
                        singularMsg.contains("removes 1 viewer."));
                assertFalse("Must never contain unpluralized viewer(s)",
                        singularMsg.contains("viewer(s)"));
                confirm.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
                idle();
                assertEquals(WorkHostState.PresentationKind.APPS, state.presentationKind());
                assertTrue(calls.isEmpty());

                // Delayed host confirmation keeps APPS selected until host Ticket { scope: "desktop" }.
                manualWorker[0] = true;
                click(views.overviewView(), "Full desktop");
                latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertEquals("Must stay in Apps while atomic switch is still in flight",
                        WorkHostState.PresentationKind.APPS, state.presentationKind());
                assertEquals(1, pendingWork.size());
                pendingWork.remove(0).run();
                assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP, state.presentationKind());
                assertEquals(Arrays.asList("pc|workstation.session"), calls);
                Json.Obj sw = Json.parseObject(args.get(0)).getObject("action");
                assertEquals("switch_presentation", sw.getString("action"));
                assertEquals("desktop", sw.getString("target"));
                assertTrue(sw.getBoolean("disconnect_viewers"));

                // Dialog created on attachment A cannot commit after attachment changes to B!
                manualWorker[0] = false;
                state.setPresentationKind(WorkHostState.PresentationKind.APPS);
                state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"displays\":2",
                        "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2")));
                click(views.overviewView(), "Full desktop");
                AlertDialog staleDialog = latestDialog();
                state.markTransportLost();
                state.start(); // attachment B
                calls.clear();
                staleDialog.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertEquals("Stale attachment A dialog must not commit on attachment B",
                        WorkHostState.PresentationKind.APPS, state.presentationKind());
                assertTrue(calls.isEmpty());

                // Host Refused(revision_conflict) aborts cleanly, stays in APPS, and refreshes viewers.
                switchBehavior[0] = "concurrent_join";
                click(views.overviewView(), "Full desktop");
                latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertEquals(WorkHostState.PresentationKind.APPS, state.presentationKind());
                assertEquals(2, state.audienceCount());

                // Now with 2 viewers, pluralized message says "removes 2 viewers.".
                switchBehavior[0] = "fail";
                click(views.overviewView(), "Full desktop");
                AlertDialog pluralDialog = latestDialog();
                assertTrue(dialogMessage(pluralDialog).contains("removes 2 viewers."));
                pluralDialog.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                assertEquals(WorkHostState.PresentationKind.APPS, state.presentationKind());

                // Non-controller role disables Full desktop even when host advertises capability.
                state.applyStatusJson(Json.parseObject(STATUS_JSON
                        .replace("\"control\":true", "\"control\":false")
                        .replace("\"displays\":2",
                                "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2")));
                views.selectTab(WorkSubViews.TAB_OVERVIEW);
                assertFalse(button(views.overviewView(), "Full desktop").isEnabled());

                // Without the host capability the control stays visible but disabled and honest.
                state.applyStatusJson(Json.parseObject(STATUS_JSON));
                views.selectTab(WorkSubViews.TAB_OVERVIEW);
                assertFalse(button(views.overviewView(), "Full desktop").isEnabled());
                assertTrue(texts(views.overviewView()).contains(
                        activity.getString(R.string.ws_presentation_unavailable)));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void tabletSwitchRequiresPenInputCapabilityInAdditionToGrant() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON
                    .replace("\"peripherals\":[\"playback\",\"microphone\"]",
                            "\"peripherals\":[\"playback\",\"tablet\"]")));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_DEVICES);
                assertFalse("Tablet switch must stay disabled without pen_input capability",
                        views.peripheralSwitch("tablet").isEnabled());

                state.applyStatusJson(Json.parseObject(STATUS_JSON
                        .replace("\"peripherals\":[\"playback\",\"microphone\"]",
                                "\"peripherals\":[\"playback\",\"tablet\"]")
                        .replace("\"displays\":2",
                                "\"capabilities\":{\"pen_input\":true},\"displays\":2")));
                views.render();
                assertTrue("Tablet switch enables when both pen_input and grant hold",
                        views.peripheralSwitch("tablet").isEnabled());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void safFilePickerSurvivesPauseResumeForSameAttachmentAndDropsStaleAttachmentResult()
            throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON
                    .replace("\"files_write\":false", "\"files_write\":true")
                    .replace("\"displays\":2",
                            "\"capabilities\":{\"files_download\":true},\"displays\":2")));
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
            state.refreshShares();
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                            + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                            + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
            state.openShare(state.shares().get(0));
            final List<android.net.Uri> downloadedUris = new ArrayList<>();
            state.setFileTransferHandler(new WorkHostState.FileTransferHandler() {
                @Override public void startDownload(long shareId,
                        NativeWorkstation.FileEntrySummary entry, long policyRevision,
                        android.net.Uri targetUri) {
                    downloadedUris.add(targetUri);
                }
                @Override public void startUpload(NativeWorkstation.PreparedUpload upload,
                        String name, long size, String sha256, String stagingPath) { }
                @Override public void resumeTransfer(long transferId) { }
                @Override public void cancelTransfer(long transferId) { }
            });

            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                // First click synchronously attaches WorkFilePickerFragment and launches SAF.
                click(views.filesPage(), "Download");
                WorkFilePickerFragment picker = WorkFilePickerFragment.find(activity);
                assertNotNull("Picker fragment must be attached synchronously on first launch", picker);
                assertTrue(picker.isPickInFlight());

                // Simulate pause -> view unbind -> SAF result -> resume -> view rebind on SAME attachment.
                controller.pause();
                views.dispose();
                android.content.Intent safResult = new android.content.Intent();
                android.net.Uri docUri = android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:report.txt");
                safResult.setData(docUri);
                picker.onActivityResult(8402, android.app.Activity.RESULT_OK, safResult);
                assertTrue("Pending SAF result must buffer across view disposal",
                        picker.hasPendingResult());
                controller.resume();

                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                        "{\"revision\":5,\"generation\":2,\"request_id\":5,\"policy_revision\":9,"
                                + "\"entry\":{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                                + "\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
                WorkSubViews rebound = new WorkSubViews(activity, state);
                try {
                    assertEquals(Collections.singletonList(docUri), downloadedUris);
                    assertFalse(picker.hasPendingResult());

                    // Launch a second pick, then detach/change attachment before result returns -> dropped!
                    rebound.selectTab(WorkSubViews.TAB_FILES);
                    click(rebound.filesPage(), "Download");
                    assertTrue(picker.isPickInFlight());
                    controller.pause();
                    state.markTransportLost();
                    picker.onActivityResult(8406, android.app.Activity.RESULT_OK, safResult);
                    controller.resume();
                    assertEquals("Stale SAF result after attachment loss must be dropped",
                            1, downloadedUris.size());
                } finally {
                    rebound.dispose();
                }
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void microphoneAvailabilityIsHonestWhenHostDoesNotAdvertiseIsolation() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_DEVICES);
                assertFalse(views.peripheralSwitch("microphone").isEnabled());
                click(views.devicesPage(), "Custom");
                assertTrue(texts(views.devicesPage()).contains(activity.getString(R.string.ws_microphone_unavailable)));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void localizedTransferStatesMountsHintAnd48dpButtonsAreApplied() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON
                    .replace("\"files_write\":false", "\"files_write\":true")
                    .replace("\"displays\":2",
                            "\"capabilities\":{\"files_download\":true},\"displays\":2")));
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Project Docs\",\"read_only\":false}]}"));
            state.refreshShares();
            state.applyFileEvent(new WorkSessionBridge.FileEvent(
                    7L, "draft.txt", "download", "resumable", 4096, 16384, null));

            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                List<String> filesTexts = texts(views.filesPage());
                // M4: Transfer state uses localized display label, not raw lowercase token.
                assertTrue(filesTexts.stream().anyMatch(t -> t.contains("Paused (resumable)")));
                // M4: When approved shared folders exist, mounts section must NOT contradict them.
                assertTrue(filesTexts.stream().anyMatch(t -> t.contains("No additional mounted drives")));
                assertFalse(filesTexts.stream().anyMatch(t -> t.contains("No folder mounts")));

                // Visual polish: Small Work buttons meet 48dp minimum touch target.
                android.widget.Button openBtn = button(views.filesPage(), "Open");
                int expectedMinPx = WorkStyle.dp(activity, 48);
                assertTrue("Small Work button minHeight must be >= 48dp",
                        openBtn.getMinHeight() >= expectedMinPx);
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void realControllerPauseFocusLossResumeSafDownloadUploadAndClipboardRoundTrip()
            throws Exception {
        try (ActivityController<TestScreen> actCtrl =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = actCtrl.get();
            WorkTestBridge workBridge = new WorkTestBridge();
            workBridge.releaseInputResetsClipboard = true;
            ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
            HostEndpoint endpoint = HostEndpoint.of(host, "unique", NativeApiFixtures.crypto());
            NativeApiClient client = new NativeApiClient(transport, endpoint);
            WorkSessionController.Host sessionHost = new WorkSessionController.Host() {
                @Override public void bindWorkState(WorkHostState s) { }
                @Override public void onWorkError(String a, com.limelight.nativeapi.NativeApiException e) { }
                @Override public android.content.Context context() { return activity; }
            };
            WorkSessionController sessionCtrl = new WorkSessionController(
                    client, workBridge, new byte[]{1, 2, 3}, sessionHost,
                    Runnable::run, Runnable::run);
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_JSON
                    .replace("\"files_write\":false", "\"files_write\":true")
                    .replace("\"displays\":2",
                            "\"capabilities\":{\"files_download\":true},\"displays\":2")));
            sessionCtrl.refresh(true);
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                    "{\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
                            + "\"attachment_token\":\"opaque\",\"generation\":2,"
                            + "\"role\":\"control\",\"scope\":\"apps\","
                            + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
            sessionCtrl.start();
            WorkHostState state = sessionCtrl.state();
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                            + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
            state.refreshShares();
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                            + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                            + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
            state.openShare(state.shares().get(0));

            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_FILES);
                // 1. Download via SAF across real onFocusLost() + onPause() + onResume() + onFocusGained().
                click(views.filesPage(), "Download");
                WorkFilePickerFragment picker = WorkFilePickerFragment.find(activity);
                assertNotNull(picker);
                sessionCtrl.onFocusLost();
                sessionCtrl.onPause();
                actCtrl.pause();
                android.content.Intent dlIntent = new android.content.Intent();
                dlIntent.setData(android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:report.txt"));
                transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                        "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                                + "\"entry\":{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                                + "\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
                picker.onActivityResult(8402, android.app.Activity.RESULT_OK, dlIntent);
                actCtrl.resume();
                sessionCtrl.onResume();
                sessionCtrl.onFocusGained();
                assertEquals(1, workBridge.fileBegins.size());

                // Retire transfer #1, then test clipboard-file download across real pause + focus loss!
                workBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                        1L, "report.txt", "download", "cancelled", 0, 3, null));
                workBridge.incomingClipboardFileOffers.add(new WorkSessionBridge.ClipboardFileOffer(
                        9L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                                3L, 88L, 1L, 12L, sha, "clip.pdf"))));
                sessionCtrl.pollLive();
                views.render();
                click(views.filesPage(), "Accept");
                latestDialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
                idle();
                sessionCtrl.onFocusLost();
                sessionCtrl.onPause();
                actCtrl.pause();
                android.content.Intent clipIntent = new android.content.Intent();
                clipIntent.setData(android.net.Uri.parse(
                        "content://com.android.externalstorage.documents/document/primary:clip.pdf"));
                picker.onActivityResult(8404, android.app.Activity.RESULT_OK, clipIntent);
                actCtrl.resume();
                sessionCtrl.onResume();
                sessionCtrl.onFocusGained();
                workBridge.clipboardFilesReadLive = true;
                workBridge.clipboardFilesWriteLive = true;
                sessionCtrl.pollLive();
                assertEquals(1, workBridge.clipboardFileBegins.size());
                assertTrue(workBridge.clipboardFileBegins.get(0).contains("|download|3|88|1|88|12|"));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    @Config(qualifiers = "de")
    public void germanLocaleRendersLocalizedTabsFilesFinishingStateAndLifecycleDialogs() {
        WorkHostState state = connectedState();
        state.applyAppsJson(Json.parseObject(APPS_JSON));
        state.applyDisplaysJson(Json.parseObject(DISPLAYS_JSON));
        state.applyFileEvent(new WorkSessionBridge.FileEvent(
                42L, "bericht.pdf", "download", "finishing", 2048, 2048, null));
        try (ActivityController<TestScreen> actCtrl = Robolectric.buildActivity(TestScreen.class).setup()) {
            TestScreen activity = actCtrl.get();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                // Verify German tab labels.
                List<String> tabTexts = texts(views);
                assertTrue(tabTexts.contains("Übersicht"));
                assertTrue(tabTexts.contains("Anwendungen"));
                assertTrue(tabTexts.contains("Bildschirme"));
                assertTrue(tabTexts.contains("Geräte"));
                assertTrue(tabTexts.contains("Dateien"));
                assertTrue(tabTexts.contains("Leistung"));

                // Verify Files page heading and localized "finishing" transfer state.
                views.selectTab(WorkSubViews.TAB_FILES);
                List<String> filesTexts = texts(views.filesPage());
                // The tab names the page; its parts have headings of their own.
                for (String heading : new String[] {"Freigegebene Ordner", "Dateiangebote", "Eingebundene Laufwerke", "Übertragungen"}) {
                    assertTrue(heading + " must be localized in German: " + filesTexts, filesTexts.contains(heading));
                }
                assertTrue("Finishing transfer state must render German label",
                        filesTexts.stream().anyMatch(t -> t.contains("Wird abgeschlossen")));

                // Verify Apps page renders localized app states (running, closed, preparing)
                // and Displays page renders localized orientations (landscape, portrait).
                views.selectTab(WorkSubViews.TAB_APPLICATIONS);
                List<String> appsTexts = texts(views.appsPage());
                assertTrue("App state must render localized German label (Läuft)",
                        appsTexts.stream().anyMatch(t -> t.contains("Läuft")));
                assertTrue("App state must render localized German label (Geschlossen)",
                        appsTexts.stream().anyMatch(t -> t.contains("Geschlossen")));
                assertTrue("App state must render localized German label (Wird vorbereitet)",
                        appsTexts.stream().anyMatch(t -> t.contains("Wird vorbereitet")));
                views.selectTab(WorkSubViews.TAB_DISPLAYS);
                List<String> displayTexts = texts(views.displaysPage());
                assertTrue("Display orientation must render localized German label (Querformat)",
                        displayTexts.stream().anyMatch(t -> t.contains("Querformat")));
                assertTrue("Display orientation must render localized German label (Hochformat)",
                        displayTexts.stream().anyMatch(t -> t.contains("Hochformat")));

                // Verify WorkWindowSwitcher also reuses localized German app states (not raw protocol values).
                WorkWindowSwitcher switcher = new WorkWindowSwitcher(activity, state);
                List<String> switcherTexts = texts(switcher);
                assertTrue("Window switcher must render localized German app state",
                        switcherTexts.stream().anyMatch(t -> t.contains("Läuft")));
                assertFalse("Window switcher must never leak raw protocol app state",
                        switcherTexts.stream().anyMatch(t -> t.contains("running") || t.contains("closed")));

                // Verify lifecycle confirmation dialogs render German labels.
                AlertDialog endDialog = WorkLifecycleDialogs.confirmEnd(activity, () -> { });
                assertEquals("Abbrechen",
                        endDialog.getButton(DialogInterface.BUTTON_NEGATIVE).getText().toString());
                endDialog.dismiss();

                AlertDialog acceptDialog = WorkLifecycleDialogs.confirmFileTransfer(
                        activity, "bericht.pdf", false, () -> { });
                assertEquals("Abbrechen",
                        acceptDialog.getButton(DialogInterface.BUTTON_NEGATIVE).getText().toString());
                acceptDialog.dismiss();
            } finally {
                views.dispose();
            }
        }
    }

    private static TextView findTextStartingWith(View root, String prefix) {
        if (root instanceof TextView) {
            CharSequence text = ((TextView) root).getText();
            if (text != null && text.toString().startsWith(prefix)) return (TextView) root;
        }
        if (root instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) root;
            for (int i = 0; i < group.getChildCount(); i++) {
                TextView found = findTextStartingWith(group.getChildAt(i), prefix);
                if (found != null) return found;
            }
        }
        return null;
    }

    @Test
    public void overviewHidesDuplicateWatchButtonWhenPrimaryIsWatchDetachedOrEnded() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = new WorkHostState(client(), Runnable::run, Runnable::run);
            WorkOverviewView overview = new WorkOverviewView(activity, state);

            // No status yet -> primary is Start, watch is GONE.
            assertEquals("Start", overview.primaryButton().getText().toString());
            assertEquals(View.GONE, overview.watchButton().getVisibility());

            // Active, detached, control granted -> primary is Continue here, watch is VISIBLE.
            state.applyStatusJson(Json.parseObject(STATUS_JSON));
            overview.render();
            assertEquals("Continue here", overview.primaryButton().getText().toString());
            assertEquals(View.VISIBLE, overview.watchButton().getVisibility());
            assertTrue(overview.watchButton().isEnabled());

            // Active, detached, no control grant -> primary is Watch, watchButton is GONE.
            state.applyStatusJson(Json.parseObject(
                    STATUS_JSON.replace("\"control\":true", "\"control\":false")));
            overview.render();
            assertEquals("Watch", overview.primaryButton().getText().toString());
            assertEquals(View.GONE, overview.watchButton().getVisibility());

            // Detached -> primary is Resume, watchButton is GONE.
            state.applyStatusJson(Json.parseObject(
                    STATUS_JSON.replace("\"phase\":\"active\"", "\"phase\":\"detached\"")));
            overview.render();
            assertEquals("Resume", overview.primaryButton().getText().toString());
            assertEquals(View.GONE, overview.watchButton().getVisibility());

            // Ended -> primary is Start, watchButton is GONE.
            state.applyStatusJson(Json.parseObject(
                    STATUS_JSON.replace("\"phase\":\"active\"", "\"phase\":\"ended\"")));
            overview.render();
            assertEquals("Start", overview.primaryButton().getText().toString());
            assertEquals(View.GONE, overview.watchButton().getVisibility());
        }
    }

    @Test
    public void microphoneSwitchWaitsForRecordAudioPermissionCallback() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            shadowOf(activity.getApplication()).denyPermissions(Manifest.permission.RECORD_AUDIO);
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"displays\":2",
                    "\"capabilities\":{\"microphone\":true},\"displays\":2")));
            state.setPeripheralClassEnabled("microphone", false);
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                views.selectTab(WorkSubViews.TAB_DEVICES);
                MaterialSwitch mic = views.peripheralSwitch("microphone");
                assertTrue(mic.isEnabled());
                assertFalse(mic.isChecked());

                mic.performClick();
                idle();
                assertFalse("Must not enable microphone before RECORD_AUDIO is granted",
                        state.isPeripheralClassEnabled("microphone"));
                assertFalse("Toggle stays OFF while awaiting permission", mic.isChecked());

                // Denial keeps toggle OFF and shows denial hint.
                assertTrue(views.onRequestPermissionsResult(
                        WorkSubViews.REQUEST_MICROPHONE_PERMISSION,
                        new String[]{Manifest.permission.RECORD_AUDIO},
                        new int[]{PackageManager.PERMISSION_DENIED}));
                assertFalse(state.isPeripheralClassEnabled("microphone"));
                assertFalse(views.peripheralSwitch("microphone").isChecked());
                assertTrue(texts(views.devicesPage()).contains(
                        activity.getString(R.string.mic_permission_denied)));

                // Unrelated request code is ignored.
                assertFalse(views.onRequestPermissionsResult(
                        99,
                        new String[]{Manifest.permission.RECORD_AUDIO},
                        new int[]{PackageManager.PERMISSION_GRANTED}));
                assertFalse(state.isPeripheralClassEnabled("microphone"));

                // A stale permission result must not enable anything. Ask again for this attachment.
                assertTrue(views.onRequestPermissionsResult(
                        WorkSubViews.REQUEST_MICROPHONE_PERMISSION,
                        new String[]{Manifest.permission.RECORD_AUDIO},
                        new int[]{PackageManager.PERMISSION_GRANTED}));
                assertFalse(state.isPeripheralClassEnabled("microphone"));
                mic.performClick();
                idle();
                shadowOf(activity.getApplication()).grantPermissions(Manifest.permission.RECORD_AUDIO);
                assertTrue(views.onRequestPermissionsResult(
                        WorkSubViews.REQUEST_MICROPHONE_PERMISSION,
                        new String[]{Manifest.permission.RECORD_AUDIO},
                        new int[]{PackageManager.PERMISSION_GRANTED}));
                assertTrue(state.isPeripheralClassEnabled("microphone"));
                assertTrue(views.peripheralSwitch("microphone").isChecked());
                assertTrue(texts(views.devicesPage()).contains(
                        activity.getString(R.string.ws_microphone_ready)));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void microphoneHintRechecksPermissionOnWindowFocusAndUnwrapsContextWrapper() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            shadowOf(activity.getApplication()).denyPermissions(Manifest.permission.RECORD_AUDIO);
            WorkHostState state = connectedState();
            state.applyStatusJson(Json.parseObject(STATUS_JSON.replace("\"displays\":2",
                    "\"capabilities\":{\"microphone\":true},\"displays\":2")));
            state.setPeripheralClassEnabled("microphone", false);
            android.content.ContextWrapper wrapped = new android.content.ContextWrapper(activity);
            WorkSubViews views = new WorkSubViews(wrapped, state);
            try {
                views.selectTab(WorkSubViews.TAB_DEVICES);
                MaterialSwitch mic = views.peripheralSwitch("microphone");
                mic.performClick();
                idle();
                assertFalse(state.isPeripheralClassEnabled("microphone"));
                assertFalse(views.peripheralSwitch("microphone").isChecked());

                // Simulate user granting RECORD_AUDIO in Android App Settings and returning.
                shadowOf(activity.getApplication()).grantPermissions(Manifest.permission.RECORD_AUDIO);
                views.onWindowFocusChanged(true);
                assertTrue(texts(views.devicesPage()).contains(
                        activity.getString(R.string.ws_microphone_ready)));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void transferActionsRowWrapsAndBrowserInviteShowsBusyTextWhenPending() {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            List<Runnable> bgQueue = new ArrayList<>();
            List<Runnable> mainQueue = new ArrayList<>();
            WorkHostState state = new WorkHostState(client(), bgQueue::add, mainQueue::add);
            state.applyStatusJson(Json.parseObject(STATUS_JSON));
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            state.start();
            while (!bgQueue.isEmpty()) bgQueue.remove(0).run();
            while (!mainQueue.isEmpty()) mainQueue.remove(0).run();
            state.setTransfers(Collections.singletonList(
                    new WorkHostState.FileTransfer("t1", "draft.txt", "outgoing", 10, 100, "resumable", true)));
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_FILES);
                MaterialButton cancel = button(views.filesPage(), "Cancel");
                assertTrue("Transfer action buttons must use WrapRow",
                        cancel.getParent() instanceof WrapRow);

                views.selectTab(WorkSubViews.TAB_OVERVIEW);
                View overview = views.overviewView();
                click(overview, "Invite browser");
                click(overview, "Create code");
                assertTrue(state.browserRequestPending());
                assertTrue("Browser invite must show busy text while pending",
                        texts(overview).contains(activity.getString(R.string.pcview_menu_header_unknown)));
            } finally {
                views.dispose();
            }
        }
    }

    /** Ending a program takes its row away: the second press of an impatient OK must not end the next one. */
    @Test
    public void afterEndProcessTheFocusIsNeverOnAnotherProgramsEndProcess() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            WorkHostState state = connectedState();
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                views.selectTab(WorkSubViews.TAB_APPLICATIONS);
                state.applyManageJson(Json.parseObject(MANAGE_JSON));
                com.limelight.ui.TvScreensPreviewTest.leaveTouchMode(activity);
                idle();
                MaterialButton first = button(views.taskManagerList(), "End process");
                assertTrue(first.requestFocus());

                // The list comes again with the same programs in another order: the focus goes with its program.
                String one = "{\"pid\":4298,\"created_unix_ms\":1792303200100,\"kind\":\"app\"}";
                String two = "{\"pid\":1884,\"created_unix_ms\":1792303190000,\"kind\":\"worker\"}";
                assertTrue(MANAGE_JSON.contains(one + "," + two));
                state.applyManageJson(Json.parseObject(MANAGE_JSON.replace(one + "," + two, two + "," + one).replace("\"revision\":6", "\"revision\":7")));
                idle();
                View focused = views.taskManagerList().findFocus();
                assertNotNull(focused);
                assertTrue(focused.getContentDescription().toString(), focused.getContentDescription().toString().contains("4298"));

                // Its program is gone.
                state.applyManageJson(Json.parseObject(MANAGE_JSON.replace(one + ",", "").replace("\"revision\":6", "\"revision\":8")));
                idle();
                assertNotNull(findButton(views.taskManagerList(), "End process"));
                assertNull("not on the next program", views.taskManagerList().findFocus());
                assertEquals("on Refresh, above the list", activity.getString(R.string.ws_task_manager_refresh),
                        ((TextView) views.findFocus()).getText().toString());
            } finally {
                views.dispose();
            }
        }
    }
}
