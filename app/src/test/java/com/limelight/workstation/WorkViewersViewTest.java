/** JVM tests for paired viewer invitations and exact removal in the Work overview. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.appcompat.app.AppCompatActivity;
import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nativeapi.NativeApiTransport;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.Json;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Deque;
import java.util.List;
import java.util.function.Function;

/** Exercises the real overview views plus the guarded WorkHostState viewer state machine. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkViewersViewTest {
    public static final class TestScreen extends AppCompatActivity {
        @Override
        protected void onCreate(Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
            setContentView(new android.widget.FrameLayout(this));
        }
    }

    private static final String STATUS_JSON = "{"
            + "\"revision\":7,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
            + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1},"
            + "\"viewers\":[],\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,"
            + "\"terminal\":true,\"clipboard_read\":true,\"clipboard_write\":true,"
            + "\"files_read\":true,\"files_write\":true,\"notifications\":true,"
            + "\"approval_required\":false,\"peripherals\":[]},"
            + "\"displays\":1,\"apps\":1,\"peripherals_attached\":0}";

    private static final String TICKET_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
            + "\"attachment_token\":\"attach-a\",\"generation\":2,\"role\":\"control\","
            + "\"scope\":\"apps\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final String VIEWER_TICKET_JSON = TICKET_JSON.replace(
            "\"role\":\"control\"", "\"role\":\"viewer\"");

    private static final String HANDOFF_RELEASED_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":2,\"ticket\":{"
            + "\"attachment_token\":\"attach-a\",\"generation\":2,\"role\":\"control\","
            + "\"scope\":\"released\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final String ONE_VIEWER_JSON = "["
            + "{\"visit\":9,\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":1}]";

    private static final String ONE_INVITEE_JSON = "["
            + "{\"device\":\"opaque-tablet-key-123\",\"name\":\"My tablet\",\"invited\":false}]";

    private static final String ONE_INVITEE_INVITED_JSON = "["
            + "{\"device\":\"opaque-tablet-key-123\",\"name\":\"My tablet\",\"invited\":true}]";

    private static final String DUPLICATE_VIEWERS_JSON = "["
            + "{\"visit\":9,\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":1},"
            + "{\"visit\":12,\"role\":\"viewer\",\"device\":\"Tablet\",\"since_unix_ms\":2}]";

    private static final String DUPLICATE_INVITEES_JSON = "["
            + "{\"device\":\"key-alpha\",\"name\":\"My tablet\",\"invited\":false},"
            + "{\"device\":\"key-beta\",\"name\":\"My tablet\",\"invited\":false}]";

    private static final String DUPLICATE_INVITEES_ONE_INVITED_JSON = "["
            + "{\"device\":\"key-alpha\",\"name\":\"My tablet\",\"invited\":false},"
            + "{\"device\":\"key-beta\",\"name\":\"My tablet\",\"invited\":true}]";

    private static final class ScriptedTransport implements NativeApiTransport {
        final List<String> calls = new ArrayList<>();
        final List<Json.Obj> requests = new ArrayList<>();
        final Deque<String> sessionReplies = new ArrayDeque<>();
        Function<Json.Obj, String> viewersHandler = body -> {
            throw new IllegalStateException("unexpected workstation.viewers request");
        };

        @Override
        public String request(HostEndpoint host, String op, String argument)
                throws NativeApiException {
            calls.add(host.hostUuid + "|" + op);
            Json.Obj body = argument == null || argument.isEmpty()
                    ? Json.obj() : Json.parseObjectWithUnsignedLongs(argument);
            requests.add(body);
            if ("workstation.session".equals(op)) {
                String reply = sessionReplies.pollFirst();
                if (reply == null) {
                    throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE,
                            "no scripted session reply");
                }
                return NativeApiFixtures.ok(reply);
            }
            if ("workstation.viewers".equals(op)) {
                return NativeApiFixtures.ok(viewersHandler.apply(body));
            }
            throw new NativeApiException(NativeApiException.Kind.UNAVAILABLE, op);
        }

        Json.Obj lastOperation() {
            return requests.get(requests.size() - 1).getObject("operation");
        }

        String lastRequestAction() {
            return requests.get(requests.size() - 1).getObject("action")
                    .getString("action");
        }
    }

    private static NativeApiClient client(ScriptedTransport transport) {
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        HostEndpoint endpoint = HostEndpoint.of(host, "unique", NativeApiFixtures.crypto());
        return new NativeApiClient(transport, endpoint);
    }

    private static WorkHostState connectedState(ScriptedTransport transport, String status,
                                                String ticket) {
        WorkHostState state = new WorkHostState(client(transport), Runnable::run, Runnable::run);
        transport.sessionReplies.add(ticket);
        state.applyStatusJson(Json.parseObject(status));
        state.start();
        transport.calls.clear();
        transport.requests.clear();
        return state;
    }

    private static String requestId(Json.Obj request) {
        return Long.toUnsignedString(request.getUnsignedLong("request_id"));
    }

    private static String generation(Json.Obj request) {
        return Long.toUnsignedString(request.getUnsignedLong("generation"));
    }

    private static String viewersResponse(Json.Obj request, long revision, String viewers,
                                          String invitees) {
        return viewersResponseWith(request, requestId(request), generation(request), revision,
                viewers, invitees);
    }

    private static String viewersResponseWith(Json.Obj request, String requestId,
                                              String generation, long revision, String viewers,
                                              String invitees) {
        StringBuilder out = new StringBuilder()
                .append("{\"revision\":").append(revision)
                .append(",\"generation\":").append(generation)
                .append(",\"request_id\":").append(requestId)
                .append(",\"viewers\":").append(viewers);
        if (invitees != null) out.append(",\"invitees\":").append(invitees);
        return out.append('}').toString();
    }

    private static void collectText(View view, List<String> out) {
        if (view instanceof TextView) {
            CharSequence text = ((TextView) view).getText();
            if (text != null) out.add(text.toString());
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                collectText(group.getChildAt(i), out);
            }
        }
    }

    private static List<String> texts(View root) {
        List<String> out = new ArrayList<>();
        collectText(root, out);
        return out;
    }

    private static void collectDescriptions(View view, List<String> out) {
        CharSequence description = view.getContentDescription();
        if (description != null) out.add(description.toString());
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                collectDescriptions(group.getChildAt(i), out);
            }
        }
    }

    private static String allTextAndDescriptions(View root) {
        List<String> out = new ArrayList<>();
        collectText(root, out);
        collectDescriptions(root, out);
        return String.join("\n", out);
    }

    private static List<MaterialButton> buttons(View root, String label) {
        List<MaterialButton> out = new ArrayList<>();
        collectButtons(root, label, out);
        return out;
    }

    private static void collectButtons(View view, String label, List<MaterialButton> out) {
        if (view instanceof MaterialButton && view.getVisibility() != View.GONE
                && label.contentEquals(((MaterialButton) view).getText())) {
            out.add((MaterialButton) view);
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                collectButtons(group.getChildAt(i), label, out);
            }
        }
    }

    private static MaterialButton button(View root, String label) {
        List<MaterialButton> found = buttons(root, label);
        assertFalse("Missing button: " + label, found.isEmpty());
        return found.get(0);
    }

    private static void click(MaterialButton button) {
        assertTrue("Button disabled: " + button.getText(), button.isEnabled());
        button.performClick();
    }

    @Test
    public void renderIsSilentAndInvitePassesTheExactKeyOnlyOnPress() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            ScriptedTransport transport = new ScriptedTransport();
            WorkHostState state = connectedState(transport, STATUS_JSON, TICKET_JSON);
            final String[] invitees = {ONE_INVITEE_JSON};
            transport.viewersHandler = body -> {
                Json.Obj operation = body.getObject("operation");
                if ("invite".equals(operation.getString("op"))) {
                    invitees[0] = ONE_INVITEE_INVITED_JSON;
                    return viewersResponse(body, 9, ONE_VIEWER_JSON, invitees[0]);
                }
                return viewersResponse(body, 8, ONE_VIEWER_JSON, invitees[0]);
            };
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                WorkOverviewView overview = views.overviewView();
                for (int i = 0; i < 4; i++) {
                    views.render();
                    overview.render();
                }
                assertTrue("Render must not contact the host", transport.calls.isEmpty());
                assertFalse(texts(overview).contains("Invite"));

                MaterialButton toggle = button(overview, "Invite viewers");
                assertEquals("Collapsed", String.valueOf(ViewCompat.getStateDescription(toggle)));
                click(toggle);
                assertEquals("Expanded", String.valueOf(ViewCompat.getStateDescription(toggle)));
                assertEquals(Arrays.asList("pc|workstation.viewers"), transport.calls);
                assertTrue(allTextAndDescriptions(overview)
                        .contains("choose Watch within one minute"));
                assertFalse(allTextAndDescriptions(overview)
                        .contains("opaque-tablet-key-123"));

                assertEquals("list", transport.lastOperation().getString("op"));
                assertTrue(texts(overview).contains("My tablet"));
                MaterialButton invite = button(overview, "Invite");
                assertTrue(invite.isEnabled());
                String shown = allTextAndDescriptions(overview);
                assertFalse(shown.contains("opaque-tablet-key-123"));
                assertFalse(state.toString().contains("opaque-tablet-key-123"));
                assertFalse(state.invitees().get(0).toString()
                        .contains("opaque-tablet-key-123"));

                // Still no invite request until the explicit Invite press.
                click(invite);
                assertEquals(2, transport.calls.size());
                Json.Obj operation = transport.lastOperation();
                assertEquals("invite", operation.getString("op"));
                assertEquals("opaque-tablet-key-123", operation.getString("device"));
                MaterialButton invited = button(overview, "Invited");
                assertFalse(invited.isEnabled());
                assertEquals("My tablet is invited; waiting for Watch",
                        invited.getContentDescription().toString());
                assertFalse(allTextAndDescriptions(overview)
                        .contains("opaque-tablet-key-123"));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void duplicatedNamesKeepDistinctKeysAndRemovalUsesTheExactVisit() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            ScriptedTransport transport = new ScriptedTransport();
            WorkHostState state = connectedState(transport, STATUS_JSON, TICKET_JSON);
            final String[] viewers = {DUPLICATE_VIEWERS_JSON};
            final String[] invitees = {DUPLICATE_INVITEES_JSON};
            transport.viewersHandler = body -> {
                Json.Obj operation = body.getObject("operation");
                String op = operation.getString("op");
                if ("invite".equals(op)) {
                    if ("key-beta".equals(operation.getString("device"))) {
                        invitees[0] = DUPLICATE_INVITEES_ONE_INVITED_JSON;
                    }
                    return viewersResponse(body, 9, viewers[0], invitees[0]);
                }
                if ("remove".equals(op)) {
                    if (operation.getUnsignedLong("viewer") == 12L) {
                        viewers[0] = ONE_VIEWER_JSON;
                    }
                    return viewersResponse(body, 10, viewers[0], invitees[0]);
                }
                return viewersResponse(body, 8, viewers[0], invitees[0]);
            };
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                click(button(overview, "Invite viewers"));

                assertEquals(2, texts(overview).stream()
                        .filter("My tablet"::equals).count());
                List<MaterialButton> invites = buttons(overview, "Invite");
                assertEquals(2, invites.size());
                String shown = allTextAndDescriptions(overview);
                assertFalse(shown.contains("key-alpha"));
                assertFalse(shown.contains("key-beta"));
                // The length of a browser's visit is a setting there; a viewer's number is not.
                assertFalse(shown, shown.replace("Length of visit", "").contains("visit"));

                click(invites.get(1));
                Json.Obj invite = transport.lastOperation();
                assertEquals("invite", invite.getString("op"));
                assertEquals("key-beta", invite.getString("device"));
                invites = buttons(overview, "Invite");
                assertEquals(1, invites.size());
                assertEquals("Invited", buttons(overview, "Invited").get(0).getText().toString());

                List<MaterialButton> removes = buttons(overview, "Remove");
                assertEquals(2, removes.size());
                click(removes.get(1));
                Json.Obj remove = transport.lastOperation();
                assertEquals("remove", remove.getString("op"));
                assertEquals(12L, remove.getUnsignedLong("viewer"));
                assertEquals(1, state.viewers().size());
                assertEquals(9L, state.viewers().get(0).visit);
                assertEquals(1, buttons(overview, "Remove").size());
                assertFalse(allTextAndDescriptions(overview).contains("key-alpha"));
                assertFalse(allTextAndDescriptions(overview).contains("key-beta"));
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void viewerWithControlGrantCannotSeeOrUseInvitationOrRemoval() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            ScriptedTransport transport = new ScriptedTransport();
            WorkHostState state = connectedState(transport, STATUS_JSON, VIEWER_TICKET_JSON);
            transport.viewersHandler = body ->
                    viewersResponse(body, 8, ONE_VIEWER_JSON, ONE_INVITEE_JSON);
            state.refreshViewers();
            assertTrue(state.grants().control);
            assertFalse(state.hasLiveControlAttachment());
            assertFalse(state.canManageViewers());
            assertTrue("Eligibility must be empty for a viewer visit",
                    state.invitees().isEmpty());
            assertFalse(state.hasInviteeSnapshot());
            int calls = transport.calls.size();

            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                assertFalse(views.overviewView().viewerManagement().isShown());
                assertFalse(texts(overview).contains("Invite viewers"));
                assertFalse(allTextAndDescriptions(overview).contains("My tablet"));
                assertTrue(buttons(overview, "Invite").isEmpty());
                assertTrue(buttons(overview, "Remove").isEmpty());

                state.inviteViewer("opaque-tablet-key-123");
                state.removeViewer(9L);
                assertEquals("Viewer visit must not contact the host", calls,
                        transport.calls.size());
                assertNotNull(state.lastError());
                assertEquals("Only the device in control can manage viewers.", state.lastError());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void olderHostWithOmittedInviteesDoesNotInventEligibility() throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            ScriptedTransport transport = new ScriptedTransport();
            WorkHostState state = connectedState(transport, STATUS_JSON, TICKET_JSON);
            transport.viewersHandler = body ->
                    viewersResponse(body, 8, ONE_VIEWER_JSON, null);
            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                click(button(overview, "Invite viewers"));
                assertTrue(state.hasViewerListLoaded());
                click(button(overview, "Refresh devices"));
                assertTrue(state.invitees().isEmpty());
                assertFalse(state.hasInviteeSnapshot());
                assertTrue(state.hasViewerListLoaded());
                assertTrue(allTextAndDescriptions(overview)
                        .contains("Update Rubylight on the PC to invite paired devices."));
                assertTrue(buttons(overview, "Invite").isEmpty());
                assertFalse(allTextAndDescriptions(overview).contains("My tablet"));

                int calls = transport.calls.size();
                state.inviteViewer("invented-key");
                assertEquals(calls, transport.calls.size());
                assertNotNull(state.lastError());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void handoffWhileInviteIsInFlightDropsTheLateReplyAndClearsEligibility()
            throws Exception {
        try (ActivityController<TestScreen> controller =
                     Robolectric.buildActivity(TestScreen.class).setup().visible()) {
            TestScreen activity = controller.get();
            ScriptedTransport transport = new ScriptedTransport();
            List<Runnable> mainQueue = new ArrayList<>();
            WorkHostState state = new WorkHostState(client(transport), Runnable::run,
                    mainQueue::add);
            transport.sessionReplies.add(TICKET_JSON);
            transport.sessionReplies.add(HANDOFF_RELEASED_JSON);
            transport.viewersHandler = body -> {
                Json.Obj operation = body.getObject("operation");
                if ("invite".equals(operation.getString("op"))) {
                    return viewersResponse(body, 9, ONE_VIEWER_JSON,
                            ONE_INVITEE_INVITED_JSON);
                }
                return viewersResponse(body, 8, ONE_VIEWER_JSON, ONE_INVITEE_JSON);
            };
            state.applyStatusJson(Json.parseObject(STATUS_JSON));
            state.start();
            mainQueue.remove(0).run();
            assertTrue(state.hasLiveControlAttachment());
            state.refreshViewers();
            mainQueue.remove(0).run();
            assertEquals(1, state.invitees().size());
            transport.calls.clear();
            transport.requests.clear();

            WorkSubViews views = new WorkSubViews(activity, state);
            try {
                activity.setContentView(views);
                View overview = views.overviewView();
                click(button(overview, "Invite viewers"));
                click(button(overview, "Invite"));
                assertEquals(1, transport.calls.size());
                assertEquals("invite", transport.lastOperation().getString("op"));
                assertTrue(state.viewerRequestPending());
                assertTrue("Pending viewer request must show loading feedback",
                        texts(overview).contains(activity.getString(R.string.folders_loading)));
                assertEquals(1, mainQueue.size());

                state.handoff();
                assertEquals(2, transport.calls.size());
                assertEquals("handoff", transport.lastRequestAction());
                assertEquals(2, mainQueue.size());
                // Deliver the handoff acknowledgement first, then the stale invite reply.
                mainQueue.remove(mainQueue.size() - 1).run();
                assertFalse(state.hasAttachment());
                assertFalse(state.hasLiveControlAttachment());
                assertFalse(state.viewerRequestPending());
                assertTrue(state.invitees().isEmpty());
                assertEquals("Control handed off.", state.lastMessage());
                while (!mainQueue.isEmpty()) mainQueue.remove(0).run();
                assertFalse(state.hasAttachment());
                assertTrue("Late invite reply must not restore eligibility",
                        state.invitees().isEmpty());
                assertNull(state.currentAttachmentIdentity());
                assertEquals("Control handed off.", state.lastMessage());
                assertEquals(View.GONE, views.overviewView().viewerManagement()
                        .getVisibility());
                assertTrue(buttons(overview, "Invite").isEmpty());
            } finally {
                views.dispose();
            }
        }
    }

    @Test
    public void staleRepliesWrongRequestGenerationRevisionAndRoleLossAreIgnored()
            throws Exception {
        ScriptedTransport transport = new ScriptedTransport();
        String laterStatus = STATUS_JSON.replace("\"revision\":7", "\"revision\":10");
        WorkHostState state = connectedState(transport, laterStatus, TICKET_JSON);
        final String[] mode = {"request_id"};
        transport.viewersHandler = body -> {
            if ("missing".equals(mode[0])) {
                return viewersResponseWith(body, "null", generation(body), 10,
                        ONE_VIEWER_JSON, ONE_INVITEE_JSON);
            }
            if ("request_id".equals(mode[0])) {
                return viewersResponseWith(body,
                        Long.toUnsignedString(body.getUnsignedLong("request_id") + 1),
                        generation(body), 10, ONE_VIEWER_JSON, ONE_INVITEE_JSON);
            }
            if ("generation".equals(mode[0])) {
                return viewersResponseWith(body, requestId(body), "3", 10,
                        ONE_VIEWER_JSON, ONE_INVITEE_JSON);
            }
            if ("revision".equals(mode[0])) {
                return viewersResponse(body, 9, ONE_VIEWER_JSON, ONE_INVITEE_JSON);
            }
            if ("invite_stale".equals(mode[0])) {
                Json.Obj operation = body.getObject("operation");
                if ("invite".equals(operation.getString("op"))) {
                    return viewersResponseWith(body, "999", generation(body), 11,
                            ONE_VIEWER_JSON, ONE_INVITEE_INVITED_JSON);
                }
            }
            return viewersResponse(body, 10, ONE_VIEWER_JSON, ONE_INVITEE_JSON);
        };

        state.refreshViewers();
        assertFalse(state.viewerRequestPending());
        assertTrue(state.invitees().isEmpty());
        mode[0] = "missing";
        state.refreshViewers();
        assertTrue(state.invitees().isEmpty());
        mode[0] = "generation";
        state.refreshViewers();
        assertTrue(state.invitees().isEmpty());
        mode[0] = "revision";
        state.refreshViewers();
        assertTrue("Older revision must not replace the cached list",
                state.invitees().isEmpty());

        mode[0] = "good";
        state.refreshViewers();
        assertEquals(1, state.invitees().size());
        assertEquals("opaque-tablet-key-123", state.invitees().get(0).device);

        mode[0] = "invite_stale";
        String beforeInviteMessage = state.lastMessage();
        state.inviteViewer(state.invitees().get(0));
        assertFalse(state.viewerRequestPending());
        assertFalse("Stale invite reply must not mark the device invited",
                state.invitees().get(0).invited);
        assertEquals(beforeInviteMessage, state.lastMessage());

        state.applyStatusJson(Json.parseObject(STATUS_JSON
                .replace("\"control\":true", "\"control\":false")));
        assertTrue("Role loss clears eligibility", state.invitees().isEmpty());
        assertFalse(state.hasInviteeSnapshot());
        assertFalse(state.canManageViewers());
        state.applyStatusJson(Json.parseObject(STATUS_JSON));
        assertTrue("Regaining control needs a fresh viewer list",
                state.invitees().isEmpty());
    }

    @Test
    public void detachDropsInFlightViewerSnapshotAndExternalInvitees() throws Exception {
        ScriptedTransport transport = new ScriptedTransport();
        List<Runnable> mainQueue = new ArrayList<>();
        WorkHostState state = new WorkHostState(client(transport), Runnable::run,
                mainQueue::add);
        transport.sessionReplies.add(TICKET_JSON);
        transport.viewersHandler = body ->
                viewersResponse(body, 8, ONE_VIEWER_JSON, ONE_INVITEE_JSON);
        state.applyStatusJson(Json.parseObject(STATUS_JSON));
        state.start();
        mainQueue.remove(0).run();
        state.refreshViewers();
        mainQueue.remove(0).run();
        assertEquals(1, state.invitees().size());

        state.refreshViewers();
        assertEquals(1, mainQueue.size());
        state.markTransportLost();
        assertFalse(state.hasAttachment());
        assertTrue(state.invitees().isEmpty());
        assertFalse(state.viewerRequestPending());
        while (!mainQueue.isEmpty()) mainQueue.remove(0).run();
        assertTrue("Late snapshot after detach must stay ignored", state.invitees().isEmpty());
        assertNull(state.currentAttachmentIdentity());

        state.applyViewersJson(Json.parseObject(viewersResponse(
                Json.obj().put("request_id", 1L).put("generation", 2L),
                8, ONE_VIEWER_JSON, ONE_INVITEE_JSON)));
        assertTrue("External viewer JSON cannot restore eligibility while detached",
                state.invitees().isEmpty());
    }
}
