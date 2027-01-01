/** Offline tests for the Work session controller lifecycle, tickets, refusals and input release. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.view.KeyEvent;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.R;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nativeapi.NativeApiTransport;
import com.limelight.nativeapi.NativeWorkstation;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.Json;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** Covers capability gating, read-only status, ticket attach, handoff detach and input release. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkSessionControllerTest {
    private static final String STATUS_ACTIVE = "{"
            + "\"revision\":7,\"generation\":2,\"phase\":\"active\",\"ready\":true,"
            + "\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1792303200000},"
            + "\"caller\":{\"role\":\"control\",\"wan\":false,\"control\":true,\"terminal\":true,"
            + "\"clipboard_read\":true,\"clipboard_write\":false,\"files_read\":true,\"files_write\":false,"
            + "\"notifications\":true,\"approval_required\":false,"
            + "\"peripherals\":[\"playback\"]},\"displays\":2,\"apps\":3}";

    private static final String TICKET_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
            + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,\"role\":\"control\","
            + "\"scope\":\"e3f9c2a1b6d548e0\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final String HANDOFF_RELEASED_JSON = "{"
            + "\"result\":\"ticket\",\"request_id\":2,\"ticket\":{"
            + "\"attachment_token\":\"retired-ticket\",\"generation\":2,\"role\":\"released\","
            + "\"scope\":\"e3f9c2a1b6d548e0\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";

    private static final String REFUSED_JSON = "{"
            + "\"result\":\"refused\",\"request_id\":3,\"reason\":\"confirm_required\","
            + "\"message\":\"Confirm that you want to end the workstation. Unsaved work may be lost.\"}";

    private final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
    private final WorkTestBridge bridge = new WorkTestBridge();
    private final RecordingHost host = new RecordingHost();
    private final byte[] certDer = new byte[]{1, 2, 3, 4};

    private NativeApiClient client() {
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        HostEndpoint endpoint = HostEndpoint.of(host, "unique", NativeApiFixtures.crypto());
        return new NativeApiClient(transport, endpoint);
    }

    private WorkSessionController controller() {
        return new WorkSessionController(client(), bridge, certDer, host,
                Runnable::run, Runnable::run);
    }

    private WorkSessionController controllerEchoingSwitchRequestIds(WorkTestBridge targetBridge) {
        return controllerEchoingSwitchRequestIds(targetBridge, Runnable::run);
    }

    private WorkSessionController controllerEchoingSwitchRequestIds(
            WorkTestBridge targetBridge, java.util.concurrent.Executor main) {
        ComputerDetails hostPc = NativeApiFixtures.nativeHost("pc", "PC", true);
        HostEndpoint endpoint = HostEndpoint.of(hostPc, "unique", NativeApiFixtures.crypto());
        NativeApiTransport echo = (ep, op, arg) -> {
            String reply = transport.request(ep, op, arg);
            if ("workstation.session".equals(op)) {
                Json.Obj req = Json.parseObject(arg);
                Json.Obj action = req.optObject("action");
                if (action != null && "switch_presentation".equals(action.getString("action"))) {
                    Json.Obj envelope = Json.parseObject(reply);
                    Json.Obj ok = envelope.optObject("ok");
                    if (ok != null && "ticket".equals(ok.getString("result"))) {
                        ok.put("request_id", req.getUnsignedLong("request_id"));
                        return envelope.toString();
                    }
                }
            }
            return reply;
        };
        return new WorkSessionController(new NativeApiClient(echo, endpoint), targetBridge,
                certDer, host, Runnable::run, main);
    }

    private Json.Obj body(int index) {
        return Json.parseObject(transport.arguments.get(index));
    }

    private void attachSession(WorkSessionController controller) {
        attachSession(controller, STATUS_ACTIVE);
    }

    private void attachSession(WorkSessionController controller, String status) {
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        controller.refresh(true);
        assertTrue(controller.isProjected());
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertEquals(1, bridge.attachCount);
        assertEquals("opaque-attachment", controller.attachedTicketToken());
    }

    @Test
    public void capabilityGateNeverBindsOrCallsWithoutWorkstationControl() {
        WorkSessionController controller = controller();
        controller.refresh(false);
        assertFalse(controller.isProjected());
        assertTrue(host.bound.isEmpty());
        assertTrue(transport.calls.isEmpty());
        assertTrue(bridge.calls.isEmpty());

        // An explicit intent while control is unavailable is refused locally and contacts nothing.
        controller.start();
        assertTrue(transport.calls.isEmpty());
        assertEquals(1, host.errors.size());
        assertEquals("start", host.errors.get(0)[0]);
        assertFalse(controller.state().hasAttachment());
    }

    @Test
    public void browserCopyFenceRequiresTheCurrentLiveAttachmentIdentity() {
        WorkSessionController controller = controller();
        attachSession(controller);
        WorkHostState.AttachmentIdentity live = controller.state().currentAttachmentIdentity();
        assertNotNull(live);
        WorkHostState.AttachmentIdentity stale = new WorkHostState.AttachmentIdentity(
                live.instanceId + 1, live.epoch, live.generation, live.policyRevision,
                live.role, live.scope);
        controller.noteLocalBrowserCodeCopied(stale);
        assertEquals("Stale attachment identity must not fence the live session",
                0, bridge.noteLocalClipboardChangeCalls);
        controller.noteLocalBrowserCodeCopied(live);
        assertEquals(1, bridge.noteLocalClipboardChangeCalls);
    }

    @Test
    public void restoreAndRefreshOnlyReadsStatusAndNeverStartsASession() {
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        WorkSessionController controller = controller();
        controller.refresh(true);
        assertEquals(Arrays.asList("pc|workstation.status"), transport.calls);
        assertEquals("", transport.arguments.get(0));
        assertTrue(controller.isProjected());
        assertEquals(1, host.bound.size());
        assertEquals(controller.state(), host.bound.get(0));
        assertTrue(controller.state().isActive());
        assertTrue(controller.state().grants().terminal);
        assertFalse(controller.state().hasAttachment());
        assertEquals(0, bridge.attachCount);
        assertTrue(bridge.calls.isEmpty());

        controller.refresh(true);
        assertEquals(2, transport.calls.size());
        assertEquals("pc|workstation.status", transport.calls.get(1));
        assertFalse("Refreshing must never start or watch a session",
                transport.calls.contains("pc|workstation.session"));
        assertEquals(0, bridge.attachCount);
    }

    @Test
    public void ticketAttachesBridgeWithPinnedCertAndSurfaces() {
        WorkSessionController controller = controller();
        attachSession(controller);
        assertEquals(2, transport.calls.size());
        Json.Obj start = body(1);
        assertEquals("start", start.getObject("action").getString("action"));
        assertEquals(1, start.getUnsignedLong("request_id"));
        assertEquals("opaque-attachment", bridge.attachedTicket);
        assertTrue(Arrays.equals(certDer, bridge.attachedCert));
        assertTrue(bridge.connected);
        assertEquals(Collections.singletonList(WorkSessionBridge.PresentationMode.WINDOW),
                bridge.presentationModes);
        assertEquals("opaque-attachment", bridge.attachedTicket);
        assertFalse(controller.toString().contains("opaque-attachment"));
        assertFalse(controller.state().toString().contains("opaque-attachment"));

        bridge.surfaces = Arrays.asList(
                new WorkSessionBridge.Surface(1, WorkSessionBridge.SurfaceKind.DISPLAY,
                        WorkSessionBridge.Surface.NO_APP, 10, 1920, 1080, true),
                new WorkSessionBridge.Surface(2, WorkSessionBridge.SurfaceKind.APPLICATION,
                        303, WorkSessionBridge.Surface.NO_DISPLAY, 1280, 720, false));
        List<WorkSessionBridge.Surface> surfaces = controller.pollSurfaces();
        assertEquals(2, surfaces.size());
        assertTrue(surfaces.get(0).isDisplay());
        assertTrue(surfaces.get(1).isApplication());
        assertEquals(303, surfaces.get(1).appId);
        assertTrue(bridge.calls.contains("pollSurfaces"));

        controller.setPresentationMode(WorkSessionBridge.PresentationMode.EXTERNAL);
        assertEquals(WorkSessionBridge.PresentationMode.EXTERNAL,
                bridge.presentationModes.get(bridge.presentationModes.size() - 1));
    }

    @Test
    public void failedAttachIsReportedAndNeverRetriedInALoop() {
        bridge.attachResult = false;
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertEquals(1, bridge.attachCount);
        assertNull(controller.attachedTicketToken());
        assertFalse(bridge.connected);
        assertEquals(1, host.errors.size());
        assertEquals("attach", host.errors.get(0)[0]);
        assertTrue(bridge.releaseInputCount >= 1);

        // A later state refresh does not loop on the same failed ticket.
        controller.applyStatusJson(Json.parseObject(STATUS_ACTIVE));
        assertEquals(1, bridge.attachCount);
    }

    @Test
    public void restartAndEndUseMonotonicRequestIdsAndReportStructuredRefusals() {
        WorkSessionController controller = controller();
        attachSession(controller);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(REFUSED_JSON));
        controller.restart(false);
        assertEquals(3, transport.calls.size());
        Json.Obj restart = body(2);
        assertEquals("restart", restart.getObject("action").getString("action"));
        assertEquals(2, restart.getUnsignedLong("request_id"));
        assertEquals("opaque-attachment", restart.getString("attachment"));
        assertEquals(1, host.refusals.size());
        assertEquals("restart", host.refusals.get(0));
        assertNotNull(controller.state().lastRefusal());
        assertEquals("confirm_required", controller.state().lastRefusal().reason);
        assertTrue(bridge.releaseInputCount >= 1);

        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(REFUSED_JSON));
        controller.end(false);
        Json.Obj end = body(3);
        assertEquals("end", end.getObject("action").getString("action"));
        assertEquals(3, end.getUnsignedLong("request_id"));
        assertFalse(end.getObject("action").getBoolean("confirm_end"));
        assertEquals(2, host.refusals.size());
        assertEquals("end", host.refusals.get(1));
    }

    /** The PC writes them in English, and they say what a person can do. */
    @Test
    @Config(qualifiers = "de")
    public void whyWorkShowsNoWindowIsSaidInTheLanguageOfTheApp() {
        host.context = RuntimeEnvironment.getApplication();
        String[][] cases = {
                {"The second desktop didn't start, because its program opened no window that can be shown. Try again.",
                        host.context.getString(R.string.ws_refused_no_window_start)},
                {"Work is still running on the PC, but none of its windows can be shown right now. "
                        + "Try again in a moment.", host.context.getString(R.string.ws_refused_no_window)},
                {"Something else.", "Something else."},
        };
        assertTrue("German string, not an English fallback", cases[0][1].contains("Fenster"));
        assertTrue("German string, not an English fallback", cases[1][1].contains("Fenster"));
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        assertTrue(controller.isProjected());
        for (String[] c : cases) {
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                    REFUSED_JSON.replaceFirst("\"message\":\"[^\"]*\"", "\"message\":\"" + c[0] + "\"")));
            controller.start();
            assertEquals(c[1], controller.state().lastError());
        }
    }

    @Test
    public void handoffDetachesBridgeReleasesInputAndNeverAttachesReleasedTicket() {
        WorkSessionController controller = controller();
        attachSession(controller);
        assertTrue(controller.inputRouter().handleKeyEvent(
                new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A), true));
        assertEquals(1, controller.inputRouter().heldKeyCount());
        int releaseBefore = bridge.releaseInputCount;

        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.handoff();

        Json.Obj handoff = body(2);
        assertEquals("handoff", handoff.getObject("action").getString("action"));
        assertEquals(2, handoff.getUnsignedLong("request_id"));
        assertEquals("opaque-attachment", handoff.getString("attachment"));
        assertEquals(1, bridge.attachCount);
        assertEquals("The released acknowledgement must never be attached",
                1, bridge.calls.stream().filter("attach"::equals).count());
        assertEquals("retired-ticket", controller.state().lastTicket().token);
        assertEquals("released", controller.state().lastTicket().role);
        assertFalse(controller.state().hasAttachment());
        assertNull(controller.attachedTicketToken());
        assertEquals(1, bridge.detachCount);
        assertFalse(bridge.isConnected());
        assertTrue("Held input must be released locally",
                bridge.releaseInputCount > releaseBefore);
        assertEquals(0, controller.inputRouter().heldKeyCount());
        assertEquals(0, controller.inputRouter().modifiers());
        assertFalse(bridge.calls.contains("retired-ticket"));
    }

    @Test
    public void unaffiliatedContinueHereHandoffAttachesReturnedControllerTicket() {
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        assertTrue(controller.isProjected());
        assertFalse(controller.state().hasAttachment());
        assertNull(controller.attachedTicketToken());

        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.handoff();
        Json.Obj handoff = body(1);
        assertEquals("handoff", handoff.getObject("action").getString("action"));
        assertFalse(handoff.has("attachment"));
        assertEquals("opaque-attachment", controller.attachedTicketToken());
        assertEquals(1, bridge.attachCount);
        assertTrue(bridge.isConnected());
        assertTrue(controller.state().hasAttachment());
        assertEquals("control", controller.state().role());
        assertEquals("active", controller.state().phase());
    }

    @Test
    public void refusedHandoffKeepsAttachmentAndOnlyReleasesHeldInput() {
        WorkSessionController controller = controller();
        attachSession(controller);
        assertTrue(controller.inputRouter().handleKeyEvent(
                new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_E), true));
        int releasesBefore = bridge.releaseInputCount;

        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(REFUSED_JSON));
        controller.handoff();

        assertEquals(1, host.refusals.size());
        assertEquals("handoff", host.refusals.get(0));
        assertEquals("A refused handoff must not detach the active session", 0, bridge.detachCount);
        assertTrue(bridge.isConnected());
        assertEquals("opaque-attachment", controller.attachedTicketToken());
        assertTrue(controller.state().hasAttachment());
        assertEquals("opaque-attachment", controller.state().lastTicket().token);
        assertTrue("Held input is still released on refusal",
                bridge.releaseInputCount > releasesBefore);
        assertEquals(0, controller.inputRouter().heldKeyCount());
    }

    @Test
    public void disconnectAlsoDetachesAndReleasesHeldInput() {
        WorkSessionController controller = controller();
        attachSession(controller);
        assertTrue(controller.inputRouter().handleKeyEvent(
                new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_B), true));
        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.disconnect();
        assertEquals(1, bridge.attachCount);
        assertEquals(1, bridge.detachCount);
        assertNull(controller.attachedTicketToken());
        assertFalse(controller.state().hasAttachment());
        assertEquals(0, controller.inputRouter().heldKeyCount());
        assertTrue(bridge.releaseInputCount >= 1);
    }

    @Test
    public void status403RemainsOnTheUnboundPlaceholderAndDisablesProjection() {
        transport.reply("pc", "workstation.status", "{\"error\":{\"kind\":\"status\","
                + "\"message\":\"Workstation control is forbidden\",\"http_status\":403,"
                + "\"code\":\"forbidden\"}}");
        WorkSessionController controller = controller();
        controller.refresh(true);
        assertEquals(Collections.singletonList("pc|workstation.status"), transport.calls);
        assertFalse(controller.isProjected());
        assertEquals(2, host.bound.size());
        assertEquals(controller.state(), host.bound.get(0));
        assertNull(host.bound.get(1));
        assertEquals(1, host.errors.size());
        assertEquals("status", host.errors.get(0)[0]);
        assertEquals(403, host.errors.get(0)[2]);
        assertNull(controller.attachedTicketToken());
        assertEquals(0, bridge.attachCount);
        assertFalse(bridge.calls.contains("attach"));
        assertFalse(transport.calls.contains("pc|workstation.session"));
    }

    @Test
    public void transportErrorDetachesAndReleasesInputWithoutReattachingStaleTicket() {
        WorkSessionController controller = controller();
        attachSession(controller);
        assertTrue(controller.inputRouter().handleKeyEvent(
                new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_C), true));
        int releasesBefore = bridge.releaseInputCount;
        transport.reply("pc", "workstation.apps", "{\"error\":{\"kind\":\"status\","
                + "\"message\":\"Attachment revoked\",\"http_status\":403,"
                + "\"code\":\"forbidden\"}}");
        controller.refreshApps();

        assertEquals("apps", host.errors.get(host.errors.size() - 1)[0]);
        assertNull(controller.attachedTicketToken());
        assertEquals(1, bridge.attachCount);
        assertEquals(1, bridge.detachCount);
        assertFalse(bridge.isConnected());
        assertTrue(bridge.releaseInputCount > releasesBefore);
        assertEquals(0, controller.inputRouter().heldKeyCount());
        // The controller stays bound to the live state but never silently reattaches the revoked ticket.
        assertTrue(controller.isProjected());
        assertFalse(bridge.connected);
    }

    /** The apps list, a display or the status asked for in the moment the network stalls. */
    @Test
    public void aRequestWithoutAnAnswerDoesNotEndALiveSession() {
        WorkSessionController controller = controller();
        attachSession(controller);
        String ticket = controller.attachedTicketToken();
        assertNotNull(ticket);
        transport.reply("pc", "workstation.apps", "{\"error\":{\"kind\":\"network\",\"message\":\"timed out\"}}");
        controller.refreshApps();
        assertEquals("the player still hears of it", "apps", host.errors.get(host.errors.size() - 1)[0]);
        transport.reply("pc", "workstation.status", "{\"error\":{\"kind\":\"network\",\"message\":\"timed out\"}}");
        controller.state().refreshStatus();
        // As when the PC takes a file permission back between the tap and the request.
        controller.onWorkError("download", new NativeApiException(NativeApiException.Kind.UNAVAILABLE, "Cancelled"));
        assertEquals(ticket, controller.attachedTicketToken());
        assertTrue(bridge.isConnected());
        assertEquals(0, bridge.detachCount);
        assertTrue(controller.state().hasAttachment());

        controller.onWorkError("apps", new NativeApiException(NativeApiException.Kind.CERTIFICATE_MISMATCH, "another PC"));
        assertNull(controller.attachedTicketToken());
        assertFalse(bridge.isConnected());
    }

    @Test
    public void focusLossReleasesInputAndTakeControlRestoresItTruthfully() {
        WorkSessionController controller = controller();
        attachSession(controller);
        assertTrue(controller.inputRouter().handleKeyEvent(
                new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_D), true));
        int releasesBefore = bridge.releaseInputCount;

        controller.onFocusLost();
        assertTrue(bridge.releaseInputCount > releasesBefore);
        assertEquals(0, controller.inputRouter().heldKeyCount());
        assertEquals(0, controller.inputRouter().modifiers());
        assertTrue(controller.inputRouter().isInputReleased());
        assertTrue(controller.state().isInputReleased());

        controller.takeInput();
        assertFalse(controller.inputRouter().isInputReleased());
        assertFalse(controller.state().isInputReleased());
    }

    @Test
    public void terminalIntentIsGatedByTheLiveGrant() {
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                "{\"revision\":1,\"generation\":1,\"phase\":\"active\",\"ready\":true,"
                        + "\"caller\":{\"role\":\"control\",\"control\":true,\"terminal\":false}}"));
        WorkSessionController controller = controller();
        controller.refresh(true);
        int errorsBefore = host.errors.size();
        controller.openTerminal();
        assertEquals(errorsBefore + 1, host.errors.size());
        assertEquals("terminal", host.errors.get(host.errors.size() - 1)[0]);
        assertEquals(1, transport.calls.size());
        assertFalse(transport.calls.contains("pc|workstation.manage"));
    }

    @Test
    public void releasedProviderDoesNotLeakIntoStringsAndControllerReleaseDetaches() {
        WorkSessionController controller = controller();
        attachSession(controller);
        controller.release();
        assertEquals(1, bridge.detachCount);
        assertFalse(bridge.isConnected());
        assertNull(host.bound.get(host.bound.size() - 1));
        assertFalse(controller.toString().contains("opaque"));
        assertEquals(1, bridge.attachCount);
    }

    @Test
    public void securityKeyChannelIsGatedByCapabilityAndGrantAndCancelsOnPauseAndRevocation() {
        final java.util.ArrayDeque<WorkSessionBridge.WebAuthnMessage> messages =
                new java.util.ArrayDeque<>();
        final List<String> ops = new ArrayList<>();
        final List<byte[]> cancels = new ArrayList<>();
        final byte[][] responded = {null};
        WorkTestBridge stub = new WorkTestBridge() {
            @Override
            public boolean controlChannel(@NonNull String opJson) {
                ops.add(opJson);
                return true;
            }

            @Override
            public WorkSessionBridge.WebAuthnMessage pollWebAuthn() {
                return messages.pollFirst();
            }

            @Override
            public boolean respondWebAuthn(@NonNull byte[] ceremonyId,
                                           @NonNull byte[] cborResponse) {
                responded[0] = cborResponse.clone();
                return true;
            }

            @Override
            public boolean cancelWebAuthn(@NonNull byte[] ceremonyId) {
                cancels.add(ceremonyId.clone());
                return true;
            }
        };
        final int[] performed = {0};
        final WorkWebAuthnBridge.Authenticator.Callback[] callback = {null};
        WorkWebAuthnBridge.Authenticator authenticator = new WorkWebAuthnBridge.Authenticator() {
            @Override
            public void perform(@NonNull WorkWebAuthnBridge.Request request,
                                @NonNull Callback cb) {
                performed[0]++;
                callback[0] = cb;
            }

            @Override
            public void cancel() {
            }
        };
        WorkWebAuthnBridge webAuthn = new WorkWebAuthnBridge(stub, authenticator, "Studio PC");
        host.hostName = "Studio PC";
        WorkSessionController controller = new WorkSessionController(
                client(), stub, certDer, host, Runnable::run, Runnable::run,
                null, null, null, webAuthn);
        String upgraded = STATUS_ACTIVE
                .replace("\"peripherals\":[\"playback\"]",
                        "\"peripherals\":[\"playback\",\"security_key\"]")
                .replace("\"displays\":2",
                        "\"capabilities\":{\"security_key\":true},\"displays\":2");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(upgraded));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue(controller.isConnected());
        assertTrue(ops.contains("{\"op\":\"begin_webauthn\"}"));
        assertTrue(webAuthn.isEnabled());

        byte[] id = new byte[16];
        Arrays.fill(id, (byte) 0x4a);
        byte[] requestCbor = new byte[]{
                0x02, (byte) 0xa1, 0x01, 0x6a, 'g', 'i', 't', 'h', 'u', 'b', '.', 'c', 'o', 'm'
        };
        byte[] responseCbor = new byte[]{0x00, (byte) 0xa1, 0x02, 0x03};
        messages.addLast(WorkSessionBridge.WebAuthnMessage.request(
                id, "github.com", 30_000, requestCbor));
        controller.pollSurfaces();
        assertNotNull(webAuthn.prompt());
        assertEquals("Studio PC is asking for a security key for github.com",
                webAuthn.prompt().message());
        assertEquals(0, performed[0]);
        webAuthn.approve();
        assertEquals(1, performed[0]);
        callback[0].onResponse(responseCbor.clone());
        assertTrue(Arrays.equals(responseCbor, responded[0]));
        assertNull(webAuthn.prompt());

        // Backgrounding cancels a visible prompt and notifies the host.
        messages.addLast(WorkSessionBridge.WebAuthnMessage.request(
                id, "github.com", 30_000, requestCbor));
        controller.pollSurfaces();
        assertNotNull(webAuthn.prompt());
        controller.onPause();
        assertNull(webAuthn.prompt());
        assertEquals(1, cancels.size());
        assertTrue(Arrays.equals(id, cancels.get(0)));

        // Revoking grant.security_key closes the channel and dismisses any prompt.
        controller.onResume();
        messages.addLast(WorkSessionBridge.WebAuthnMessage.request(
                id, "github.com", 30_000, requestCbor));
        controller.pollSurfaces();
        assertNotNull(webAuthn.prompt());
        controller.applyStatusJson(Json.parseObject(STATUS_ACTIVE));
        assertNull(webAuthn.prompt());
        assertTrue(ops.contains("{\"op\":\"stop_webauthn\"}"));
        assertFalse(webAuthn.isEnabled());
        controller.release();
        assertEquals(1, stub.detachCount);
    }

    private static final class RecordingHost implements WorkSessionController.Host {
        final List<WorkHostState> bound = new ArrayList<>();
        final List<String> refusals = new ArrayList<>();
        final List<Object[]> errors = new ArrayList<>();
        @Nullable String hostName;
        @Nullable android.content.Context context;
        @Nullable WorkSurfaceHost primarySurfaceHost;

        @Override
        public WorkSurfaceHost primarySurfaceHost() {
            return primarySurfaceHost;
        }

        @Override
        public String hostName() {
            return hostName;
        }

        @Override
        public android.content.Context context() {
            return context;
        }

        @Override
        public void bindWorkState(@Nullable WorkHostState state) {
            bound.add(state);
        }

        @Override
        public void onWorkRefusal(@NonNull String action,
                                  @NonNull NativeWorkstation.Refused refusal) {
            refusals.add(action);
        }

        @Override
        public void onWorkError(@NonNull String action, @NonNull NativeApiException error) {
            errors.add(new Object[]{action, error.getMessage(), error.getHttpStatus()});
        }
    }

    @Test
    public void capabilitiesAndTabletGrantSyncToTheNativeSession() {
        String caps = STATUS_ACTIVE
                .replace("\"peripherals\":[\"playback\"]",
                        "\"peripherals\":[\"playback\",\"tablet\",\"security_key\"]")
                .replace("\"displays\":2", "\"capabilities\":{\"security_key\":true,"
                        + "\"wheel_input\":true,\"pen_input\":true,\"clipboard_image\":true,"
                        + "\"files_download\":true,\"file_cancel\":true,\"multi_app\":true,\"microphone\":true,"
                        + "\"desktop_presentation\":true,\"window_end\":true},\"displays\":2");
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(caps));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertFalse(bridge.capabilityCalls.isEmpty());
        assertEquals("1,1,1,1,1,1,1,1,1,1,1",
                bridge.capabilityCalls.get(bridge.capabilityCalls.size() - 1));

        // Losing the Tablet grant immediately revokes pen gating in the native session. This host
        // doesn't say when it stops a window, so it is never asked to.
        controller.applyStatusJson(Json.parseObject(STATUS_ACTIVE.replace(
                "\"peripherals\":[\"playback\"]", "\"peripherals\":[\"playback\"]")
                .replace("\"displays\":2", "\"capabilities\":{\"security_key\":true,"
                        + "\"wheel_input\":true,\"pen_input\":true,\"clipboard_image\":true,"
                        + "\"files_download\":true,\"multi_app\":true,\"microphone\":true,"
                        + "\"desktop_presentation\":true},\"displays\":2")));
        assertEquals("1,1,1,1,1,0,1,1,1,0,0",
                bridge.capabilityCalls.get(bridge.capabilityCalls.size() - 1));
    }

    @Test
    public void aPcThatMatchesTheScreenIsAskedForItsSizeOnceWithEachAttachment() {
        host.context = RuntimeEnvironment.getApplication();
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE.replace(
                "\"displays\":2", "\"capabilities\":{\"match_screen\":true},\"displays\":2")));
        controller.refresh(true);
        assertFalse(transport.calls.contains("pc|workstation.displays"));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertEquals(1, Collections.frequency(transport.calls, "pc|workstation.displays"));
        // There is no usable answer. Nobody asked here, so the PC only keeps its size.
        assertNull(controller.state().lastError());
        controller.refresh(true);
        assertEquals(1, Collections.frequency(transport.calls, "pc|workstation.displays"));

        // Nor is a window too small for a desktop anybody's mistake.
        host.context.getResources().getDisplayMetrics().widthPixels = 150;
        controller.state().matchScreenOf(host.context, false);
        assertEquals(2, Collections.frequency(transport.calls, "pc|workstation.displays"));
        assertNull(controller.state().lastError());

        controller.state().matchScreenOf(host.context, true);
        assertNotNull(controller.state().lastError());
    }

    @Test
    public void aWindowThatKeepsFailingIsExplainedOnce() {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, host, Runnable::run, Runnable::run);
        attachSession(controller);
        controller.pollTickOffMainForTest();
        assertEquals(0, org.robolectric.shadows.ShadowToast.shownToastCount());

        bridge.windowFailing = true;
        controller.pollTickOffMainForTest();
        controller.pollTickOffMainForTest();
        assertEquals(1, org.robolectric.shadows.ShadowToast.shownToastCount());
        assertEquals(app.getString(com.limelight.R.string.ws_window_failing),
                org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void workWithoutAWindowSaysSoAndStaysConnected() {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        host.primarySurfaceHost = new WorkSurfaceHost(app);
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, host, Runnable::run, Runnable::run);
        attachSession(controller);
        controller.pollTickOffMainForTest();
        android.widget.TextView message = host.primarySurfaceHost.blankMessage();
        assertEquals(android.view.View.GONE, message.getVisibility());

        bridge.noWindowOpen = true;
        bridge.transportEvents.add(new String[]{"video_waiting", "video"});
        controller.pollTickOffMainForTest();
        assertEquals(app.getString(com.limelight.R.string.ws_no_window),
                message.getText().toString());
        assertEquals(android.view.View.VISIBLE, message.getVisibility());
        assertTrue(controller.isConnected());
        assertEquals(0, org.robolectric.shadows.ShadowToast.shownToastCount());

        bridge.noWindowOpen = false;
        bridge.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollTickOffMainForTest();
        assertEquals(android.view.View.GONE, message.getVisibility());
    }

    @Test
    public void aMissingPictureNamesTheSideAtFault() {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        host.primarySurfaceHost = new WorkSurfaceHost(app);
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, host, Runnable::run, Runnable::run);
        attachSession(controller);
        android.widget.TextView message = host.primarySurfaceHost.blankMessage();
        // A PC that refuses its desktop is no Work without a window.
        bridge.noWindowOpen = true;
        String[] reasons = {"refused", "useless_answer", "not_shown", "none_came"};
        int[] texts = {
                com.limelight.R.string.ws_no_picture_refused,
                com.limelight.R.string.ws_no_picture_answer,
                com.limelight.R.string.ws_no_picture_not_shown,
                com.limelight.R.string.ws_no_picture_none_came,
        };
        for (int i = 0; i < reasons.length; i++) {
            bridge.noPicture = reasons[i];
            controller.pollTickOffMainForTest();
            assertEquals(app.getString(texts[i]), message.getText().toString());
            assertEquals(android.view.View.VISIBLE, message.getVisibility());
        }

        bridge.noPicture = null;
        bridge.noWindowOpen = false;
        controller.pollTickOffMainForTest();
        assertEquals(android.view.View.GONE, message.getVisibility());
    }

    @Test
    public void desktopNoticeWaitsForAPressAndTheSamePcToReportItsRefusal() {
        host.context = RuntimeEnvironment.getApplication();
        host.primarySurfaceHost = new WorkSurfaceHost(host.context);
        WorkSessionController controller = controller();
        String status = STATUS_ACTIVE.replace("\"displays\":2",
                "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                TICKET_JSON.replace("e3f9c2a1b6d548e0", "desktop")));
        controller.start();
        controller.setDesktopInputOffered(true);
        android.widget.TextView note = host.primarySurfaceHost.typingNote();
        assertEquals(android.view.View.GONE, note.getVisibility());
        controller.desktopPressed();
        assertEquals(android.view.View.GONE, note.getVisibility());
        controller.applyStatusJson(Json.parseObject(status.replace("\"desktop_presentation\":true",
                "\"desktop_presentation\":true,\"desktop_press_refused\":true")));
        controller.pollTickOffMainForTest();
        assertTrue(note.getText().toString().contains("approved apps"));
        controller.releaseLocalInput();
        assertEquals(android.view.View.GONE, note.getVisibility());
    }

    @Test
    public void whoTypesIntoAGapHearsOfItAtOnceAndOnlyWhileTheyHaveTheKeyboard() {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        host.primarySurfaceHost = new WorkSurfaceHost(app);
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, host, Runnable::run, Runnable::run);
        attachSession(controller);
        android.widget.TextView note = host.primarySurfaceHost.typingNote();
        assertEquals(android.view.View.GONE, note.getVisibility());
        String[] notes = {"lost", "tap"};
        int[] texts = {
                com.limelight.R.string.ws_typing_lost,
                com.limelight.R.string.ws_typing_tap,
        };
        for (int i = 0; i < notes.length; i++) {
            bridge.typingNote = notes[i];
            controller.pollTickOffMainForTest();
            assertEquals(app.getString(texts[i]), note.getText().toString());
            assertEquals(android.view.View.VISIBLE, note.getVisibility());
        }
        controller.releaseLocalInput();
        controller.pollTickOffMainForTest();
        assertEquals(android.view.View.GONE, note.getVisibility());

        controller.takeInput();
        assertEquals(android.view.View.VISIBLE, note.getVisibility());
        bridge.typingNote = null;
        controller.pollTickOffMainForTest();
        assertEquals(android.view.View.GONE, note.getVisibility());
    }

    @Test
    public void whoMayOnlyWatchIsNeverToldOfLostTyping() {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        host.primarySurfaceHost = new WorkSurfaceHost(app);
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, host, Runnable::run, Runnable::run);
        attachSession(controller, STATUS_ACTIVE.replace("\"control\":true", "\"control\":false"));
        assertFalse(controller.state().grants().control);
        assertFalse(controller.state().isInputReleased());
        bridge.typingNote = "lost";
        controller.pollTickOffMainForTest();
        assertEquals(android.view.View.GONE,
                host.primarySurfaceHost.typingNote().getVisibility());
    }

    @Test
    public void reconnectableTransportLossKeepsTheHandleForResume() {
        bridge.reconnectSupported = true;
        WorkSessionController controller = controller();
        attachSession(controller);
        assertEquals(1, bridge.attachCount);
        bridge.connected = false;
        controller.pollLive();
        assertEquals("Reconnectable bridges must not detach and drop resumable files",
                0, bridge.detachCount);
        assertNull(controller.attachedTicketToken());
        assertTrue(controller.state().isDetached());
        assertEquals("Resume to reconnect to the second desktop.", controller.state().lastMessage());
        assertEquals(1, bridge.attachCount);
        controller.release();
        assertEquals(1, bridge.detachCount);
    }

    @Test
    public void directFileHandlersUseStatAndPreparedUploadReservationsVerbatim() {
        host.context = RuntimeEnvironment.getApplication();
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String status = STATUS_ACTIVE
                .replace("\"files_write\":false", "\"files_write\":true")
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},"
                        + "\"displays\":2");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        WorkSessionController controller = controller();
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                        + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        NativeWorkstation.FileEntrySummary entry = controller.state().directoryEntries().get(0);

        // Null or non-content:// target URIs fail closed before starting a wire download.
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":5,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                        + "\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(entry, null);
        assertEquals(0, bridge.fileBegins.size());
        controller.state().downloadEntry(entry, android.net.Uri.parse("file:///tmp/evil.txt"));
        assertEquals(0, bridge.fileBegins.size());

        // Convention 1: Stat first, then source_id = entry_id and destination_id = entry_id.
        android.net.Uri safTarget = android.net.Uri.parse(
                "content://com.android.externalstorage.documents/document/primary:report.txt");
        controller.state().downloadEntry(entry, safTarget);
        assertEquals(1, bridge.fileBegins.size());
        String download = bridge.fileBegins.get(0);
        assertTrue(download, download.contains("|download|3|55|4|55|3|" + sha + "|9|"));
        assertTrue(download, download.endsWith("|report.txt"));

        // Finish download #1 before starting upload #2 (single active transfer exclusivity).
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(1, "report.txt", "download",
                "cancelled", 0, 3, null));
        controller.pollLive();

        // Convention 2: PrepareUpload reservation ids are carried verbatim for uploads.
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":6,\"generation\":2,\"request_id\":6,\"policy_revision\":9,"
                        + "\"upload\":{\"share_id\":3,\"source_id\":11,\"destination_id\":12,"
                        + "\"version\":6,\"policy_revision\":9}}"));
        controller.state().prepareUpload(3, null, "new.txt", 3, sha, "/tmp/upload.part");
        assertEquals(2, bridge.fileBegins.size());
        String upload = bridge.fileBegins.get(1);
        assertTrue(upload, upload.contains("|upload|3|11|6|12|3|" + sha + "|9|/tmp/upload.part|new.txt"));
    }


    @Test
    public void fileEventsProjectResumableTransfersAndUIResumeCancelReachNativePump() {
        WorkSessionController controller = controller();
        attachSession(controller);
        controller.applyStatusJson(Json.parseObject(STATUS_ACTIVE
                .replace("\"files_write\":false", "\"files_write\":true")));
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(7, "draft.txt", "upload",
                "resumable", 10, 100, null));
        controller.pollLive();
        assertEquals(1, controller.state().transfers().size());
        assertEquals("7", controller.state().transfers().get(0).id);
        assertTrue(controller.state().transfers().get(0).isResumable());
        assertTrue(controller.state().resumeTransfer("7", true));
        assertEquals(Collections.singletonList(7L), bridge.resumedFiles);
        assertEquals("Resumed transfer stays negotiating until host accepts",
                "negotiating", controller.state().transfers().get(0).state);
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(7, "draft.txt", "upload",
                "active", 10, 100, null));
        controller.pollLive();
        assertTrue(controller.state().transfers().get(0).isActive());
        controller.state().cancelTransfer("7");
        assertEquals(Collections.singletonList(7L), bridge.cancelledFiles);
        assertTrue(controller.state().transfers().get(0).isCancelled());
    }

    @Test
    public void primarySurfaceUnblanksOnlyAfterPerWindowOutputAndNeverOnFailedConfirmation() {
        host.context = RuntimeEnvironment.getApplication();
        WorkSurfaceHost primarySurface = new WorkSurfaceHost(RuntimeEnvironment.getApplication());
        RecordingHost surfaceHost = new RecordingHost();
        surfaceHost.primarySurfaceHost = primarySurface;
        surfaceHost.context = RuntimeEnvironment.getApplication();
        final List<java.util.ArrayDeque<Long>> sinkQueues = new ArrayList<>();
        final boolean[] allowDrain = {false};
        WorkVideoDecoder.CodecFactory factory = () -> {
            java.util.ArrayDeque<Long> ready = new java.util.ArrayDeque<>();
            sinkQueues.add(ready);
            return new WorkVideoDecoder.CodecSink() {
                @Override public void configure(@NonNull String mime, int width, int height,
                        @NonNull android.view.Surface surface, @NonNull byte[] au, int off, int len) {
                    ready.clear();
                }
                @Override public boolean queueAccessUnit(@NonNull byte[] data, int off, int len,
                        long pts, boolean key) {
                    ready.addLast(pts);
                    return true;
                }
                @Override public boolean drainOutput(@NonNull java.util.function.LongConsumer onRenderedPtsUs) {
                    if (!allowDrain[0] || ready.isEmpty()) return true;
                    while (!ready.isEmpty()) {
                        onRenderedPtsUs.accept(ready.removeFirst());
                    }
                    return true;
                }
                @Override public void release() {
                    ready.clear();
                }
            };
        };
        final List<String> controlOps = new ArrayList<>();
        WorkTestBridge videoBridge = new WorkTestBridge() {
            final java.util.ArrayDeque<WorkVideoDecoder.Frame> queue = new java.util.ArrayDeque<>();
            @Override public boolean controlChannel(@NonNull String opJson) {
                controlOps.add(opJson);
                return true;
            }
            @Override public WorkVideoDecoder.Frame pollVideoFrame() { return queue.pollFirst(); }
        };
        WorkVideoDecoder decoder = new WorkVideoDecoder(factory, null);
        WorkSessionController controller = new WorkSessionController(
                client(), videoBridge, certDer, surfaceHost, Runnable::run, Runnable::run,
                decoder, new WorkAudioPlayer(), null);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue("Primary surface stays blanked before first verified rendered frame",
                primarySurface.isBlanked());
        assertFalse("BeginVideo negotiated on attach", videoBridge.videoBegins.isEmpty());
        assertTrue("BeginInput must not fire before a frame renders",
                videoBridge.inputBegins.isEmpty());

        android.view.Surface fakeSurface = new android.view.Surface(
                new android.graphics.SurfaceTexture(0));
        decoder.setSurface(0L, fakeSurface);
        videoBridge.surfaces = Collections.singletonList(new WorkSessionBridge.Surface(
                101L, 7L, WorkSessionBridge.SurfaceKind.APPLICATION, 101L,
                WorkSessionBridge.Surface.NO_DISPLAY, 1280, 720, true, false));
        byte[] idr = "idr".getBytes(StandardCharsets.UTF_8);

        // Window A (101, 1280x720): queued with no output yet -> stays blanked.
        decoder.decode(new WorkVideoDecoder.Frame(101L, 7L, "h264", 1280, 720, 1000L, true,
                1L, 1, idr.clone(), 0, idr.length));
        assertTrue(primarySurface.isBlanked());
        assertTrue(videoBridge.videoPresentedCalls.isEmpty());
        assertTrue(videoBridge.inputBegins.isEmpty());

        // Window A renders via independent drain pump -> confirms and unblanks!
        allowDrain[0] = true;
        controller.pollLive();
        assertFalse(primarySurface.isBlanked());
        assertEquals(101L, primarySurface.surfaceId());
        assertEquals(7L, primarySurface.surfaceIncarnation());
        assertEquals(Collections.singletonList("101:7:1"), videoBridge.videoPresentedCalls);
        assertEquals(Collections.singletonList("101:7"), videoBridge.inputBegins);

        // B1 regression: Switch to SAME-SIZE Window B (202, 1280x720) with NO Window B output yet!
        // Window B MUST force a fresh codec, re-blank immediately, and NEVER confirm from Window A!
        allowDrain[0] = false;
        videoBridge.surfaces = Collections.singletonList(new WorkSessionBridge.Surface(
                202L, 7L, WorkSessionBridge.SurfaceKind.APPLICATION, 202L,
                WorkSessionBridge.Surface.NO_DISPLAY, 1280, 720, true, false));
        decoder.decode(new WorkVideoDecoder.Frame(202L, 7L, "h264", 1280, 720, 2000L, true,
                2L, 2, idr.clone(), 0, idr.length));
        assertEquals("Same-size Window B must create a fresh codec sink", 2, sinkQueues.size());
        assertTrue("Window B must remain blanked before Window B output renders",
                primarySurface.isBlanked());
        assertEquals("Window B must not confirm from Window A's prior rendered output",
                1, videoBridge.videoPresentedCalls.size());

        // Independent drain pump drains Window B's lone IDR with NO follow-up input frame!
        allowDrain[0] = true;
        controller.pollLive();
        assertFalse(primarySurface.isBlanked());
        assertEquals(202L, primarySurface.surfaceId());
        assertEquals(Arrays.asList("101:7:1", "202:7:2"), videoBridge.videoPresentedCalls);

        // B1 regression: If native confirmVideoPresented returns false on a SUBSEQUENT frame of
        // an ALREADY-VISIBLE window (same codec), it MUST immediately blank the surface, invalidate
        // presented target state, and notify the bridge!
        videoBridge.confirmVideoPresentedResult = false;
        videoBridge.videoBlankedCalls.clear();
        decoder.decode(new WorkVideoDecoder.Frame(202L, 7L, "h264", 1280, 720, 2500L, false,
                3L, 3, idr.clone(), 0, idr.length));
        assertEquals("Subsequent frame on same window reuses existing codec sink", 2, sinkQueues.size());
        assertTrue("Failed confirmation on already-visible window MUST blank primary surface",
                primarySurface.isBlanked());
        assertTrue("Failed confirmation on already-visible window MUST blank decoder",
                decoder.isBlanked());
        assertEquals("Failed confirmation MUST invalidate primary surface target",
                0L, primarySurface.surfaceId());
        assertEquals("Failed confirmation MUST invalidate input router target",
                0L, controller.inputRouter().surfaceId());
        assertTrue("Failed confirmation MUST report videoSurfaceBlanked for the window",
                videoBridge.videoBlankedCalls.contains("202:7"));

        // B1 regression: If native confirmVideoPresented returns false on a NEW window, surface MUST stay blanked!
        decoder.decode(new WorkVideoDecoder.Frame(303L, 7L, "h264", 1280, 720, 3000L, true,
                4L, 4, idr.clone(), 0, idr.length));
        assertTrue("Failed confirmation must never unblank the surface", primarySurface.isBlanked());
        assertTrue(decoder.isBlanked());
        assertEquals(0L, primarySurface.surfaceId());

        // Request keyframe transmits real control-channel op.
        controlOps.clear();
        videoBridge.lastKeyframeFlag = true;
        controller.pollLive();
        assertTrue(controlOps.contains("{\"op\":\"request_keyframe\"}"));
    }

    @Test
    public void serializedChannelNegotiationsWaitWhenInFlightAndRetryAfterConflict() {
        final List<String> ops = new ArrayList<>();
        final boolean[] acceptControl = {false};
        WorkTestBridge serialBridge = new WorkTestBridge() {
            @Override public boolean controlChannel(@NonNull String opJson) {
                ops.add(opJson);
                if (!acceptControl[0]) return false;
                if (opJson.contains("\"begin_")) negotiationInFlight = true;
                return true;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                client(), serialBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        // Temporary conflict returned false: flags were NOT latched so next poll retries.
        assertFalse(ops.isEmpty());
        ops.clear();
        acceptControl[0] = true;
        controller.pollLive();
        assertEquals("Only one begin negotiation may be in flight at a time", 1, ops.size());
        assertTrue(ops.get(0).contains("begin_video"));

        // While negotiationInFlight stays true, another poll does NOT launch a second begin.
        ops.clear();
        controller.pollLive();
        assertTrue(ops.isEmpty());

        // Once the first negotiation finishes, the next channel starts cleanly.
        serialBridge.negotiationInFlight = false;
        controller.pollLive();
        assertEquals(1, ops.size());
        assertTrue(ops.get(0).contains("begin_audio"));
    }

    @Test
    public void bidirectionalClipboardFileOffersNegotiateKind7DownloadAndUpload() throws Exception {
        host.context = RuntimeEnvironment.getApplication();
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String status = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();

        // Inbound clipboard file offer polled from bridge -> exposed in state -> accepted with SAF URI.
        bridge.incomingClipboardFileOffers.add(new WorkSessionBridge.ClipboardFileOffer(
                5L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                        3L, 44L, 2L, 128L, sha, "clip.txt"))));
        controller.pollLive();
        assertEquals(1, controller.state().fileOffers().size());
        WorkHostState.FileOffer offer = controller.state().fileOffers().get(0);
        android.net.Uri safTarget = android.net.Uri.parse(
                "content://com.android.externalstorage.documents/document/primary:clip.txt");
        assertTrue(controller.state().acceptFileOffer(offer.id, true, safTarget));
        assertEquals(1, bridge.clipboardFileBegins.size());
        // Download sets destination_id = entry.source (44).
        assertTrue(bridge.clipboardFileBegins.get(0).contains("|download|3|44|2|44|128|" + sha + "|"));

        // Retire transfer #1, then test clipboard upload (destination_id = 1).
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(1, "clip.txt", "download",
                "cancelled", 0, 128, null));
        controller.pollLive();
        java.io.File tmp = java.io.File.createTempFile("clip-up", ".part",
                RuntimeEnvironment.getApplication().getCacheDir());
        assertTrue(controller.state().sendClipboardFile("out.txt", 3, sha, tmp.getAbsolutePath(),
                controller.state().currentAttachmentIdentity()));
        assertEquals(1, bridge.copiedClipboardFiles.size());
        assertEquals(2, bridge.clipboardFileBegins.size());
        assertTrue(bridge.clipboardFileBegins.get(1).contains("|upload|1|2|1|1|3|" + sha + "|"));
        tmp.delete();
    }

    @Test
    public void clipboardFileUploadGrantRevocationAfterPickerAndWhilePendingErrorsWithoutStall()
            throws Exception {
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();

        // 1. Revoked after the picker returned: staging deleted, explicit refusal, no wire send.
        java.io.File afterPicker = java.io.File.createTempFile("clip-picker", ".part",
                RuntimeEnvironment.getApplication().getCacheDir());
        controller.applyStatusJson(Json.parseObject(both
                .replace("\"clipboard_write\":true", "\"clipboard_write\":false")));
        assertFalse(controller.state().sendClipboardFile("out.txt", 3, sha,
                afterPicker.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertFalse(afterPicker.exists());
        assertTrue(controller.state().lastError().contains("“Write clipboard”"));
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        assertTrue(bridge.clipboardFileBegins.isEmpty());

        // 2. Staged upload waiting for the clipboard route while live, then grant revoked:
        //    pending staging is cleaned and an error is reported (never stuck pending).
        controller.applyStatusJson(Json.parseObject(both));
        bridge.clipboardFilesWriteLive = false;
        java.io.File pending = java.io.File.createTempFile("clip-pending", ".part",
                RuntimeEnvironment.getApplication().getCacheDir());
        assertTrue(controller.state().sendClipboardFile("pending.txt", 3, sha,
                pending.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertTrue(pending.exists());
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        int errorsBefore = host.errors.size();
        controller.applyStatusJson(Json.parseObject(both
                .replace("\"files_write\":true", "\"files_write\":false")));
        assertFalse(pending.exists());
        assertTrue(host.errors.size() > errorsBefore);
        assertEquals("clipboard upload", host.errors.get(host.errors.size() - 1)[0]);
        assertTrue(controller.state().lastError().contains("“Write files”"));
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        assertTrue(bridge.clipboardFileBegins.isEmpty());

        // 3. Active clipboard upload revoked mid-flight: marked failed and cancelled promptly.
        controller.applyStatusJson(Json.parseObject(both));
        bridge.clipboardFilesWriteLive = true;
        java.io.File active = java.io.File.createTempFile("clip-active", ".part",
                RuntimeEnvironment.getApplication().getCacheDir());
        assertTrue(controller.state().sendClipboardFile("active.txt", 3, sha,
                active.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertEquals(1, bridge.copiedClipboardFiles.size());
        assertEquals(1, bridge.clipboardFileBegins.size());
        assertTrue(active.exists());
        controller.applyStatusJson(Json.parseObject(both
                .replace("\"clipboard_write\":true", "\"clipboard_write\":false")));
        assertFalse(active.exists());
        assertEquals(Collections.singletonList(1L), bridge.cancelledFiles);
        assertTrue(controller.state().transfers().stream()
                .anyMatch(t -> "active.txt".equals(t.name) && "failed".equals(t.state)));
    }

    @Test
    public void viewerWithSavedGrantsCannotSendAcceptOrResumeClipboardOrOrdinaryFiles()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                TICKET_JSON.replace("\"role\":\"control\"", "\"role\":\"viewer\"")));
        controller.watch();
        assertTrue(controller.isConnected());
        assertTrue(controller.state().grants().control);
        assertTrue(controller.state().grants().canClipboardRead());
        assertTrue(controller.state().grants().canClipboardWrite());
        assertTrue(controller.state().grants().canFilesRead());
        assertTrue(controller.state().grants().canFilesWrite());
        assertFalse(controller.state().hasLiveControlAttachment());
        assertFalse(controller.state().canSendClipboardFiles());
        assertFalse(controller.state().canAcceptClipboardFiles());

        java.io.File stage = java.io.File.createTempFile("viewer-clip", ".part",
                app.getCacheDir());
        assertFalse(controller.state().sendClipboardFile("out.txt", 3, sha,
                stage.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertFalse(stage.exists());
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        assertTrue(bridge.clipboardFileBegins.isEmpty());

        bridge.incomingClipboardFileOffers.add(new WorkSessionBridge.ClipboardFileOffer(
                5L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                        3L, 44L, 2L, 128L, sha, "viewer-clip.txt"))));
        controller.pollLive();
        assertTrue("Viewer must not surface clipboard file offers over the wire",
                controller.state().fileOffers().isEmpty());
        controller.state().upsertClipboardFileOffer(new WorkSessionBridge.ClipboardFileOffer(
                6L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                        3L, 45L, 2L, 128L, sha, "retained-offer.txt"))));
        WorkHostState.FileOffer offer = controller.state().fileOffers().get(0);
        android.net.Uri safTarget = android.net.Uri.parse(
                "content://com.android.externalstorage.documents/document/primary:retained-offer.txt");
        assertFalse(controller.state().acceptFileOffer(offer.id, true, safTarget));
        assertTrue(bridge.clipboardFileBegins.isEmpty());
        assertTrue(controller.state().lastError().contains("control"));

        java.io.File ordinary = java.io.File.createTempFile("viewer-up", ".part",
                app.getCacheDir());
        controller.state().prepareUpload(3L, null, "up.txt", 3, sha, ordinary.getAbsolutePath(),
                controller.state().currentAttachmentIdentity());
        assertFalse(ordinary.exists());
        assertTrue(bridge.fileBegins.isEmpty());
        controller.state().setTransfers(Collections.singletonList(
                new WorkHostState.FileTransfer("9", "up.txt", "upload", 0, 3,
                        "resumable", true, false)));
        assertFalse(controller.state().resumeTransfer("9", true));
        assertTrue(bridge.resumedFiles.isEmpty());
    }

    @Test
    public void lossOfControlAfterPickerRetiresPendingClipboardUploadAndDeletesOnlyOwnedStaging()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue(controller.state().hasLiveControlAttachment());
        bridge.clipboardFilesWriteLive = false;

        java.io.File dir = new java.io.File(app.getCacheDir(), "work-files");
        assertTrue(dir.isDirectory() || dir.mkdirs());
        java.io.File owned = java.io.File.createTempFile("owned-clip-", ".part", dir);
        java.io.File unrelated = java.io.File.createTempFile("unrelated-", ".part", dir);
        java.nio.file.Files.write(owned.toPath(), "abc".getBytes(StandardCharsets.UTF_8));
        java.nio.file.Files.write(unrelated.toPath(), "keep".getBytes(StandardCharsets.UTF_8));
        assertTrue(controller.state().sendClipboardFile("owned.txt", 3, sha,
                owned.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertTrue(owned.exists());
        assertTrue(unrelated.exists());
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        assertTrue(bridge.clipboardFileBegins.isEmpty());

        int errorsBefore = host.errors.size();
        String viewerSavedControl = both.replace("\"role\":\"control\"", "\"role\":\"viewer\"");
        controller.applyStatusJson(Json.parseObject(viewerSavedControl));
        assertTrue(controller.state().grants().control);
        assertTrue(controller.state().grants().canClipboardWrite());
        assertTrue(controller.state().grants().canFilesWrite());
        assertFalse(controller.state().canSendClipboardFiles());
        assertFalse("Retired pending upload must delete its owned staging", owned.exists());
        assertTrue("Unrelated staging files must remain untouched", unrelated.exists());
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        assertTrue(bridge.clipboardFileBegins.isEmpty());
        assertEquals(errorsBefore + 1, host.errors.size());
        assertEquals("clipboard upload", host.errors.get(host.errors.size() - 1)[0]);
        assertTrue(String.valueOf(host.errors.get(host.errors.size() - 1)[1]).contains("control"));

        // Restoring control cannot revive the retired operation; a fresh upload succeeds.
        controller.applyStatusJson(Json.parseObject(both));
        controller.pollLive();
        assertTrue(bridge.copiedClipboardFiles.isEmpty());
        assertTrue(bridge.clipboardFileBegins.isEmpty());
        bridge.clipboardFilesWriteLive = true;
        java.io.File fresh = java.io.File.createTempFile("fresh-clip-", ".part", dir);
        java.nio.file.Files.write(fresh.toPath(), "xyz".getBytes(StandardCharsets.UTF_8));
        assertTrue(controller.state().sendClipboardFile("fresh.txt", 3, sha,
                fresh.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertEquals(1, bridge.copiedClipboardFiles.size());
        assertEquals(1, bridge.clipboardFileBegins.size());
        fresh.delete();
        unrelated.delete();
    }

    @Test
    public void clipboardUploadCancelDuringPreparationNeverAnnouncesOrBindsAndDeletesStaging()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        final List<Runnable> deferredWorker = new ArrayList<>();
        final WorkSessionController[] holder = new WorkSessionController[1];
        WorkTestBridge preparationBridge = new WorkTestBridge() {
            @Override
            public boolean prepareClipboardUpload(long transferId, long share, long source,
                                                  long version, long destination, long size,
                                                  @NonNull String sha256,
                                                  @NonNull String stagingPath,
                                                  @NonNull String name) {
                calls.add("prepareClipboardUpload");
                holder[0].state().cancelTransfer(Long.toUnsignedString(transferId));
                return false;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                client(), preparationBridge, certDer, host, deferredWorker::add, Runnable::run);
        holder[0] = controller;
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue(controller.isConnected());

        java.io.File staging = java.io.File.createTempFile("cancel-prep", ".part",
                app.getCacheDir());
        java.nio.file.Files.write(staging.toPath(), "abc".getBytes(StandardCharsets.UTF_8));
        assertTrue(controller.state().sendClipboardFile("cancel.txt", 3, sha,
                staging.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertEquals(1, deferredWorker.size());
        deferredWorker.remove(0).run();

        assertFalse("Cancelled upload staging must be removed", staging.exists());
        assertTrue("Must never announce a cancelled clipboard upload",
                preparationBridge.copiedClipboardFiles.isEmpty());
        assertTrue("Must never negotiate a cancelled clipboard upload",
                preparationBridge.clipboardFileBegins.isEmpty());
        assertEquals(Collections.singletonList(1L), preparationBridge.cancelledFiles);
        assertTrue(controller.state().transfers().get(0).isCancelled());
    }

    private void assertClipboardCopyFailureCancelsPreparedUploadBeforeStagingCleanup(
            boolean throwsFailure) throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        final java.io.File[] stagingRef = new java.io.File[1];
        final boolean[] stagingPresentAtCancel = new boolean[1];
        WorkTestBridge failingBridge = new WorkTestBridge() {
            @Override
            public boolean cancelFile(long transferId) {
                stagingPresentAtCancel[0] = stagingRef[0] != null && stagingRef[0].exists();
                return super.cancelFile(transferId);
            }
        };
        failingBridge.copyClipboardFilesThrows = throwsFailure;
        failingBridge.copyClipboardFilesResult = false;
        WorkSessionController controller = new WorkSessionController(
                client(), failingBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue(controller.isConnected());

        java.io.File staging = java.io.File.createTempFile("copy-fail", ".part",
                app.getCacheDir());
        java.nio.file.Files.write(staging.toPath(), "abc".getBytes(StandardCharsets.UTF_8));
        stagingRef[0] = staging;
        int errorsBefore = host.errors.size();
        assertTrue(controller.state().sendClipboardFile("clip.txt", 3, sha,
                staging.getAbsolutePath(), controller.state().currentAttachmentIdentity()));

        assertEquals("Prepared native upload must be cancelled exactly once",
                Collections.singletonList(1L), failingBridge.cancelledFiles);
        assertTrue("Native cancellation must precede Java staging cleanup",
                stagingPresentAtCancel[0]);
        assertFalse("Java staging must be removed after native cancellation", staging.exists());
        assertEquals("Failed announcement must never reach beginClipboardFile",
                0, failingBridge.clipboardFileBegins.size());
        assertEquals(1, failingBridge.copiedClipboardFiles.size());
        assertTrue(host.errors.size() > errorsBefore);
        assertEquals("clipboard upload", host.errors.get(host.errors.size() - 1)[0]);
        WorkHostState.FileTransfer failed = controller.state().transfers().get(0);
        assertEquals("failed", failed.state);
        controller.release();
    }

    @Test
    public void clipboardUploadCopyRejectionCancelsPreparedNativeUploadBeforeStagingCleanup()
            throws Exception {
        assertClipboardCopyFailureCancelsPreparedUploadBeforeStagingCleanup(false);
    }

    @Test
    public void clipboardUploadCopyExceptionCancelsPreparedNativeUploadBeforeStagingCleanup()
            throws Exception {
        assertClipboardCopyFailureCancelsPreparedUploadBeforeStagingCleanup(true);
    }

    @Test
    public void rejectedClipboardUploadPreparationDoesNotCancelOrResurrectTransfer()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        WorkTestBridge rejectedBridge = new WorkTestBridge();
        rejectedBridge.prepareClipboardUploadResult = false;
        WorkSessionController controller = new WorkSessionController(
                client(), rejectedBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue(controller.isConnected());

        java.io.File staging = java.io.File.createTempFile("rejected-prep", ".part",
                app.getCacheDir());
        java.nio.file.Files.write(staging.toPath(), "abc".getBytes(StandardCharsets.UTF_8));
        int errorsBefore = host.errors.size();
        assertTrue(controller.state().sendClipboardFile("rejected.txt", 3, sha,
                staging.getAbsolutePath(), controller.state().currentAttachmentIdentity()));

        assertFalse("Rejected preparation staging must be removed", staging.exists());
        assertTrue("Rejected preparation must not issue a native cancellation",
                rejectedBridge.cancelledFiles.isEmpty());
        assertTrue(rejectedBridge.copiedClipboardFiles.isEmpty());
        assertTrue(rejectedBridge.clipboardFileBegins.isEmpty());
        assertTrue(host.errors.size() > errorsBefore);
        assertEquals("clipboard upload", host.errors.get(host.errors.size() - 1)[0]);
        WorkHostState.FileTransfer failed = controller.state().transfers().get(0);
        assertEquals("failed", failed.state);
        controller.release();
    }

    @Test
    public void hostUploadPublicationFailureAfterClipboardUploadFailsWithoutFalseSuccess()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        WorkSessionController controller = controller();
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue(controller.isConnected());

        java.io.File dir = new java.io.File(app.getCacheDir(), "work-files");
        assertTrue(dir.isDirectory() || dir.mkdirs());
        java.io.File first = java.io.File.createTempFile("pub-fail", ".part", dir);
        java.io.File unrelated = java.io.File.createTempFile("pub-keep", ".part", dir);
        java.nio.file.Files.write(first.toPath(), "abc".getBytes(StandardCharsets.UTF_8));
        java.nio.file.Files.write(unrelated.toPath(), "keep".getBytes(StandardCharsets.UTF_8));
        assertTrue(controller.state().sendClipboardFile("clip.txt", 3, sha,
                first.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertEquals(1, bridge.copiedClipboardFiles.size());
        assertEquals(1, bridge.clipboardFileBegins.size());

        // The host replaced the clipboard destination after staging the final byte.
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "clip.txt", "upload", "failed", 0, 3, "upload_publication_failed"));
        controller.pollLive();

        assertFalse("Failed publication must delete only its owned staging", first.exists());
        assertTrue("Unrelated staging must survive", unrelated.exists());
        WorkHostState.FileTransfer failed = controller.state().transfers().get(0);
        assertEquals("failed", failed.state);
        assertFalse("Publication failure must never be reported as success",
                "done".equals(failed.state));
        assertEquals(app.getString(com.limelight.R.string.ws_err_upload_publication_failed),
                controller.state().lastError());

        // A fresh clipboard upload is not wedged by the failed publication.
        java.io.File second = java.io.File.createTempFile("pub-next", ".part", dir);
        java.nio.file.Files.write(second.toPath(), "xyz".getBytes(StandardCharsets.UTF_8));
        assertTrue(controller.state().sendClipboardFile("next.txt", 3, sha,
                second.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertEquals(2, bridge.copiedClipboardFiles.size());
        assertEquals(2, bridge.clipboardFileBegins.size());
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                2L, "next.txt", "upload", "done", 3, 3, null));
        controller.pollLive();
        assertFalse(second.exists());
        assertEquals("done", controller.state().transfers().get(1).state);
        unrelated.delete();
    }

    @Test
    public void lossOfControlDuringDeferredWorkerClipboardUploadCancelsAndRetiresWithoutWire()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String both = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true");
        final List<Runnable> deferredWorker = new ArrayList<>();
        WorkTestBridge deferredBridge = new WorkTestBridge();
        RecordingHost deferredHost = new RecordingHost();
        deferredHost.context = app;
        WorkSessionController controller = new WorkSessionController(
                client(), deferredBridge, certDer, deferredHost,
                deferredWorker::add, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(both));
        controller.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue(controller.isConnected());

        java.io.File dir = new java.io.File(app.getCacheDir(), "work-files");
        assertTrue(dir.isDirectory() || dir.mkdirs());
        java.io.File owned = java.io.File.createTempFile("worker-clip-", ".part", dir);
        java.io.File unrelated = java.io.File.createTempFile("worker-other-", ".part", dir);
        java.nio.file.Files.write(owned.toPath(), "abc".getBytes(StandardCharsets.UTF_8));
        java.nio.file.Files.write(unrelated.toPath(), "keep".getBytes(StandardCharsets.UTF_8));
        deferredBridge.clipboardFilesWriteLive = true;
        assertTrue(controller.state().sendClipboardFile("worker.txt", 3, sha,
                owned.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertEquals(1, deferredWorker.size());
        assertTrue(owned.exists());
        assertTrue(deferredBridge.copiedClipboardFiles.isEmpty());

        controller.applyStatusJson(Json.parseObject(
                both.replace("\"role\":\"control\"", "\"role\":\"viewer\"")));
        assertFalse(owned.exists());
        assertTrue(unrelated.exists());
        assertEquals(Collections.singletonList(1L), deferredBridge.cancelledFiles);
        assertTrue(controller.state().transfers().stream()
                .anyMatch(t -> t.clipboard && "failed".equals(t.state)));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue("Lost-control worker must not announce clipboard files",
                deferredBridge.copiedClipboardFiles.isEmpty());
        assertTrue("Lost-control worker must not begin clipboard files",
                deferredBridge.clipboardFileBegins.isEmpty());
        unrelated.delete();
    }

    @Test
    public void cancelActiveTransferRetiresReconnectableTransportCleanly() {
        bridge.reconnectSupported = true;
        bridge.cancelDisconnectsTransport = true;
        WorkSessionController controller = controller();
        attachSession(controller);
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(9, "big.bin", "download",
                "active", 50, 100, null));
        controller.pollLive();
        controller.state().cancelTransfer("9");
        assertFalse(bridge.isConnected());
        assertTrue(controller.state().isDetached());
        assertNull(controller.attachedTicketToken());
    }

    private static class StandardVideo extends WorkTestBridge {
        boolean registered;
        @Override public boolean usesWorkspaceVideo() { return registered; }
        @Override public boolean controlChannel(@NonNull String opJson) { return true; }
    }

    private static final String DESKTOP_STATUS = STATUS_ACTIVE.replace("\"displays\":2",
            "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2");

    private void startInApps(WorkSessionController controller, WorkTestBridge standard) {
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(DESKTOP_STATUS));
        controller.refresh(true);
        String ticket = boundTicket("opaque-attachment", 2, "control", "apps",
                "0102030405060708090a0b0c0d0e0f10");
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(ticket));
        controller.start();
        standard.videoLive = true;
        standard.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        standard.videoBegins.clear();
    }

    private void switchToDesktop(WorkSessionController controller) {
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("opaque-attachment", 2, "control", "desktop",
                        "0202030405060708090a0b0c0d0e0f10")));
        controller.state().setPresentationKind(WorkHostState.PresentationKind.FULL_DESKTOP);
    }

    @Test public void delayedAppsAnswerCannotConfirmTheDesktopEvenWhenBothUseStandardVideo() {
        StandardVideo standard = new StandardVideo();
        List<Runnable> queued = new ArrayList<>();
        boolean[] defer = {false};
        WorkSessionController controller = controllerEchoingSwitchRequestIds(standard, task -> {
            if (defer[0]) queued.add(task);
            else task.run();
        });
        startInApps(controller, standard);
        // The native poll has consumed the answer for Apps. Its UI callback runs after the
        // new desktop request starts, with neither kind nor the old live flag distinguishing it.
        defer[0] = true;
        standard.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollTickOffMainForTest();
        assertFalse(queued.isEmpty());
        defer[0] = false;
        switchToDesktop(controller);
        assertEquals(List.of(false), standard.videoBegins);
        queued.forEach(Runnable::run);
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertTrue(controller.state().isPresentationTransitionPending());

        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                DESKTOP_STATUS.replace("\"revision\":7", "\"revision\":8")));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("opaque-attachment", 2, "control", "apps",
                        "0302030405060708090a0b0c0d0e0f10")));
        standard.transportEvents.add(new String[]{"refused", "video"});
        controller.pollLive();
        assertFalse(controller.state().isPresentationTransitionPending());
        assertEquals("apps", controller.state().currentAttachmentIdentity().scope);
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        controller.release();
    }

    @Test public void releasingInputBeforeTheChannelIsFreeStillSwitchesThePicture() {
        switchWithInputReleased(true);
    }

    @Test public void releasingInputAfterTheChannelIsFreeStillSwitchesThePicture() {
        switchWithInputReleased(false);
    }

    private void switchWithInputReleased(boolean releaseWhileBusy) {
        StandardVideo standard = new StandardVideo();
        WorkSessionController controller = controllerEchoingSwitchRequestIds(standard);
        startInApps(controller, standard);
        standard.negotiationInFlight = true;
        switchToDesktop(controller);
        assertTrue(controller.state().isPresentationTransitionPending());
        if (releaseWhileBusy) controller.state().releaseLocalInput(); // Toolbar and assistant actions.
        assertTrue(standard.videoBegins.isEmpty());
        standard.negotiationInFlight = false;
        standard.transportEvents.add(new String[]{"bound", "playback"});
        controller.pollLive();
        assertEquals(List.of(false), standard.videoBegins);
        if (!releaseWhileBusy) {
            int modifiers = KeyEvent.META_CTRL_ON | KeyEvent.META_ALT_ON | KeyEvent.META_SHIFT_ON;
            assertTrue(controller.inputRouter().handleKeyEvent(new KeyEvent(1, 2, KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_R, 0, modifiers), true));
        }
        standard.surfaces = List.of(new WorkSessionBridge.Surface(7, 1,
                WorkSessionBridge.SurfaceKind.APPLICATION, 1, 0, 1280, 720, true, true));
        standard.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertFalse(controller.state().isPresentationTransitionPending());
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP, controller.state().presentationKind());
        assertEquals("desktop", controller.state().currentAttachmentIdentity().scope);
        assertTrue(controller.state().isInputReleased());
        assertTrue(controller.inputRouter().isInputReleased());
        assertTrue(standard.inputBegins.isEmpty());
        assertEquals(List.of(false), standard.videoBegins);
        controller.release();
    }

    @Test public void desktopWaitsForAnUnrelatedBindThenRequestsItsOwnVideoOnce() {
        StandardVideo standard = new StandardVideo();
        WorkSessionController controller = controllerEchoingSwitchRequestIds(standard);
        startInApps(controller, standard);
        standard.negotiationInFlight = true;
        switchToDesktop(controller);
        assertTrue(controller.state().isPresentationTransitionPending());
        controller.pollLive();
        assertTrue(standard.videoBegins.isEmpty());
        standard.negotiationInFlight = false;
        standard.transportEvents.add(new String[]{"bound", "playback"});
        controller.pollLive();
        assertEquals(List.of(false), standard.videoBegins);
        assertTrue(controller.state().isPresentationTransitionPending());
        // A later catalog cannot change what was requested.
        standard.registered = true;
        standard.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP, controller.state().presentationKind());
        assertFalse(controller.state().isPresentationTransitionPending());
        assertEquals(List.of(false), standard.videoBegins);
        controller.release();
    }

    @Test public void keyframeRequestedBetweenCheckAndSendOnlyDelaysTheSwitch() {
        StandardVideo standard = new StandardVideo() {
            @Override public ChannelResult beginPresentationVideo(boolean workspace, long request) {
                if (request == 1) {
                    negotiationInFlight = true;
                    return ChannelResult.BUSY;
                }
                return super.beginPresentationVideo(workspace, request);
            }
        };
        WorkSessionController controller = controllerEchoingSwitchRequestIds(standard);
        startInApps(controller, standard);
        switchToDesktop(controller);
        assertTrue(standard.videoBegins.isEmpty());
        standard.negotiationInFlight = false;
        standard.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(List.of(false), standard.videoBegins);
        assertTrue(controller.state().isPresentationTransitionPending());
        standard.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP, controller.state().presentationKind());
        controller.release();
    }

    @Test
    public void desktopSwitchBeforeSavedWorkspacesAreOfferedUsesStandardVideoBothWays() {
        // Discovery ran before the controller attached. The PC offers desktop capture,
        // but the saved-workspace catalog is only available to an attached controller.
        StandardVideo standard = new StandardVideo();
        WorkSessionController controller = controllerEchoingSwitchRequestIds(standard);
        String status = DESKTOP_STATUS;
        startInApps(controller, standard);
        WorkHostState state = controller.state();
        int beforeRefusal = standard.releaseInputCount;
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"refused\",\"request_id\":2,\"reason\":\"not_permitted\","
                        + "\"message\":\"Desktop unavailable.\"}"));
        state.setPresentationKind(WorkHostState.PresentationKind.FULL_DESKTOP);
        assertEquals(WorkHostState.PresentationKind.APPS, state.presentationKind());
        assertEquals("Desktop unavailable. Still showing apps.", state.lastError());
        assertTrue(standard.isVideoLive());
        assertTrue(standard.videoBegins.isEmpty());
        int afterRefusal = standard.releaseInputCount;

        controller.setRefreshStatusAfterTransitionsForTest(true);
        long revision = 7;
        for (int round = 0; round < 2; round++) {
            for (WorkHostState.PresentationKind target : new WorkHostState.PresentationKind[]{
                    WorkHostState.PresentationKind.FULL_DESKTOP, WorkHostState.PresentationKind.APPS}) {
                boolean desktop = target == WorkHostState.PresentationKind.FULL_DESKTOP;
                String scope = desktop ? "desktop" : "apps";
                String binding = String.format(java.util.Locale.ROOT, "%032x", revision + 1);
                int request = transport.calls.size();
                transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                        boundTicket("opaque-attachment", 2, "control", scope, binding)));
                WorkHostState.PresentationKind before = state.presentationKind();
                state.setPresentationKind(target);
                assertEquals(revision, body(request).getLong("expected_revision"));
                assertEquals(before, state.presentationKind());
                assertTrue(state.isPresentationTransitionPending());
                assertEquals(Collections.singletonList(false), standard.videoBegins);
                standard.videoBegins.clear();
                transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status.replace(
                        "\"revision\":7", "\"revision\":" + ++revision)));
                standard.transportEvents.add(new String[]{"video_bound", "video"});
                controller.pollLive();
                assertEquals(target, state.presentationKind());
                assertFalse(state.isPresentationTransitionPending());
                assertEquals(scope, state.currentAttachmentIdentity().scope);
                assertEquals(revision, state.revision());
            }
        }
        // The native emergency release drops queued video and stops sound and clipboard.
        assertEquals(beforeRefusal, afterRefusal);
        assertEquals(1, standard.attachCount);
        assertEquals(0, standard.detachCount);
        controller.release();
    }

    @Test
    public void atomicFullDesktopSwitchNegotiatesVideoAndReturnsToApps() {
        String statusWithDesktop = STATUS_ACTIVE.replace("\"displays\":2",
                "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2");
        WorkTestBridge videoCapableBridge = new WorkTestBridge() {
            @Override public boolean controlChannel(@NonNull String opJson) {
                return true;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                client(), videoCapableBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(statusWithDesktop));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        videoCapableBridge.videoBegins.clear();
        videoCapableBridge.presentationModes.clear();

        // B2: Host confirms switch_presentation -> Ticket { scope: "desktop" } -> beginVideo(true).
        // UI/state MUST stay PENDING in APPS until matching verified RWBN video_bound arrives!
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":2,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"desktop\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().switchToFullDesktopDisconnectingViewers(
                Collections.emptySet(), controller.state().currentAttachmentIdentity());
        assertEquals("Full Desktop must stay pending until verified RWBN video bind",
                WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertTrue(controller.state().isPresentationTransitionPending());
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP,
                controller.state().pendingPresentationTarget());
        assertEquals(Collections.singletonList(Boolean.TRUE), videoCapableBridge.videoBegins);
        assertTrue("PresentationMode.FULLSCREEN must wait for verified video bind",
                videoCapableBridge.presentationModes.isEmpty());

        // Matching verified RWBN video_bound with videoWorkspace=true commits FULL_DESKTOP!
        videoCapableBridge.videoLive = true;
        videoCapableBridge.videoWorkspace = true;
        videoCapableBridge.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP,
                controller.state().presentationKind());
        assertFalse(controller.state().isPresentationTransitionPending());
        assertEquals(Collections.singletonList(WorkSessionBridge.PresentationMode.FULLSCREEN),
                videoCapableBridge.presentationModes);

        // Switch back to Apps -> Ticket { scope: "apps" } -> beginVideo(false) -> pending until video_bound!
        videoCapableBridge.videoBegins.clear();
        videoCapableBridge.presentationModes.clear();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":3,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"apps\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().setPresentationKind(WorkHostState.PresentationKind.APPS);
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP,
                controller.state().presentationKind());
        assertTrue(controller.state().isPresentationTransitionPending());
        assertEquals(Collections.singletonList(Boolean.FALSE), videoCapableBridge.videoBegins);

        videoCapableBridge.videoLive = true;
        videoCapableBridge.videoWorkspace = false;
        videoCapableBridge.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertFalse(controller.state().isPresentationTransitionPending());
        assertEquals(Collections.singletonList(WorkSessionBridge.PresentationMode.WINDOW),
                videoCapableBridge.presentationModes);
    }

    @Test
    public void confirmedSwitchRebindsPendingStagingAndBridgeTicketAcrossAppsAndDesktop()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String binding1 = "fee1471200c4413891d90e8c64980b17";
        String binding2 = "b59e25a0250d4c6997dc645da1169197";
        String binding3 = "0102030405060708090a0b0c0d0e0f10";
        String status = STATUS_ACTIVE
                .replace("\"files_write\":false", "\"files_write\":true")
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true,"
                        + "\"desktop_presentation\":true},\"displays\":2");
        final String[] currentScope = {"apps"};
        final String[] currentBinding = {binding1};
        NativeApiTransport dynamic = (ep, op, arg) -> {
            if ("workstation.session".equals(op)) {
                Json.Obj req = Json.parseObject(arg);
                Json.Obj action = req.optObject("action");
                if (action != null && "switch_presentation".equals(action.getString("action"))) {
                    String target = action.getString("target");
                    currentBinding[0] = "desktop".equals(target) ? binding2 : binding3;
                    currentScope[0] = target;
                    long requestId = req.getUnsignedLong("request_id");
                    return NativeApiFixtures.ok("{\"result\":\"ticket\",\"request_id\":"
                            + requestId + ",\"ticket\":{\"attachment_token\":\"opaque-attachment\","
                            + "\"generation\":2,\"role\":\"control\",\"scope\":\"" + target
                            + "\",\"resume_binding\":\"" + currentBinding[0]
                            + "\",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}");
                }
                return NativeApiFixtures.ok("{\"result\":\"ticket\",\"request_id\":1,"
                        + "\"ticket\":{\"attachment_token\":\"opaque-attachment\","
                        + "\"generation\":2,\"role\":\"control\",\"scope\":\"apps\","
                        + "\"resume_binding\":\"" + binding1 + "\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}");
            }
            return transport.request(ep, op, arg);
        };
        ComputerDetails hostPc = NativeApiFixtures.nativeHost("pc", "PC", true);
        HostEndpoint endpoint = HostEndpoint.of(hostPc, "unique", NativeApiFixtures.crypto());
        WorkTestBridge switchBridge = new WorkTestBridge() {
            @Override public boolean controlChannel(@NonNull String opJson) {
                calls.add("controlChannel");
                return true;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                new NativeApiClient(dynamic, endpoint), switchBridge, certDer, host,
                Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        controller.refresh(true);
        controller.start();
        assertEquals("apps", controller.state().currentAttachmentIdentity().scope);

        // Start one active direct download (pending map + staging file).
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\","
                        + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        NativeWorkstation.FileEntrySummary entry = controller.state().directoryEntries().get(0);
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":5,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                        + "\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        android.net.Uri safTarget = android.net.Uri.parse(
                "content://com.android.externalstorage.documents/document/primary:report.txt");
        controller.state().downloadEntry(entry, safTarget);
        assertEquals(1, switchBridge.fileBegins.size());
        java.io.File downloadStage = new java.io.File(switchBridge.fileBegins.get(0).split("\\|")[9]);
        java.nio.file.Files.write(downloadStage.toPath(), new byte[0]);
        assertTrue(downloadStage.isFile());
        assertTrue(controller.state().transfers().get(0).isInProgress());

        WorkHostState.AttachmentIdentity initial = controller.state().currentAttachmentIdentity();
        assertNotNull(initial);
        controller.state().switchToFullDesktopDisconnectingViewers(
                Collections.emptySet(), initial);
        assertEquals(1, switchBridge.applyPresentationSwitchCount);
        assertEquals("desktop", switchBridge.appliedPresentationScope);
        assertEquals(binding2, switchBridge.appliedPresentationBinding);
        WorkHostState.AttachmentIdentity desktop = controller.state().currentAttachmentIdentity();
        assertNotNull(desktop);
        assertEquals(initial.instanceId, desktop.instanceId);
        assertEquals(initial.epoch, desktop.epoch);
        assertEquals("desktop", desktop.scope);
        assertTrue("Active download staging must survive the confirmed switch",
                downloadStage.isFile());
        assertTrue("Active download state must survive the confirmed switch",
                controller.state().transfers().get(0).isInProgress());

        // Matching video bind commits Desktop, then the active download pauses.
        switchBridge.videoLive = true;
        switchBridge.videoWorkspace = true;
        switchBridge.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.FULL_DESKTOP,
                controller.state().presentationKind());
        switchBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.txt", "download", "resumable", 0, 3, null));
        controller.pollLive();
        assertFalse(controller.state().transfers().get(0).isInProgress());
        assertTrue(downloadStage.isFile());

        // Hold one pending clipboard upload because its route is not live yet, then switch back
        // to Apps and verify its staging and the paused download staging both survive.
        switchBridge.clipboardFilesWriteLive = false;
        java.io.File pendingUpload = java.io.File.createTempFile("switch-pending", ".part",
                app.getCacheDir());
        assertTrue(controller.state().sendClipboardFile("pending.txt", 3, sha,
                pendingUpload.getAbsolutePath(), controller.state().currentAttachmentIdentity()));
        assertTrue(pendingUpload.isFile());
        assertTrue(switchBridge.clipboardFileBegins.isEmpty());
        controller.state().setPresentationKind(WorkHostState.PresentationKind.APPS);
        assertEquals(2, switchBridge.applyPresentationSwitchCount);
        assertEquals("apps", switchBridge.appliedPresentationScope);
        assertEquals(binding3, switchBridge.appliedPresentationBinding);
        WorkHostState.AttachmentIdentity apps = controller.state().currentAttachmentIdentity();
        assertNotNull(apps);
        assertEquals(initial.epoch, apps.epoch);
        assertEquals("apps", apps.scope);
        assertTrue("Paused download staging must survive the confirmed switch",
                downloadStage.isFile());
        assertTrue("Pending clipboard upload staging must survive the confirmed switch",
                pendingUpload.isFile());

        // Rebind the pending clipboard upload route: queued staging must still dispatch and
        // survive under the new identity instead of being deleted as stale.
        switchBridge.clipboardFilesWriteLive = true;
        controller.pollLive();
        assertEquals(1, switchBridge.clipboardFileBegins.size());
        assertTrue(pendingUpload.isFile());

        // A terminal event for the paused download still finds its rebound pending map entry,
        // deletes only that owned staging and projects the cancellation.
        switchBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.txt", "download", "cancelled", 0, 3, null));
        controller.pollLive();
        assertFalse("Cancelled download staging must be deleted via the rebound map",
                downloadStage.exists());
        assertTrue("The still-active clipboard upload staging must remain",
                pendingUpload.isFile());
        // Cleanup owned upload staging through its own cancel event.
        switchBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                2L, "pending.txt", "upload", "cancelled", 0, 3, null));
        controller.pollLive();
        assertFalse(pendingUpload.exists());
        controller.release();
    }

    @Test
    public void fullDesktopRefusalFallbackAndAudienceDriftKeepAppsAndReconcileHostScope() {
        String statusWithDesktop = STATUS_ACTIVE.replace("\"displays\":2",
                "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2");
        WorkTestBridge videoCapableBridge = new WorkTestBridge() {
            @Override public boolean controlChannel(@NonNull String opJson) {
                return true;
            }
        };
        WorkSessionController controller = controllerEchoingSwitchRequestIds(videoCapableBridge);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(statusWithDesktop));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        videoCapableBridge.presentationModes.clear();

        // 1. Captured viewer audience drift refuses locally and refreshes viewers (no switch_presentation!).
        transport.reply("pc", "workstation.viewers", NativeApiFixtures.ok(
                "{\"revision\":8,\"generation\":2,\"request_id\":2,\"viewers\":["
                        + "{\"device_id\":\"tablet-1\",\"device_name\":\"Tablet\",\"visit\":10,"
                        + "\"scope\":\"apps\",\"active\":true}]}"));
        controller.state().refreshViewers();
        java.util.Set<String> capturedAudience = controller.state().captureViewerAudienceSnapshot();
        transport.reply("pc", "workstation.viewers", NativeApiFixtures.ok(
                "{\"revision\":9,\"generation\":2,\"request_id\":3,\"viewers\":["
                        + "{\"device_id\":\"tablet-1\",\"device_name\":\"Tablet\",\"visit\":10,"
                        + "\"scope\":\"apps\",\"active\":true},"
                        + "{\"device_id\":\"phone-2\",\"device_name\":\"Phone\",\"visit\":11,"
                        + "\"scope\":\"apps\",\"active\":true}]}"));
        controller.state().refreshViewers();

        int callsBeforeDrift = transport.calls.size();
        transport.reply("pc", "workstation.viewers", NativeApiFixtures.ok(
                "{\"revision\":9,\"generation\":2,\"request_id\":4,\"viewers\":["
                        + "{\"device_id\":\"tablet-1\",\"device_name\":\"Tablet\",\"visit\":10,"
                        + "\"scope\":\"apps\",\"active\":true},"
                        + "{\"device_id\":\"phone-2\",\"device_name\":\"Phone\",\"visit\":11,"
                        + "\"scope\":\"apps\",\"active\":true}]}"));
        controller.state().switchToFullDesktopDisconnectingViewers(
                capturedAudience, controller.state().currentAttachmentIdentity());
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertFalse(controller.state().isPresentationTransitionPending());
        assertEquals("Audience drift must refresh viewers instead of submitting switch_presentation",
                "pc|workstation.viewers", transport.calls.get(callsBeforeDrift));
        assertFalse(transport.calls.subList(callsBeforeDrift, transport.calls.size())
                .contains("pc|workstation.session"));

        int callsBeforeReauthDrift = transport.calls.size();
        transport.reply("pc", "workstation.viewers", NativeApiFixtures.ok(
                "{\"revision\":9,\"generation\":2,\"request_id\":5,\"viewers\":[]}"));
        controller.state().switchToFullDesktopReauthorizingViewers(
                Collections.singletonList(10L), controller.state().currentAttachmentIdentity());
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertFalse(transport.calls.subList(callsBeforeReauthDrift, transport.calls.size())
                .contains("pc|workstation.session"));

        // 2. Video bind refusal ("refused", "video") refreshes post-switch revision, reconciles host
        // scope back to apps using that fresh revision, and returns to APPS.
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":2,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"desktop\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().switchToFullDesktopDisconnectingViewers(
                Collections.emptySet(), controller.state().currentAttachmentIdentity());
        assertTrue(controller.state().isPresentationTransitionPending());

        int callsBeforeRefusal = transport.calls.size();
        // Host incremented revision to 10 when switching to desktop!
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                STATUS_ACTIVE.replace("\"revision\":7", "\"revision\":10")
                        .replace("\"displays\":2", "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2")));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":3,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"apps\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        videoCapableBridge.transportEvents.add(new String[]{"refused", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertFalse(controller.state().isPresentationTransitionPending());
        assertTrue("Refused video bind must never enter FULLSCREEN",
                videoCapableBridge.presentationModes.isEmpty());
        assertEquals("pc|workstation.status", transport.calls.get(callsBeforeRefusal));
        assertEquals("pc|workstation.session", transport.calls.get(callsBeforeRefusal + 1));
        assertEquals(10L, body(callsBeforeRefusal + 1).getLong("expected_revision"));
        assertEquals("apps",
                body(callsBeforeRefusal + 1).getObject("action").getString("target"));

        // 3. Fallback to standard video (video_bound with videoWorkspace=false) keeps APPS and reconciles!
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":4,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"desktop\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().switchToFullDesktopDisconnectingViewers(
                Collections.emptySet(), controller.state().currentAttachmentIdentity());
        assertTrue(controller.state().isPresentationTransitionPending());

        int callsBeforeFallback = transport.calls.size();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                STATUS_ACTIVE.replace("\"revision\":7", "\"revision\":12")
                        .replace("\"displays\":2", "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2")));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":5,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"apps\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        videoCapableBridge.videoLive = true;
        videoCapableBridge.videoWorkspace = false;
        videoCapableBridge.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        assertFalse(controller.state().isPresentationTransitionPending());
        assertTrue("Standard video fallback must never enter FULLSCREEN",
                videoCapableBridge.presentationModes.isEmpty());
        assertEquals("pc|workstation.status", transport.calls.get(callsBeforeFallback));
        assertEquals("pc|workstation.session", transport.calls.get(callsBeforeFallback + 1));
        assertEquals(12L, body(callsBeforeFallback + 1).getLong("expected_revision"));
        assertEquals("apps",
                body(callsBeforeFallback + 1).getObject("action").getString("target"));

        // 4. If host refuses rollback to Apps, Android MUST NOT lie and claim Apps while host stays Desktop!
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":6,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"desktop\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().switchToFullDesktopDisconnectingViewers(
                Collections.emptySet(), controller.state().currentAttachmentIdentity());
        assertTrue(controller.state().isPresentationTransitionPending());
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                STATUS_ACTIVE.replace("\"revision\":7", "\"revision\":14")
                        .replace("\"generation\":2", "\"generation\":99")
                        .replace("\"displays\":2", "\"capabilities\":{\"desktop_presentation\":true},\"displays\":2")));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"refused\",\"request_id\":7,\"reason\":\"not_permitted\","
                        + "\"message\":\"Cannot revert desktop right now.\"}"));
        videoCapableBridge.transportEvents.add(new String[]{"refused", "video"});
        controller.pollLive();
        assertEquals("Failed rollback must keep FULL_DESKTOP honestly instead of lying Apps",
                WorkHostState.PresentationKind.FULL_DESKTOP, controller.state().presentationKind());
        assertEquals("Failed rollback must NEVER overwrite active attachment generation",
                2L, controller.state().generation());
        assertNotNull(controller.state().lastError());
        assertTrue(controller.state().lastError().contains("Cannot revert desktop right now."));

        // 5. Return to Apps, then verify HTTP 403 during rollback status read aborts reconciliation
        // AND revokes the attachment identity immediately!
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":8,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"apps\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().setPresentationKind(WorkHostState.PresentationKind.APPS);
        videoCapableBridge.videoLive = true;
        videoCapableBridge.videoWorkspace = false;
        videoCapableBridge.transportEvents.add(new String[]{"video_bound", "video"});
        controller.pollLive();
        assertEquals(WorkHostState.PresentationKind.APPS, controller.state().presentationKind());
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":9,\"ticket\":{"
                        + "\"attachment_token\":\"opaque-attachment\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"desktop\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.state().switchToFullDesktopDisconnectingViewers(
                Collections.emptySet(), controller.state().currentAttachmentIdentity());
        assertTrue(controller.state().isPresentationTransitionPending());
        WorkHostState.AttachmentIdentity desktopIdentity =
                controller.state().currentAttachmentIdentity();
        assertNotNull(desktopIdentity);
        int callsBefore403 = transport.calls.size();
        transport.reply("pc", "workstation.status", "{\"error\":{\"kind\":\"status\","
                + "\"message\":\"Work grant revoked during rollback.\",\"http_status\":403,"
                + "\"code\":\"permission_required\"}}");
        videoCapableBridge.transportEvents.add(new String[]{"refused", "video"});
        controller.pollLive();
        assertEquals("Rollback status 403 must abort before calling workstation.session",
                callsBefore403 + 1, transport.calls.size());
        assertEquals("pc|workstation.status", transport.calls.get(callsBefore403));
        assertFalse("Rollback status 403 must revoke AttachmentIdentity immediately",
                controller.state().matchesAttachment(desktopIdentity));
        assertNull("Rollback status 403 must clear lastTicket",
                controller.state().lastTicket());
        assertFalse(controller.state().hasAttachment());
    }

    @Test
    public void pauseBlocksMediaResyncPresentationRestartAndPostedRenderUnblankUntilResume() {
        host.context = RuntimeEnvironment.getApplication();
        WorkSurfaceHost primarySurface = new WorkSurfaceHost(RuntimeEnvironment.getApplication());
        RecordingHost surfaceHost = new RecordingHost();
        surfaceHost.primarySurfaceHost = primarySurface;
        surfaceHost.context = RuntimeEnvironment.getApplication();
        List<Runnable> deferredMain = new ArrayList<>();
        WorkVideoDecoder decoder = new WorkVideoDecoder(() -> new WorkVideoDecoder.CodecSink() {
            final java.util.ArrayDeque<Long> ready = new java.util.ArrayDeque<>();
            @Override public void configure(@NonNull String mime, int width, int height,
                    @NonNull android.view.Surface surface, @NonNull byte[] au, int off, int len) { }
            @Override public boolean queueAccessUnit(@NonNull byte[] data, int off, int len,
                    long pts, boolean key) {
                ready.addLast(pts);
                return true;
            }
            @Override public boolean drainOutput(@NonNull java.util.function.LongConsumer cb) {
                while (!ready.isEmpty()) cb.accept(ready.removeFirst());
                return true;
            }
            @Override public void release() { ready.clear(); }
        }, null);
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, surfaceHost, Runnable::run, deferredMain::add,
                decoder, new WorkAudioPlayer(), null);

        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();

        decoder.setSurface(0L, new android.view.Surface(new android.graphics.SurfaceTexture(0)));
        byte[] idr = "idr".getBytes(StandardCharsets.UTF_8);
        // Decode queues main-thread unblank callback; pause BEFORE main executes it!
        decoder.decode(new WorkVideoDecoder.Frame(101L, 7L, "h264", 1280, 720, 1000L, true,
                1L, 1, idr.clone(), 0, idr.length));
        controller.onPause();
        assertTrue(controller.isPaused());
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertTrue("Already-posted render callback must NEVER unblank while paused",
                primarySurface.isBlanked());

        // Polling while paused must NOT renegotiate video or resync media.
        int videoBeginsBefore = bridge.videoBegins.size();
        controller.pollLive();
        assertEquals(videoBeginsBefore, bridge.videoBegins.size());

        // After resume, a fresh frame confirms and unblanks normally.
        controller.onResume();
        assertFalse(controller.isPaused());
        decoder.decode(new WorkVideoDecoder.Frame(101L, 7L, "h264", 1280, 720, 2000L, true,
                2L, 2, idr.clone(), 0, idr.length));
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertFalse("Fresh frame after resume must unblank normally", primarySurface.isBlanked());

        // Another window comes. Until its picture shows, a tap still names the one that was tapped.
        decoder.decode(new WorkVideoDecoder.Frame(102L, 8L, "h264", 640, 480, 3000L, true,
                1L, 3, idr.clone(), 0, idr.length));
        deferredMain.remove(0).run();
        assertTrue(primarySurface.isBlanked());
        assertEquals(101L, controller.inputRouter().surfaceId());
        assertEquals(7L, controller.inputRouter().surfaceIncarnation());
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertFalse(primarySurface.isBlanked());
        assertEquals(102L, controller.inputRouter().surfaceId());
    }

    @Test
    public void attachmentIdentityGuardsSafWriteClipboardOfferAndDistinctControllers()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        org.robolectric.Robolectric.buildContentProvider(WorkFileStoreTest.VerifiedFileProvider.class)
                .create("com.limelight.test.b4");
        java.io.File dest = java.io.File.createTempFile("b4-saf-dest", ".bin", app.getCacheDir());
        WorkFileStoreTest.VerifiedFileProvider.destination = dest;

        // 1. Distinct controllers with identical tickets produce non-equal AttachmentIdentity.
        WorkSessionController c1 = controller();
        WorkSessionController c2 = new WorkSessionController(client(), new WorkTestBridge(),
                certDer, new RecordingHost(), Runnable::run, Runnable::run);
        attachSession(c1);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        c2.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        c2.start();
        assertFalse(c1.state().currentAttachmentIdentity().equals(
                c2.state().currentAttachmentIdentity()));

        // 2. Queued SAF write must NOT execute after attachment changes!
        List<Runnable> deferredWorker = new ArrayList<>();
        List<Runnable> deferredMain = new ArrayList<>();
        WorkTestBridge b4Bridge = new WorkTestBridge();
        RecordingHost b4Host = new RecordingHost();
        b4Host.context = app;
        WorkSessionController b4 = new WorkSessionController(client(), b4Bridge, certDer, b4Host,
                deferredWorker::add, deferredMain::add);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},\"displays\":2")));
        b4.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        b4.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();

        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        android.net.Uri safUri = android.net.Uri.parse("content://com.limelight.test.b4/doc/1");
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        b4.state().refreshShares();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                        + "\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        b4.state().openShare(b4.state().shares().get(0));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"report.txt\",\"is_dir\":false,"
                        + "\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        NativeWorkstation.FileEntrySummary entry = b4.state().directoryEntries().get(0);
        b4.state().downloadEntry(entry, safUri);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();

        // Populate staging file and emit "done", queueing SAF write onto deferredWorker.
        String stagePath = b4Bridge.fileBegins.get(0).split("\\|")[9];
        java.nio.file.Files.write(new java.io.File(stagePath).toPath(),
                "hello".getBytes(StandardCharsets.UTF_8));
        b4Bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.txt", "download", "done", 5, 5, null));
        b4.pollLive();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertEquals(1, deferredWorker.size());
        Runnable safWriteTask = deferredWorker.remove(0);

        // Detach/change attachment BEFORE worker executes the SAF write!
        b4.state().markTransportLost();
        safWriteTask.run();
        assertEquals("Stale attachment SAF write must never write bytes", 0L, dest.length());

        // 3. Posted clipboard offer from attachment A is dropped after attachment changes to B!
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        b4.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        b4Bridge.incomingClipboardFileOffers.add(new WorkSessionBridge.ClipboardFileOffer(
                9L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                        3L, 44L, 2L, 128L, sha, "stale-offer.txt"))));
        b4.pollLive();
        assertFalse(deferredMain.isEmpty());
        // Change attachment BEFORE deferredMain delivers the offer!
        b4.state().markTransportLost();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        b4.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        assertTrue("Clipboard file offer from attachment A must be dropped on attachment B",
                b4.state().fileOffers().isEmpty());
        dest.delete();
    }

    @Test
    public void clipboardFileSafTransferSurvivesRealPauseFocusLossAndResumeRoundTrip()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        final List<String> clipOps = new ArrayList<>();
        final List<Runnable> deferredWorker = new ArrayList<>();
        WorkTestBridge dynamicBridge = new WorkTestBridge() {
            {
                clipboardFilesReadLive = false;
                clipboardFilesWriteLive = false;
                releaseInputResetsClipboard = true;
            }
            @Override public boolean controlChannel(@NonNull String opJson) {
                clipOps.add(opJson);
                if (opJson.contains("\"op\":\"begin_clipboard\"")) {
                    boolean r = opJson.contains("\"read\":true");
                    boolean w = opJson.contains("\"write\":true");
                    boolean fr = opJson.contains("\"files_read\":true");
                    boolean fw = opJson.contains("\"files_write\":true");
                    // Enforce the exact real RWBN clipboard wire mask (work_bind.rs:102-109).
                    assertTrue("RWBN requires (read || write): " + opJson, r || w);
                    assertTrue("RWBN requires (files_read => read): " + opJson, !fr || r);
                    assertTrue("RWBN requires (files_write => write): " + opJson, !fw || w);
                    clipboardFilesReadLive = fr;
                    clipboardFilesWriteLive = fw;
                } else if (opJson.contains("\"op\":\"stop_clipboard\"")) {
                    clipboardFilesReadLive = false;
                    clipboardFilesWriteLive = false;
                }
                return true;
            }
        };
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String status = STATUS_ACTIVE
                .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                .replace("\"files_write\":false", "\"files_write\":true")
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},\"displays\":2");
        WorkSessionController controller = new WorkSessionController(
                client(), dynamicBridge, certDer, host, deferredWorker::add, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        controller.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue("H3 fixture must enable host files_download capability",
                controller.state().supportsFilesDownload());
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();

        // H3: Disable BOTH text clipboard directions! Clipboard file routes MUST still stay alive
        // through SAF focus-loss/gain, upload announcement, and negotiation without manual overrides.
        controller.state().setClipboardReadEnabled(false);
        controller.state().setClipboardWriteEnabled(false);
        assertFalse(controller.state().clipboardReadEnabled());
        assertFalse(controller.state().clipboardWriteEnabled());

        // Receive inbound clipboard offer.
        dynamicBridge.incomingClipboardFileOffers.add(new WorkSessionBridge.ClipboardFileOffer(
                5L, Collections.singletonList(new WorkSessionBridge.ClipboardFileEntry(
                        3L, 44L, 2L, 128L, sha, "clip.txt"))));
        controller.pollLive();
        WorkHostState.FileOffer offer = controller.state().fileOffers().get(0);

        // Real SAF picker opens: activity loses window focus & pauses -> releaseInput resets clipboard!
        controller.onFocusLost();
        controller.onPause();
        assertTrue(controller.state().isInputReleased());
        assertFalse(dynamicBridge.isClipboardFilesReadLive());

        // SAF returns while still paused/released -> queued cleanly instead of failing!
        android.net.Uri safTarget = android.net.Uri.parse(
                "content://com.android.externalstorage.documents/document/primary:clip.txt");
        assertTrue(controller.state().acceptFileOffer(offer.id, true, safTarget));
        assertTrue("Must wait for focus/resume and clipboard route rebind before kind 7",
                dynamicBridge.clipboardFileBegins.isEmpty());

        // Real resume + focus gain restores input & negotiates clipboard-files route automatically
        // (ZERO manual dynamicBridge.clipboardFilesReadLive overrides!).
        clipOps.clear();
        controller.onResume();
        controller.onFocusGained();
        assertFalse(controller.state().isInputReleased());
        controller.pollLive();
        assertTrue("Clipboard-file download must stay requested with text clipboard off",
                dynamicBridge.isClipboardFilesReadLive());
        assertFalse("Must NEVER send stop_clipboard while clipboard download is negotiating",
                clipOps.contains("{\"op\":\"stop_clipboard\"}"));
        assertEquals(1, dynamicBridge.clipboardFileBegins.size());
        assertTrue(dynamicBridge.clipboardFileBegins.get(0)
                .contains("|download|3|44|2|44|128|" + sha + "|"));

        // Retire transfer #1 -> once no clipboard file transfer is active and text clipboard is off,
        // stop_clipboard runs cleanly on pollLive().
        dynamicBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "clip.txt", "download", "cancelled", 0, 128, null));
        controller.pollLive();
        assertFalse(dynamicBridge.isClipboardFilesReadLive());

        // Exercise clipboard-file UPLOAD across pause + focus loss with text clipboard OFF and
        // deferred worker (so state.applyFileEvent("negotiating") triggers syncLiveMediaGrants()
        // BEFORE copyClipboardFiles/beginClipboardFile execute!).
        controller.onFocusLost();
        controller.onPause();
        assertFalse(dynamicBridge.isClipboardFilesWriteLive());
        java.io.File upTmp = java.io.File.createTempFile("clip-up-h3", ".part", app.getCacheDir());
        assertTrue(controller.state().sendClipboardFile("out.txt", 3, sha, upTmp.getAbsolutePath(),
                controller.state().currentAttachmentIdentity()));
        assertEquals(1, dynamicBridge.clipboardFileBegins.size());

        clipOps.clear();
        controller.onResume();
        controller.onFocusGained();
        controller.pollLive();
        assertTrue("Clipboard-file upload route MUST remain live while worker negotiates",
                dynamicBridge.isClipboardFilesWriteLive());
        assertFalse("Must NEVER send stop_clipboard before copyClipboardFiles/beginClipboardFile run",
                clipOps.contains("{\"op\":\"stop_clipboard\"}"));
        assertFalse("Upload announcement/negotiation must be queued on worker",
                deferredWorker.isEmpty());
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue("Clipboard-file upload route MUST remain live while transfer is negotiating",
                dynamicBridge.isClipboardFilesWriteLive());
        assertFalse("Must NEVER send stop_clipboard during upload announcement/negotiation",
                clipOps.contains("{\"op\":\"stop_clipboard\"}"));
        assertEquals(1, dynamicBridge.copiedClipboardFiles.size());
        assertEquals(2, dynamicBridge.clipboardFileBegins.size());
        assertTrue(dynamicBridge.clipboardFileBegins.get(1)
                .contains("|upload|1|2|1|1|3|" + sha + "|"));
        upTmp.delete();
    }

    @Test
    public void postReconnectResumableDownloadRebindsPublishesAdoptedFdAndSyncRejectionClearsNegotiating()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        org.robolectric.Robolectric.buildContentProvider(WorkFileStoreTest.VerifiedFileProvider.class)
                .create("com.limelight.test.h4");
        java.io.File dest = java.io.File.createTempFile("h4-saf-dest", ".bin", app.getCacheDir());
        WorkFileStoreTest.VerifiedFileProvider.destination = dest;

        bridge.reconnectSupported = true;
        bridge.reconnectResult = true;
        bridge.requireCommittedDownloadFd = true;
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},\"displays\":2")));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();

        byte[] payload = "resumed-workstation-download-payload".getBytes(StandardCharsets.UTF_8);
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        android.net.Uri safUri = android.net.Uri.parse("content://com.limelight.test.h4/doc/1");
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":["
                        + "{\"entry_id\":55,\"name\":\"report.bin\",\"is_dir\":false,"
                        + "\"size\":" + payload.length + ",\"version\":4,\"sha256\":\"" + sha + "\"},"
                        + "{\"entry_id\":56,\"name\":\"other.bin\",\"is_dir\":false,"
                        + "\"size\":" + payload.length + ",\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        NativeWorkstation.FileEntrySummary entry = controller.state().directoryEntries().get(0);
        NativeWorkstation.FileEntrySummary entry2 = controller.state().directoryEntries().get(1);
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"report.bin\",\"is_dir\":false,"
                        + "\"size\":" + payload.length + ",\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(entry, safUri);
        assertEquals(1, bridge.fileBegins.size());

        // Download becomes resumable when transport disconnects (real connection_lost event path).
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.bin", "download", "resumable", 12, payload.length, null));
        bridge.connected = false;
        bridge.transportEvents.add(new String[]{"connection_lost", null});
        controller.pollLive();
        assertTrue(controller.state().isDetached());

        // Reconnect on the SAME generation (generation 2, fresh attachment token).
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":5,\"ticket\":{"
                        + "\"attachment_token\":\"reconnected-token\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"e3f9c2a1b6d548e0\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.resume();
        assertTrue(controller.isConnected());

        // H4: Synchronous resume rejection MUST clear negotiating state immediately!
        bridge.beginResumeFileResult = false;
        controller.state().resumeTransfer("1", true);
        assertEquals("Synchronous rejection must never leave transfer stuck negotiating",
                "resumable", controller.state().transfers().get(0).state);

        // Now accept resume -> rebinds PendingDownload -> completion adopts verified fd -> publishes SAF!
        bridge.beginResumeFileResult = true;
        controller.state().resumeTransfer("1", true);
        assertEquals(2, bridge.resumedFiles.size());
        java.io.File committedBacking = java.io.File.createTempFile("h4-committed", ".part",
                app.getCacheDir());
        java.nio.file.Files.write(committedBacking.toPath(), payload);
        // Delete original staging path to PROVE H10 reads strictly from adopted native fd, never reopening path!
        String origStagePath = bridge.fileBegins.get(0).split("\\|")[9];
        new java.io.File(origStagePath).delete();
        final int[] adoptedRawFd = {-1};
        controller.setFdAdopterForTest(rawFd -> {
            adoptedRawFd[0] = rawFd;
            try {
                return android.os.ParcelFileDescriptor.open(
                        committedBacking, android.os.ParcelFileDescriptor.MODE_READ_ONLY);
            } catch (java.io.FileNotFoundException e) {
                return null;
            }
        });
        bridge.committedDownloadFd = 99;
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.bin", "download", "done", payload.length, payload.length, null));
        controller.pollLive();

        assertEquals(99, adoptedRawFd[0]);
        assertEquals(payload.length, dest.length());
        assertEquals(new String(payload, StandardCharsets.UTF_8),
                new String(java.nio.file.Files.readAllBytes(dest.toPath()), StandardCharsets.UTF_8));
        assertEquals("done", controller.state().transfers().get(0).state);

        // Different-generation reconnect must NEVER rebind an older generation's pending download.
        java.io.File dest2 = java.io.File.createTempFile("h4-saf-dest2", ".bin", app.getCacheDir());
        WorkFileStoreTest.VerifiedFileProvider.destination = dest2;
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":6,\"generation\":2,\"request_id\":6,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":56,\"name\":\"other.bin\",\"is_dir\":false,"
                        + "\"size\":" + payload.length + ",\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(entry2, safUri);
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                2L, "other.bin", "download", "resumable", 4, payload.length, null));
        bridge.connected = false;
        bridge.transportEvents.add(new String[]{"connection_lost", null});
        controller.pollLive();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":7,\"ticket\":{"
                        + "\"attachment_token\":\"new-gen-token\",\"generation\":3,"
                        + "\"role\":\"control\",\"scope\":\"e3f9c2a1b6d548e0\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.resume();
        int resumedBefore = bridge.resumedFiles.size();
        controller.state().resumeTransfer("2", true);
        assertEquals("Different generation must refuse rebinding prior generation's download",
                resumedBefore, bridge.resumedFiles.size());
        assertEquals(0L, dest2.length());

        dest.delete();
        dest2.delete();
        committedBacking.delete();
    }

    @Test
    public void lateAttachCleanupAfterReleaseAndOffMainUploadNegotiation() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;

        // 1. H9: Late attach after release() shuts down transportExecutor runs synchronous fallback
        // cleanup without throwing RejectedExecutionException.
        List<Runnable> deferredMain = new ArrayList<>();
        WorkTestBridge shutdownBridge = new WorkTestBridge();
        WorkSessionController releasing = new WorkSessionController(
                client(), shutdownBridge, certDer, host, Runnable::run, deferredMain::add);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        releasing.refresh(true);
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        releasing.start();
        // Run WorkHostState's ticket delivery -> starts bridge.attach() -> queues completeAttach onto deferredMain!
        assertEquals(1, deferredMain.size());
        deferredMain.remove(0).run();
        assertEquals(1, shutdownBridge.attachCount);
        assertFalse("completeAttach must be queued on deferredMain", deferredMain.isEmpty());
        releasing.release(); // marks released and shuts down executors BEFORE completeAttach runs!
        int detachesBefore = shutdownBridge.detachCount;
        while (!deferredMain.isEmpty()) deferredMain.remove(0).run(); // must not throw!
        assertTrue("Late completeAttach after release() must still detach bridge cleanly",
                shutdownBridge.detachCount > detachesBefore);

        // 2. H9: Direct and clipboard upload negotiation execute on background worker, never UI thread.
        java.util.concurrent.ExecutorService bgWorker =
                java.util.concurrent.Executors.newSingleThreadExecutor(r -> new Thread(r, "work-bg-worker"));
        try {
            WorkTestBridge bgBridge = new WorkTestBridge();
            WorkSessionController bg = new WorkSessionController(
                    client(), bgBridge, certDer, host, bgWorker, Runnable::run);
            String statusWrite = STATUS_ACTIVE
                    .replace("\"clipboard_write\":false", "\"clipboard_write\":true")
                    .replace("\"files_write\":false", "\"files_write\":true");
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(statusWrite));
            bg.refresh(true);
            bgWorker.submit(() -> { }).get();
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            bg.start();
            bgWorker.submit(() -> { }).get();
            String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            java.io.File stage = java.io.File.createTempFile("h9-up", ".part", app.getCacheDir());
            transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                    "{\"revision\":8,\"generation\":2,\"request_id\":9,\"policy_revision\":9,"
                            + "\"upload\":{\"share_id\":7,\"source_id\":11,\"destination_id\":12,"
                            + "\"version\":6,\"policy_revision\":9}}"));
            bg.state().prepareUpload(7, null, "up.txt", 3, sha, stage.getAbsolutePath());
            // Drain both HTTP prepare_upload and the chained startUpload worker task.
            bgWorker.submit(() -> { }).get();
            bgWorker.submit(() -> { }).get();
            assertEquals("Direct upload negotiation must run on background worker",
                    "work-bg-worker", bgBridge.lastDirectFileThread);

            // Retire upload #1 so the single-active-transfer gate allows clipboard upload #2.
            bg.state().applyFileEvent(new WorkSessionBridge.FileEvent(
                    1L, "up.txt", "upload", "done", 3, 3, null));
            java.io.File clipStage = java.io.File.createTempFile("h9-clip-up", ".part",
                    app.getCacheDir());
            bg.state().sendClipboardFile("clip.txt", 3, sha, clipStage.getAbsolutePath(),
                    bg.state().currentAttachmentIdentity());
            bgWorker.submit(() -> { }).get();
            bgWorker.submit(() -> { }).get();
            assertEquals("Clipboard upload negotiation must run on background worker",
                    "work-bg-worker", bgBridge.lastClipboardFileThread);
            stage.delete();
            clipStage.delete();
        } finally {
            bgWorker.shutdownNow();
        }
    }

    @Test
    public void windowFocusGainRestoresAutomaticFocusLossButPreservesManualInputRelease() {
        final List<String> ops = new ArrayList<>();
        WorkTestBridge mediaBridge = new WorkTestBridge() {
            @Override public boolean controlChannel(@NonNull String opJson) {
                ops.add(opJson);
                return true;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                client(), mediaBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertFalse(controller.state().isInputReleased());

        // (a) Automatic transient/SAF focus loss -> focus gain restores input & media cleanly.
        controller.onFocusLost();
        assertTrue(controller.state().isInputReleased());
        ops.clear();
        controller.onFocusGained();
        assertFalse("Automatic focus-loss pause must restore on focus gain",
                controller.state().isInputReleased());
        assertTrue("Media/clipboard routing must resume on focus gain",
                ops.stream().anyMatch(o -> o.contains("begin_clipboard") || o.contains("begin_audio")));

        // Automatic SAF focus loss + pause -> resume + focus gain restores input & media cleanly.
        controller.onFocusLost();
        controller.onPause();
        assertTrue(controller.state().isInputReleased());
        ops.clear();
        controller.onResume();
        controller.onFocusGained();
        assertFalse("SAF focus loss + pause must restore cleanly on resume + focus gain",
                controller.state().isInputReleased());
        assertTrue(ops.stream().anyMatch(o -> o.contains("begin_clipboard") || o.contains("begin_audio")));

        // (b) Intentional manual release via controller.releaseLocalInput() MUST stay released!
        controller.releaseLocalInput();
        assertTrue(controller.state().isInputReleased());
        controller.onFocusLost();
        controller.onFocusGained();
        assertTrue("Manual input release MUST stay released across focus loss/gain",
                controller.state().isInputReleased());
        controller.onPause();
        controller.onResume();
        controller.onFocusGained();
        assertTrue("Manual input release MUST stay released across pause/resume/focus gain",
                controller.state().isInputReleased());

        // Explicit takeInput() restores control.
        controller.takeInput();
        assertFalse(controller.state().isInputReleased());

        // Intentional manual release via toolbar (state.releaseLocalInput()) MUST ALSO stay released!
        controller.state().releaseLocalInput();
        assertTrue(controller.state().isInputReleased());
        controller.onFocusLost();
        controller.onFocusGained();
        assertTrue("Toolbar manual input release MUST stay released across focus gain",
                controller.state().isInputReleased());
    }

    @Test
    public void definitiveStatusRevocationInvalidatesAttachmentIdentityAndBlocksQueuedSafWrite()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        org.robolectric.Robolectric.buildContentProvider(WorkFileStoreTest.VerifiedFileProvider.class)
                .create("com.limelight.test.b4rev");
        java.io.File dest = java.io.File.createTempFile("b4-rev-dest", ".bin", app.getCacheDir());
        WorkFileStoreTest.VerifiedFileProvider.destination = dest;

        List<Runnable> deferredWorker = new ArrayList<>();
        WorkTestBridge revBridge = new WorkTestBridge();
        RecordingHost revHost = new RecordingHost();
        revHost.context = app;
        WorkSessionController controller = new WorkSessionController(
                client(), revBridge, certDer, revHost, deferredWorker::add, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},\"displays\":2")));
        controller.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();

        WorkHostState.AttachmentIdentity beforeRevocation =
                controller.state().currentAttachmentIdentity();
        assertNotNull(beforeRevocation);
        assertTrue(controller.state().matchesAttachment(beforeRevocation));

        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        android.net.Uri safUri = android.net.Uri.parse("content://com.limelight.test.b4rev/doc/1");
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"secret.txt\",\"is_dir\":false,"
                        + "\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"secret.txt\",\"is_dir\":false,"
                        + "\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(0), safUri);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();

        // Native emits "done" -> transfer stays "finishing" and queues SAF write on worker.
        String stagePath = revBridge.fileBegins.get(0).split("\\|")[9];
        java.nio.file.Files.write(new java.io.File(stagePath).toPath(),
                "hello".getBytes(StandardCharsets.UTF_8));
        revBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "secret.txt", "download", "done", 5, 5, null));
        controller.pollLive();
        assertEquals("finishing", controller.state().transfers().get(0).state);
        assertEquals(1, deferredWorker.size());
        Runnable queuedSafWrite = deferredWorker.remove(0);

        // Definitive status revocation (phase -> ended) detaches bridge AND immediately invalidates
        // AttachmentIdentity BEFORE the already-queued worker SAF write executes!
        String revokedStatus = STATUS_ACTIVE
                .replace("\"revision\":7", "\"revision\":8")
                .replace("\"phase\":\"active\"", "\"phase\":\"ended\"")
                .replace("\"ready\":true", "\"ready\":false");
        controller.applyStatusJson(Json.parseObject(revokedStatus));
        assertFalse(revBridge.isConnected());
        assertNull("Definitive status revocation MUST invalidate AttachmentIdentity immediately",
                controller.state().currentAttachmentIdentity());
        assertFalse(controller.state().matchesAttachment(beforeRevocation));

        // Already-queued SAF write MUST see invalidated identity, write 0 bytes, and NEVER mark done!
        queuedSafWrite.run();
        assertEquals("Revoked attachment SAF write MUST write 0 bytes", 0L, dest.length());
        assertFalse("Revoked transfer must NEVER transition to done",
                "done".equals(controller.state().transfers().get(0).state));
        dest.delete();
    }

    @Test
    public void pollTickOffMainTransportLossPreservesAndAppliesDrainedResumableFileEvents()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        WorkTestBridge pollLossBridge = new WorkTestBridge() {
            boolean dropOnSecondaryPoll;
            @Override public String pollTransportEvent() {
                if (dropOnSecondaryPoll) {
                    dropOnSecondaryPoll = false;
                    connected = false;
                    lastTransportService = null;
                    return "connection_lost";
                }
                return super.pollTransportEvent();
            }
        };
        pollLossBridge.reconnectSupported = true;
        pollLossBridge.reconnectResult = true;
        WorkSessionController controller = new WorkSessionController(
                client(), pollLossBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},\"displays\":2")));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();

        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        android.net.Uri safUri = android.net.Uri.parse("content://com.limelight.test.h4poll/doc/1");
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"big.bin\",\"is_dir\":false,"
                        + "\"size\":36,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"big.bin\",\"is_dir\":false,"
                        + "\"size\":36,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(0), safUri);

        // H4: Secondary transport poll reports connection_lost while pollFileEvent() yields resumable.
        pollLossBridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "big.bin", "download", "resumable", 12, 36, null));
        try {
            java.lang.reflect.Field f = pollLossBridge.getClass().getDeclaredField("dropOnSecondaryPoll");
            f.setBoolean(pollLossBridge, true);
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }

        controller.pollTickOffMainForTest();

        assertTrue("Transport loss must detach controller", controller.state().isDetached());
        assertEquals("Drained resumable FileEvent MUST NOT be dropped on pollTickOffMain transport loss",
                1, controller.state().transfers().size());
        assertEquals("resumable", controller.state().transfers().get(0).state);
        assertEquals(12L, controller.state().transfers().get(0).bytesDone);

        // Reconnect on same generation and verify resumable transfer can actually resume!
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                "{\"result\":\"ticket\",\"request_id\":5,\"ticket\":{"
                        + "\"attachment_token\":\"reconnected-token\",\"generation\":2,"
                        + "\"role\":\"control\",\"scope\":\"e3f9c2a1b6d548e0\","
                        + "\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}"));
        controller.resume();
        controller.state().resumeTransfer("1", true);
        assertEquals(Collections.singletonList(1L), pollLossBridge.resumedFiles);
    }

    @Test
    public void downloadStaysFinishingUntilVerifiedSafPublicationSucceedsAndHandlesFailureAndCancel()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        org.robolectric.Robolectric.buildContentProvider(WorkFileStoreTest.VerifiedFileProvider.class)
                .create("com.limelight.test.h10");
        java.io.File destOk = java.io.File.createTempFile("h10-ok", ".bin", app.getCacheDir());
        WorkFileStoreTest.VerifiedFileProvider.destination = destOk;

        List<Runnable> deferredWorker = new ArrayList<>();
        WorkTestBridge h10Bridge = new WorkTestBridge();
        RecordingHost h10Host = new RecordingHost();
        h10Host.context = app;
        WorkSessionController controller = new WorkSessionController(
                client(), h10Bridge, certDer, h10Host, deferredWorker::add, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"displays\":2", "\"capabilities\":{\"files_download\":true},\"displays\":2")));
        controller.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();

        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":["
                        + "{\"entry_id\":55,\"name\":\"ok.txt\",\"is_dir\":false,\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"},"
                        + "{\"entry_id\":56,\"name\":\"fail.txt\",\"is_dir\":false,\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"},"
                        + "{\"entry_id\":57,\"name\":\"abort.txt\",\"is_dir\":false,\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();

        // 1. Success path: stays "finishing" while SAF worker is pending -> "done" ONLY after verify!
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"ok.txt\",\"is_dir\":false,\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(0),
                android.net.Uri.parse("content://com.limelight.test.h10/doc/ok"));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        String stage1 = h10Bridge.fileBegins.get(0).split("\\|")[9];
        java.nio.file.Files.write(new java.io.File(stage1).toPath(),
                "hello".getBytes(StandardCharsets.UTF_8));
        h10Bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "ok.txt", "download", "done", 5, 5, null));
        controller.pollLive();
        assertEquals("Download MUST remain in finishing until verified SAF publication completes",
                "finishing", controller.state().transfers().get(0).state);
        assertEquals(0L, destOk.length());
        assertEquals(1, deferredWorker.size());
        deferredWorker.remove(0).run();
        assertEquals("Download transitions finishing -> done ONLY after SAF verification succeeds",
                "done", controller.state().transfers().get(0).state);
        assertEquals("hello", new String(java.nio.file.Files.readAllBytes(destOk.toPath()),
                StandardCharsets.UTF_8));

        // 2. Failure path: SAF write failure transitions finishing -> failed (NEVER done!).
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":5,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":56,\"name\":\"fail.txt\",\"is_dir\":false,\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(1),
                android.net.Uri.parse("content://com.limelight.test.missing.provider/doc/fail"));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        String stage2 = h10Bridge.fileBegins.get(1).split("\\|")[9];
        java.nio.file.Files.write(new java.io.File(stage2).toPath(),
                "hello".getBytes(StandardCharsets.UTF_8));
        h10Bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                2L, "fail.txt", "download", "done", 5, 5, null));
        controller.pollLive();
        assertEquals("finishing", controller.state().transfers().get(1).state);
        deferredWorker.remove(0).run();
        assertEquals("Failed SAF publication MUST transition finishing -> failed, NEVER done",
                "failed", controller.state().transfers().get(1).state);

        // 3. Cancel/abort while finishing: transitions to cancelled, writes 0 bytes, NEVER done!
        java.io.File destAbort = java.io.File.createTempFile("h10-abort", ".bin", app.getCacheDir());
        WorkFileStoreTest.VerifiedFileProvider.destination = destAbort;
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":6,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":57,\"name\":\"abort.txt\",\"is_dir\":false,\"size\":5,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(2),
                android.net.Uri.parse("content://com.limelight.test.h10/doc/abort"));
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        String stage3 = h10Bridge.fileBegins.get(2).split("\\|")[9];
        java.nio.file.Files.write(new java.io.File(stage3).toPath(),
                "hello".getBytes(StandardCharsets.UTF_8));
        h10Bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                3L, "abort.txt", "download", "done", 5, 5, null));
        controller.pollLive();
        assertEquals("finishing", controller.state().transfers().get(2).state);
        Runnable abortedPublish = deferredWorker.remove(0);
        controller.state().cancelTransfer("3");
        abortedPublish.run();
        assertEquals("Cancelled transfer MUST transition to cancelled, NEVER done",
                "cancelled", controller.state().transfers().get(2).state);
        assertEquals(0L, destAbort.length());

        destOk.delete();
        destAbort.delete();
    }

    @Test
    public void preAttachFocusLossAndGainDoNotSuppressInitialVideoNegotiation() {
        host.context = RuntimeEnvironment.getApplication();
        final List<String> ops = new ArrayList<>();
        WorkTestBridge videoBridge = new WorkTestBridge() {
            @Override public boolean controlChannel(@NonNull String opJson) {
                ops.add(opJson);
                return true;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                client(), videoBridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);

        // B3: Window loses focus, pauses, regains focus while paused BEFORE transport connects,
        // then resumes and attaches — automatic focus release must still clear before video bind!
        controller.onFocusLost();
        assertTrue(controller.state().isInputReleased());
        controller.onPause();
        controller.onFocusGained();
        assertTrue("While paused, focus regain waits for onResume()",
                controller.state().isInputReleased());
        controller.onResume();
        assertFalse("onResume() must restore pre-attach focus-loss release independently of connect",
                controller.state().isInputReleased());

        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        assertTrue("Initial video negotiation must proceed cleanly after pre-attach focus regain",
                ops.stream().anyMatch(op -> op.contains("\"op\":\"begin_video\"")));
    }

    @Test
    public void statusHttp403RevokesAttachmentIdentityAndBlocksQueuedSafWrite() {
        host.context = RuntimeEnvironment.getApplication();
        WorkSessionController controller = new WorkSessionController(
                client(), bridge, certDer, host, Runnable::run, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();
        WorkHostState.AttachmentIdentity liveIdentity =
                controller.state().currentAttachmentIdentity();
        assertNotNull(liveIdentity);
        assertTrue(controller.state().matchesAttachment(liveIdentity));

        // B4: Authenticated status HTTP 403 must immediately invalidate AttachmentIdentity & ticket!
        transport.reply("pc", "workstation.status", "{\"error\":{\"kind\":\"status\","
                + "\"message\":\"Work grant revoked.\",\"http_status\":403,"
                + "\"code\":\"permission_required\"}}");
        controller.refresh(true);
        assertFalse("HTTP 403 on status must invalidate old AttachmentIdentity",
                controller.state().matchesAttachment(liveIdentity));
        assertNull("HTTP 403 must clear lastTicket so notifications cannot reattach",
                controller.state().lastTicket());
        assertFalse(controller.state().hasAttachment());

        // B4: Bare HTTP 404 and HTTP 503 status errors (with NO recognized code) must ALSO revoke!
        for (int bareStatus : new int[]{404, 503}) {
            WorkSessionController bareCtrl = new WorkSessionController(
                    client(), new WorkTestBridge(), certDer, host, Runnable::run, Runnable::run);
            transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE));
            bareCtrl.refresh(true);
            transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
            bareCtrl.start();
            WorkHostState.AttachmentIdentity bareIdentity =
                    bareCtrl.state().currentAttachmentIdentity();
            assertNotNull(bareIdentity);
            transport.reply("pc", "workstation.status", "{\"error\":{\"kind\":\"status\","
                    + "\"message\":\"Workstation endpoint unavailable.\",\"http_status\":"
                    + bareStatus + "}}");
            bareCtrl.refresh(true);
            assertFalse("Bare HTTP " + bareStatus + " on status must invalidate AttachmentIdentity",
                    bareCtrl.state().matchesAttachment(bareIdentity));
            assertNull("Bare HTTP " + bareStatus + " must clear lastTicket",
                    bareCtrl.state().lastTicket());
            assertFalse("Bare HTTP " + bareStatus + " must detach active attachment",
                    bareCtrl.state().hasAttachment());
            assertFalse("Bare HTTP " + bareStatus + " must disable projection",
                    bareCtrl.isProjected());
        }
    }

    @Test
    public void lateNativeDownloadDoneAfterCancellationNeverOverwritesCancelledState() {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        final int[] orphanFdClosed = {0};
        WorkTestBridge h10Bridge = new WorkTestBridge() {
            @Override public int takeCommittedDownloadFd(long transferId) {
                return 77;
            }
        };
        WorkSessionController controller = new WorkSessionController(
                client(), h10Bridge, certDer, host, Runnable::run, Runnable::run);
        controller.setFdAdopterForTest(fd -> {
            orphanFdClosed[0]++;
            return null;
        });
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(
                STATUS_ACTIVE.replace("\"displays\":2",
                        "\"capabilities\":{\"files_download\":true},\"displays\":2")));
        controller.refresh(true);
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(TICKET_JSON));
        controller.start();

        String sha = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":10,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"cancel.txt\",\"is_dir\":false,"
                        + "\"size\":5,\"version\":2,\"modified_unix_ms\":1000,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"cancel.txt\",\"is_dir\":false,"
                        + "\"size\":5,\"version\":2,\"modified_unix_ms\":1000,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(0),
                android.net.Uri.parse("content://com.limelight.test.h10/doc/late"));

        // Cancel transfer before native "done" arrives.
        controller.state().cancelTransfer("1");
        assertEquals("cancelled", controller.state().transfers().get(0).state);

        // H10: Queued late native download "done" must NEVER overwrite "cancelled" with "done"!
        h10Bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "cancel.txt", "download", "done", 5, 5, null));
        controller.pollLive();
        assertEquals("Late native download done must keep cancelled state without SAF publish",
                "cancelled", controller.state().transfers().get(0).state);
        assertEquals("Orphan native committed fd must be adopted/closed", 1, orphanFdClosed[0]);
    }


    private static String boundTicket(String token, long generation, String role, String scope,
                                      @Nullable String binding) {
        String bindingJson = binding == null ? "" : ",\"resume_binding\":\"" + binding + "\"";
        return "{\"result\":\"ticket\",\"request_id\":1,\"ticket\":{"
                + "\"attachment_token\":\"" + token + "\",\"generation\":" + generation
                + ",\"role\":\"" + role + "\",\"scope\":\"" + scope + "\""
                + bindingJson
                + ",\"work_alpn\":\"rubylight-work/1\",\"work_port\":47991}}";
    }

    private static String downloadStatus() {
        return STATUS_ACTIVE.replace("\"displays\":2",
                "\"capabilities\":{\"files_download\":true},\"displays\":2");
    }

    private static void scriptDownload(WorkSessionController controller,
                                       NativeApiFixtures.FakeTransport transport,
                                       String sha, String name, String target) {
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":4,\"generation\":2,\"request_id\":2,\"policy_revision\":9,"
                        + "\"shares\":[{\"share_id\":3,\"name\":\"Docs\",\"read_only\":false}]}"));
        controller.state().refreshShares();
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":3,\"policy_revision\":9,"
                        + "\"entries\":[{\"entry_id\":55,\"name\":\"" + name + "\","
                        + "\"is_dir\":false,\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}]}"));
        controller.state().openShare(controller.state().shares().get(0));
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":5,\"generation\":2,\"request_id\":4,\"policy_revision\":9,"
                        + "\"entry\":{\"entry_id\":55,\"name\":\"" + name + "\",\"is_dir\":false,"
                        + "\"size\":3,\"version\":4,\"sha256\":\"" + sha + "\"}}"));
        controller.state().downloadEntry(controller.state().directoryEntries().get(0),
                android.net.Uri.parse(target));
    }

    @Test
    public void boundPlusOneDownloadSurvivesDeliberateDisconnectAndNeedsExplicitConsent()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        bridge.reconnectSupported = true;
        String binding = "fee1471200c4413891d90e8c64980b17";
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(downloadStatus()));
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("first-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.refresh(true);
        controller.start();
        assertEquals(1, bridge.attachCount);
        scriptDownload(controller, transport, sha, "report.bin",
                "content://com.limelight.test.resume/doc/1");
        assertEquals(1, bridge.fileBegins.size());
        String stagePath = bridge.fileBegins.get(0).split("\\|")[9];
        java.io.File stage = new java.io.File(stagePath);
        assertTrue(stage.isFile());
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.bin", "download", "resumable", 12, 3, null));
        controller.pollLive();
        assertTrue(controller.state().transfers().get(0).isResumable());

        // Explicit Disconnect keeps the retained handle and staged file for a later resume.
        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.disconnect();
        assertFalse(controller.isConnected());
        assertEquals("Explicit disconnect must suspend, not destroy, the native handle",
                1, bridge.suspendCount);
        assertEquals(0, bridge.detachCount);
        assertTrue("Staged file must survive deliberate disconnect", stage.isFile());
        assertTrue(controller.state().isDetached());
        assertTrue(controller.state().hasRetainedResumeState());

        // Same host/pairing, control scope, exact +1 generation and matching binding.
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("second-token", 3, "control", "e3f9c2a1b6d548e0", binding)));
        controller.resume();
        assertTrue(controller.isConnected());
        assertTrue(controller.state().hasAttachment());
        assertEquals(3L, controller.state().generation());
        assertTrue(controller.state().transfers().get(0).isResumable());
        assertTrue(stage.isFile());

        // No auto-replay or auto-publish without explicit fresh consent.
        assertFalse(controller.resumeTransfer("1", false));
        assertTrue(bridge.resumedFiles.isEmpty());
        assertTrue(controller.state().transfers().get(0).isResumable());
        assertTrue(controller.resumeTransfer("1", true));
        assertEquals(Collections.singletonList(1L), bridge.resumedFiles);
        assertFalse(controller.toString().contains(binding));
        assertFalse(controller.state().toString().contains(binding));
        assertFalse(controller.state().lastTicket().toString().contains(binding));
    }

    @Test
    public void uiDisconnectThroughStateKeepsResumableTransfersLikeTheControllerPath()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        bridge.reconnectSupported = true;
        String binding = "fee1471200c4413891d90e8c64980b17";
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(downloadStatus()));
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("first-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.refresh(true);
        controller.start();
        scriptDownload(controller, transport, sha, "report.bin",
                "content://com.limelight.test.resume/doc/1");
        String stagePath = bridge.fileBegins.get(0).split("\\|")[9];
        java.io.File stage = new java.io.File(stagePath);
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "report.bin", "download", "resumable", 12, 3, null));
        controller.pollLive();
        assertTrue(controller.state().transfers().get(0).isResumable());

        // WorkOverviewView and WorkToolbar call WorkHostState.disconnect() directly.
        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.state().disconnect();
        assertFalse(controller.isConnected());
        assertEquals("UI Disconnect must suspend, not destroy, the native handle",
                1, bridge.suspendCount);
        assertEquals(0, bridge.detachCount);
        assertTrue("Staged file must survive a UI Disconnect", stage.isFile());
        assertTrue(controller.state().isDetached());
        assertTrue(controller.state().hasRetainedResumeState());
        assertTrue(controller.state().transfers().get(0).isResumable());
    }

    @Test
    public void boundPlusOneUploadSurvivesDeliberateDisconnectAndResumesAfterConsent()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        bridge.reconnectSupported = true;
        String binding = "fee1471200c4413891d90e8c64980b17";
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        String status = STATUS_ACTIVE.replace("\"files_write\":false", "\"files_write\":true");
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(status));
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("first-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.refresh(true);
        controller.start();
        java.io.File stage = java.io.File.createTempFile("bound-upload", ".part",
                app.getCacheDir());
        transport.reply("pc", "workstation.files", NativeApiFixtures.ok(
                "{\"revision\":6,\"generation\":2,\"request_id\":6,\"policy_revision\":9,"
                        + "\"upload\":{\"share_id\":3,\"source_id\":11,\"destination_id\":12,"
                        + "\"version\":6,\"policy_revision\":9}}"));
        controller.state().prepareUpload(3, null, "new.txt", 3, sha, stage.getAbsolutePath());
        assertEquals(1, bridge.fileBegins.size());
        assertTrue(stage.isFile());
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "new.txt", "upload", "resumable", 10, 3, null));
        controller.pollLive();
        assertTrue(controller.state().transfers().get(0).isResumable());

        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.disconnect();
        assertEquals(1, bridge.suspendCount);
        assertTrue(stage.isFile());

        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("second-token", 3, "control", "e3f9c2a1b6d548e0", binding)));
        controller.resume();
        assertTrue(controller.isConnected());
        assertTrue(stage.isFile());
        assertFalse(controller.resumeTransfer("1", false));
        assertTrue(bridge.resumedFiles.isEmpty());
        assertTrue(controller.resumeTransfer("1", true));
        assertEquals(Collections.singletonList(1L), bridge.resumedFiles);
    }

    @Test
    public void changedBindingOnPlusOneDeletesStagedDownloadAndCannotResume() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        bridge.reconnectSupported = true;
        String binding = "fee1471200c4413891d90e8c64980b17";
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(downloadStatus()));
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("first-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.refresh(true);
        controller.start();
        scriptDownload(controller, transport, sha, "secret.bin",
                "content://com.limelight.test.mismatch/doc/1");
        String stagePath = bridge.fileBegins.get(0).split("\\|")[9];
        java.io.File stage = new java.io.File(stagePath);
        assertTrue(stage.isFile());
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "secret.bin", "download", "resumable", 12, 3, null));
        controller.pollLive();
        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.disconnect();
        assertTrue(stage.isFile());

        // A different binding must discard retained state and staged files.
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("second-token", 3, "control", "e3f9c2a1b6d548e0",
                        "b59e25a0250d4c6997dc645da1169197")));
        controller.resume();
        assertTrue(controller.isConnected());
        assertFalse("Mismatched binding must delete staged file", stage.exists());
        assertTrue(controller.state().transfers().isEmpty());
        assertFalse(controller.resumeTransfer("1", true));
        assertTrue(bridge.resumedFiles.isEmpty());
    }

    @Test
    public void lostPermissionWhileDetachedDeletesStagingAndRegrantCannotRevive()
            throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        host.context = app;
        bridge.reconnectSupported = true;
        String binding = "fee1471200c4413891d90e8c64980b17";
        String sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(downloadStatus()));
        WorkSessionController controller = controller();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("first-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.refresh(true);
        controller.start();
        scriptDownload(controller, transport, sha, "regrant.bin",
                "content://com.limelight.test.regrant/doc/1");
        String stagePath = bridge.fileBegins.get(0).split("\\|")[9];
        java.io.File stage = new java.io.File(stagePath);
        assertTrue(stage.isFile());
        bridge.fileEvents.add(new WorkSessionBridge.FileEvent(
                1L, "regrant.bin", "download", "resumable", 12, 3, null));
        bridge.connected = false;
        bridge.transportEvents.add(new String[]{"connection_lost", null});
        controller.pollLive();
        assertTrue(controller.state().isDetached());
        assertTrue(controller.state().hasRetainedResumeState());

        String detachedNoRead = downloadStatus()
                .replace("\"revision\":7", "\"revision\":8")
                .replace("\"phase\":\"active\"", "\"phase\":\"detached\"")
                .replace("\"controller\":{\"role\":\"control\",\"device\":\"Laptop\",\"since_unix_ms\":1792303200000},", "")
                .replace("\"files_read\":true", "\"files_read\":false");
        controller.applyStatusJson(Json.parseObject(detachedNoRead));
        assertFalse("Lost permission must delete retained staging", stage.exists());
        assertTrue(controller.state().transfers().isEmpty());
        assertFalse(controller.state().hasRetainedResumeState());

        String regranted = detachedNoRead
                .replace("\"revision\":8", "\"revision\":9")
                .replace("\"files_read\":false", "\"files_read\":true");
        controller.applyStatusJson(Json.parseObject(regranted));
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("second-token", 3, "control", "e3f9c2a1b6d548e0", binding)));
        controller.resume();
        assertTrue(controller.state().transfers().isEmpty());
        assertFalse(controller.resumeTransfer("1", true));
        assertTrue(bridge.resumedFiles.isEmpty());
    }

    @Test
    public void staleResumeWorkerCannotActOnANewerAttachment() {
        String binding = "fee1471200c4413891d90e8c64980b17";
        List<Runnable> deferredWorker = new ArrayList<>();
        WorkTestBridge staleBridge = new WorkTestBridge();
        WorkSessionController controller = new WorkSessionController(
                client(), staleBridge, certDer, host, deferredWorker::add, Runnable::run);
        transport.reply("pc", "workstation.status", NativeApiFixtures.ok(STATUS_ACTIVE
                .replace("\"files_write\":false", "\"files_write\":true")));
        controller.refresh(true);
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("first-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.start();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue(controller.isConnected());
        controller.state().setTransfers(Collections.singletonList(
                new WorkHostState.FileTransfer("7", "draft.txt", "upload", 10, 100,
                        "resumable", true, false)));
        assertTrue(controller.state().resumeTransfer("7", true));
        assertEquals(1, deferredWorker.size());
        Runnable staleResume = deferredWorker.remove(0);

        // Replace the attachment before the old worker runs.
        transport.reply("pc", "workstation.session",
                NativeApiFixtures.ok(HANDOFF_RELEASED_JSON));
        controller.disconnect();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        transport.reply("pc", "workstation.session", NativeApiFixtures.ok(
                boundTicket("new-token", 2, "control", "e3f9c2a1b6d548e0", binding)));
        controller.resume();
        while (!deferredWorker.isEmpty()) deferredWorker.remove(0).run();
        assertTrue(controller.isConnected());
        controller.state().setTransfers(Collections.singletonList(
                new WorkHostState.FileTransfer("7", "draft.txt", "upload", 10, 100,
                        "resumable", true, false)));

        staleResume.run();
        assertTrue("Stale resume callback must not resume on the newer attachment",
                staleBridge.resumedFiles.isEmpty());
        assertTrue(controller.state().transfers().get(0).isResumable());
    }

}
