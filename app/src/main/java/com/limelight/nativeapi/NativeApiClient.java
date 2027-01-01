package com.limelight.nativeapi;

import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarConsoleJni;

import java.nio.charset.StandardCharsets;
import java.util.List;

/**
 * The native API of one paired host. Every method blocks on HTTPS and must not run on the UI
 * thread; failures are {@link NativeApiException}s that keep the API's error code.
 */
public final class NativeApiClient {
    private final NativeApiTransport transport;
    private final HostEndpoint host;

    public NativeApiClient(NativeApiTransport transport, HostEndpoint host) {
        this.transport = transport;
        this.host = host;
    }

    /** The paired host endpoint this client is permanently bound to. */
    public HostEndpoint hostEndpoint() {
        return host;
    }

    public NativeCapabilities capabilities() throws NativeApiException {
        KnownCapabilities.Read request = KnownCapabilities.begin(host.hostUuid);
        String listing = null;
        try {
            Json.Obj json = call("capabilities", "");
            NativeCapabilities capabilities = NativeCapabilities.parse(json);
            listing = json.toString();
            return capabilities;
        } catch (Json.SyntaxException e) {
            throw malformed("capabilities", e);
        } finally {
            KnownCapabilities.finish(host.hostUuid, request, listing);
        }
    }

    /**
     * The capabilities JSON with the file, USB and shared folder permissions, for
     * {@link com.limelight.nvstream.http.HostCapabilities#withNativeCapabilities}.
     */
    public String fileCapabilities() throws NativeApiException {
        return call("files.capabilities", "").toString();
    }

    /**
     * Closes the game through the native API when this device has the host control permission.
     * Without Host control the caller can still use HTTP with the same game target.
     */
    public boolean closeGameIfAllowed() throws NativeApiException {
        return closeGameIfAllowed(null);
    }

    /**
     * As above, for a player who confirmed quitting {@code named}. Close game refuses another device's session and
     * /cancel does not, so this returns false for that too, but only while the host's library still marks
     * {@code named} as the running game: neither request names one.
     */
    public boolean closeGameIfAllowed(NvApp named) throws NativeApiException {
        return closeGameIfAllowed(named, null);
    }

    /** A permission refusal can use HTTP only with this same target. Other failures stop the request. */
    public boolean closeGameIfAllowed(NvApp named, String target) throws NativeApiException {
        NativeCapabilities caps = capabilities();
        if (target == null && caps.has(NativeCapabilities.TARGETED_QUIT)) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT, "The running game changed.");
        }
        if (!caps.hostControl || target != null && (!caps.launch || !caps.has(NativeCapabilities.TARGETED_QUIT))) {
            return false;
        }
        try {
            closeGame(target);
            return true;
        } catch (NativeApiException e) {
            // A fresh library read can only help an old host. It cannot grant consent for another run.
            if ("host_control_required".equals(e.getCode())
                    || target == null && named != null && "not_session_owner".equals(e.getCode()) && runs(named)) {
                return false;
            }
            throw e;
        }
    }

    /** Never retry restore as a generic End, even on a host that has lost the feature. */
    public NativeSession restorePc(String target) throws NativeApiException {
        if (target == null || target.isEmpty() || !capabilities().offersRestorePc()) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT, "Cannot restore this session.");
        }
        return parseSession(call("restore_pc_target", target));
    }

    public NativeSession closeGame(String target) throws NativeApiException {
        return target == null ? sessionAction(NativeSession.ActionId.CLOSE_GAME)
                : parseSession(call("close_game_target", target));
    }

    private boolean runs(NvApp game) throws NativeApiException {
        try {
            Json.Arr games = library().getArray("games");
            for (int i = 0; i < games.length(); i++) {
                Json.Obj entry = games.getObject(i);
                if (entry.optBoolean("running") && entry.optInt("app_id", 0) == game.getAppId()) {
                    return game.getStableId().isEmpty()
                            || game.getStableId().equalsIgnoreCase(entry.optString("install_id"));
                }
            }
            return false;
        } catch (Json.SyntaxException e) {
            throw malformed("library", e);
        }
    }

    public Json.Obj library() throws NativeApiException {
        return library(false);
    }

    /**
     * The raw library JSON; with {@code includeUnadded} also the games the host found in its stores
     * but has not added. Ask for those only when the host advertises
     * {@link NativeCapabilities#LIBRARY_UNADDED}.
     */
    public Json.Obj library(boolean includeUnadded) throws NativeApiException {
        try {
            Json.Obj json = call("library", includeUnadded ? "include=unadded" : "");
            json.getArray("games");
            return json;
        } catch (Json.SyntaxException e) {
            throw malformed("library", e);
        }
    }

    /**
     * Adds a game the host found but has not added, and returns the entry the host added (parsed by
     * Rust), or null when the reply does not list it as added. Only for a host that advertises
     * {@link NativeCapabilities#LIBRARY_ADD}.
     */
    public ConsoleSnapshot.AddedGame addToLibrary(String gameId) throws NativeApiException {
        try {
            Json.Obj reply = call("library_add", Json.obj().put("game_id", gameId).toString());
            String parsedJson = NightjarConsoleJni.parseAdded(reply.toString(), gameId);
            if (parsedJson == null || parsedJson.isEmpty()) {
                return null;
            }
            Json.Obj env = Json.parseObject(parsedJson);
            Json.Obj err = env.optObject("error");
            if (err != null) {
                throw malformed("library_add", new Json.SyntaxException(err.optString("message", "invalid")));
            }
            Json.Obj added = env.optObject("ok");
            return added == null ? null : ConsoleSnapshot.AddedGame.fromJson(added);
        } catch (Json.SyntaxException e) {
            throw malformed("library_add", e);
        }
    }

    /**
     * Asks the game's store on the PC to update it, without a stream. Returns whether the store was asked: not for a
     * game that is up to date or updating by now. Only for a host that advertises
     * {@link NativeCapabilities#LIBRARY_UPDATES}.
     */
    public boolean updateGame(String installId) throws NativeApiException {
        try {
            return call("library_update", Json.obj().put("install_id", installId).toString()).getBoolean("asked");
        } catch (Json.SyntaxException e) {
            throw malformed("library_update", e);
        }
    }

    public NativeSession session() throws NativeApiException {
        return parseSession(call("session", ""));
    }

    /** Who plays the running game and where this device's stream went. Only when the host lists session.continue_here. */
    public StreamMove streamMove() throws NativeApiException {
        try {
            return StreamMove.parse(call("session_move", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("session move", e);
        }
    }

    /** Ends the other devices' streams of the running game, which keeps running; the normal resume follows. */
    public NativeSession continueHere() throws NativeApiException {
        return parseSession(call("session_continue_here", ""));
    }

    /** Runs a session action and returns the session as it stands afterwards. Resume is the launch path, not an action. */
    public NativeSession sessionAction(NativeSession.ActionId action) throws NativeApiException {
        if (action == NativeSession.ActionId.RESUME || action == NativeSession.ActionId.UNKNOWN) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "Not a session action: " + action.wire);
        }
        return parseSession(call("session_action", action.wire));
    }

    /**
     * Opens the menu the host draws into this device's stream and returns whether it is open now. Only for a host that
     * advertises {@link NativeCapabilities#COUCH_MENU}; the host refuses it without a stream this device owns.
     */
    public boolean openCouchMenu() throws NativeApiException {
        try {
            return call("couch_menu", Json.obj().put("open", true).toString()).getBoolean("open");
        } catch (Json.SyntaxException e) {
            throw malformed("couch menu", e);
        }
    }

    /**
     * This device's keys for waking the PC from away (GET /wake/relay): the bundle's JSON, or null when the PC hands
     * this device none. Only for a host with {@code HostCapabilities.Feature.AWAY_WAKE_RELAY}. It holds secrets: it
     * never goes into a log.
     */
    public String wakeRelayBundle() throws NativeApiException {
        Json.Obj bundle = call("wake_relay", "").optObject("bundle");
        return bundle == null ? null : bundle.toString();
    }

    /** The PC's wake targets. Only for a host that advertises {@link NativeCapabilities#WAKE}. */
    public NativeWake wake() throws NativeApiException {
        try {
            return NativeWake.parse(call("wake", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("wake", e);
        }
    }

    /**
     * Night mode and headphone surround of this device's stream. Only for a host that advertises
     * {@link NativeCapabilities#NIGHT_MODE} or {@link NativeCapabilities#HEADPHONE_SURROUND}.
     */
    public NativeAudio audio() throws NativeApiException {
        try {
            return NativeAudio.parse(call("audio", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("audio", e);
        }
    }

    /** Turns one of them on or off for this device's own stream and returns the host's new state. */
    public NativeAudio writeAudio(String id, boolean on) throws NativeApiException {
        String body;
        try {
            body = NativeAudio.writeJson(id, on);
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT, "Audio write: " + e.getMessage());
        }
        try {
            return NativeAudio.parse(call("audio_write", body));
        } catch (Json.SyntaxException e) {
            throw malformed("audio", e);
        }
    }

    /** Couch Party Audio snapshot for this stream (GET /audio/party). Gate on {@code Feature.PARTY_AUDIO}. */
    public NativePartyAudio.State partyAudio() throws NativeApiException {
        try {
            return NativePartyAudio.parse(call("audio.party", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("party audio", e);
        }
    }

    /** Updates own mix, a per-guest slot override, or owner PC speaker output (POST /audio/party). */
    public NativePartyAudio.State writePartyAudio(NativePartyAudio.Write write) throws NativeApiException {
        String body;
        try {
            body = write.toJson();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT, "Party audio write: " + e.getMessage());
        }
        try {
            return NativePartyAudio.parse(call("audio.party.write", body));
        } catch (Json.SyntaxException e) {
            throw malformed("party audio", e);
        }
    }

    /** Quick Suspend's state for this device's game. Only for a host that advertises {@link NativeCapabilities#QUICK_SUSPEND}. */
    public NativeQuickSuspend quickSuspend() throws NativeApiException {
        return quickSuspend("quick_suspend");
    }

    /** Pauses the game on the PC; a refusal is the {@code refused} state with the host's reason, not an exception. */
    public NativeQuickSuspend suspendGame() throws NativeApiException {
        return quickSuspend("quick_suspend.suspend");
    }

    /** Resumes the paused game. */
    public NativeQuickSuspend resumeGame() throws NativeApiException {
        return quickSuspend("quick_suspend.resume");
    }

    /**
     * Paired Work controller workspace sync (POST /workstation/workspaces). Gate on
     * {@code HostCapabilities.Feature.WORKSTATION_WORKSPACES}; only the host's current native
     * {@code workstation.workspaces.v1} listing with live View streams offers it. Bodies over
     * 16 KiB fail locally before contacting the host, and the attachment is neither logged nor
     * cached. Blocks on HTTPS.
     */
    public NativeWorkstationWorkspaces.Response workstationWorkspaces(
            NativeWorkstationWorkspaces.Request request) throws NativeApiException {
        if (request == null) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation workspaces: missing request");
        }
        String body;
        try {
            body = request.toJson().toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation workspaces: " + e.getMessage());
        }
        if (body.getBytes(StandardCharsets.UTF_8).length > NativeWorkstationWorkspaces.MAX_REQUEST_BYTES) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation workspaces request exceeds " + NativeWorkstationWorkspaces.MAX_REQUEST_BYTES + " bytes");
        }
        try {
            String reply = transport.request(host, "workstation.workspaces", body);
            return NativeWorkstationWorkspaces.Response.parse(decode(reply, true));
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "Invalid workspace reply");
        }
    }

    /**
     * Paired Work status (GET /workstation/status). Gate on
     * {@code HostCapabilities.Feature.WORKSTATION_CONTROL}; only a host whose current native
     * capabilities list {@code workstation.control.v1} with live View streams and a live Work
     * grant answers. The typed wrapper keeps the phase, members and caller grants; use
     * {@link #workstationStatusJson()} when the scoped counts or telemetry are also needed.
     */
    public NativeWorkstation.Status workstationStatus() throws NativeApiException {
        Json.Obj reply = workstationStatusJson();
        try {
            return new NativeWorkstation.Status(reply);
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "Invalid workstation status reply");
        }
    }

    /**
     * The full GET /workstation/status object with unsigned 64-bit identifiers preserved.
     * Includes readiness, members, caller grants, scoped counts and optional telemetry.
     */
    public Json.Obj workstationStatusJson() throws NativeApiException {
        String reply = transport.request(host, "workstation.status", "");
        return decodeWorkstation(reply);
    }

    /**
     * One typed Work session lifetime action (POST /workstation/session): start, resume, watch,
     * handoff, disconnect, restart or end. Answers an attachment ticket or a structured refusal.
     * The opaque attachment token travels only in the bounded body and is never logged.
     */
    public NativeApiTransport.WorkstationSessionHandle createWorkstationSessionHandle() {
        return transport.createWorkstationSessionHandle();
    }

    public NativeWorkstation.SessionReply workstationSession(
            NativeWorkstation.SessionRequest request) throws NativeApiException {
        return workstationSession(request, null);
    }

    public NativeWorkstation.SessionReply workstationSession(
            NativeWorkstation.SessionRequest request,
            NativeApiTransport.WorkstationSessionHandle handle) throws NativeApiException {
        if (request == null) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation session: missing request");
        }
        Json.Obj body;
        try {
            body = request.toJson();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation session: invalid request");
        }
        String payload;
        try {
            payload = body.toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation session: invalid request");
        }
        if (payload.getBytes(StandardCharsets.UTF_8).length > NativeWorkstation.MAX_REQUEST_BYTES) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation session request exceeds "
                            + NativeWorkstation.MAX_REQUEST_BYTES + " bytes");
        }
        String replyText = handle == null
                ? transport.request(host, "workstation.session", payload)
                : transport.workstationSession(host, payload, handle);
        Json.Obj reply = decodeWorkstation(replyText);
        try {
            return NativeWorkstation.SessionReply.parse(reply);
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED, "Invalid workstation session reply");
        }
    }

    /** Lists or manages viewer visits (POST /workstation/viewers). */
    public Json.Obj workstationViewers(NativeWorkstation.OperationRequest request) throws NativeApiException {
        return workstationOperation("viewers", request);
    }

    /** Reads or updates the workstation display arrangement (POST /workstation/displays). */
    public Json.Obj workstationDisplays(NativeWorkstation.OperationRequest request) throws NativeApiException {
        return workstationOperation("displays", request);
    }

    /** Lists, launches, transfers or closes one workstation application (POST /workstation/apps). */
    public Json.Obj workstationApps(NativeWorkstation.OperationRequest request) throws NativeApiException {
        return workstationOperation("apps", request);
    }

    /** Lists processes or peripherals, attaches devices or opens the terminal (POST /workstation/manage). */
    public Json.Obj workstationManage(NativeWorkstation.OperationRequest request) throws NativeApiException {
        return workstationOperation("manage", request);
    }

    /** Issues or revokes an explicit expiring browser attach grant (POST /workstation/browser). */
    public Json.Obj workstationBrowser(NativeWorkstation.OperationRequest request) throws NativeApiException {
        return workstationOperation("browser", request);
    }

    /** Public Work URL for this connected endpoint, without an invite or any credentials. */
    public String workstationBrowserAddress() {
        return com.limelight.nvstream.jni.NightjarUiPolicyJni.workBrowserAddress(
                host.address, host.httpPort);
    }

    /**
     * Sends one already-built Work route body (16 KiB bound, unsigned-long reply decoding).
     * Used by {@link com.limelight.workstation.WorkHostState} for the additive operations whose
     * request builders are not part of {@link NativeWorkstation}. The body must carry the opaque
     * attachment only in JSON, never in the op name or a log line.
     */
    public Json.Obj workstationRoute(String route, Json.Obj body) throws NativeApiException {
        if (route == null || route.isEmpty()) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation route: missing route");
        }
        if (body == null) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation " + route + ": missing request");
        }
        if ("status".equals(route)) {
            return workstationStatusJson();
        }
        if ("session".equals(route)) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation session requires a typed SessionRequest");
        }
        if (!"viewers".equals(route) && !"displays".equals(route) && !"apps".equals(route)
                && !"manage".equals(route) && !"browser".equals(route)) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation route: unknown route");
        }
        return workstationPost(route, body);
    }

    private Json.Obj workstationOperation(String route, NativeWorkstation.OperationRequest request)
            throws NativeApiException {
        if (request == null) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation " + route + ": missing request");
        }
        Json.Obj body;
        try {
            body = request.toJson();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation " + route + ": invalid request");
        }
        return workstationPost(route, body);
    }

    private Json.Obj workstationPost(String route, Json.Obj body) throws NativeApiException {
        String payload;
        try {
            payload = body.toString();
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation " + route + ": invalid request");
        }
        if (payload.getBytes(StandardCharsets.UTF_8).length > NativeWorkstation.MAX_REQUEST_BYTES) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation " + route + " request exceeds "
                            + NativeWorkstation.MAX_REQUEST_BYTES + " bytes");
        }
        String reply = transport.request(host, "workstation." + route, payload);
        return decodeWorkstation(reply);
    }

    private static Json.Obj decodeWorkstation(String envelope) throws NativeApiException {
        try {
            Json.Obj json = Json.parseObjectWithUnsignedLongs(envelope);
            Json.Obj ok = json.optObject("ok");
            if (ok != null) {
                return ok;
            }
            Json.Obj error = json.optObject("error");
            if (error == null) {
                throw new NativeApiException(NativeApiException.Kind.MALFORMED,
                        "Unrecognized native API reply");
            }
            throw new NativeApiException(NativeApiException.Kind.of(error.optString("kind")),
                    error.optString("message", "Native API error"), error.optInt("http_status", 0),
                    error.isNull("code") ? null : error.optString("code", null),
                    error.isNull("setting") ? null : error.optString("setting", null),
                    error.optLong("retry_after_ms"),
                    error.isNull("title") ? null : error.optString("title", null),
                    error.isNull("next_step") ? null : error.optString("next_step", null),
                    error.isNull("technical_detail") ? null : error.optString("technical_detail", null));
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.MALFORMED,
                    "Invalid workstation reply");
        }
    }

    /**
     * Show PC screen (POST /session/curtain/dismiss): the host lifts the launch curtain of this device's launch and
     * stops following its start. Needs Launch and the session; the curtain here lifted already.
     */
    public void dismissCurtain() throws NativeApiException {
        call("session.curtain.dismiss", "");
    }

    /** Reads the host's physical monitor privacy curtain state ({@code session.privacy_curtain}). */
    public NativePrivacyCurtain.Status privacyCurtain() throws NativeApiException {
        try {
            return NativePrivacyCurtain.Status.parse(call("session.privacy_curtain", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("privacy curtain", e);
        }
    }

    /** Updates the host's physical monitor privacy curtain mode ({@code session.privacy_curtain.set}). */
    public NativePrivacyCurtain.Status setPrivacyCurtain(NativePrivacyCurtain.Mode mode) throws NativeApiException {
        if (mode == null || mode == NativePrivacyCurtain.Mode.UNKNOWN) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "privacy curtain: mode must be off, blank, or poster");
        }
        try {
            return NativePrivacyCurtain.Status.parse(
                    call("session.privacy_curtain.set", Json.obj().put("mode", mode.wire).toString()));
        } catch (Json.SyntaxException e) {
            throw malformed("privacy curtain", e);
        }
    }

    /** Reads the generated frames of the game this device streams ({@code session.frame_generation}). */
    public NativeFrameGeneration frameGeneration() throws NativeApiException {
        return frameGeneration("session.frame_generation", "");
    }

    /**
     * Turns them on or off for that game and holds it at {@code baseFps}, or at half of what is generated up to for
     * {@link NativeFrameGeneration#HALF}. The PC keeps both for the game; it is told nothing else.
     */
    public NativeFrameGeneration setFrameGeneration(boolean on, int baseFps) throws NativeApiException {
        Json.Obj request = Json.obj().put("enabled", on);
        if (baseFps != NativeFrameGeneration.HALF) request.put("base_fps", baseFps);
        return frameGeneration("session.frame_generation.set", request.toString());
    }

    private NativeFrameGeneration frameGeneration(String op, String argument) throws NativeApiException {
        try {
            return NativeFrameGeneration.parse(call(op, argument));
        } catch (Json.SyntaxException e) {
            throw malformed("frame generation", e);
        }
    }

    /** Lists active host displays for live mid-stream monitor switching ({@code session.displays}). */
    public NativeDisplays.Response sessionDisplays() throws NativeApiException {
        try {
            return NativeDisplays.Response.parse(call("session.displays", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("session displays", e);
        }
    }

    /** Moves the caller's eligible active stream to {@code displayName} ({@code session.displays.switch}). */
    public NativeDisplays.Response switchSessionDisplay(String displayName) throws NativeApiException {
        if (displayName == null || displayName.trim().isEmpty()) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "monitor switch: display name must not be empty");
        }
        try {
            return NativeDisplays.Response.parse(
                    call("session.displays.switch", Json.obj().put("name", displayName.trim()).toString()));
        } catch (Json.SyntaxException e) {
            throw malformed("session displays", e);
        }
    }

    /** Reads host AI agent HUD status ({@code GET /api/native/v1/workstation/agent}). */
    public NativeWorkstationAgent.Status workstationAgentStatus() throws NativeApiException {
        try {
            return NativeWorkstationAgent.Status.parse(decode(transport.workstationAgentStatus(host)));
        } catch (Json.SyntaxException e) {
            throw malformed("workstation agent", e);
        }
    }

    /** Runs a host AI agent supervision action ({@code POST /api/native/v1/workstation/agent}). */
    public NativeWorkstationAgent.Status workstationAgentAction(
            NativeWorkstationAgent.Action action) throws NativeApiException {
        return workstationAgentAction(action, null);
    }

    /**
     * Runs a host AI agent supervision action ({@code POST /api/native/v1/workstation/agent}),
     * binding {@link NativeWorkstationAgent.Action#APPROVE} to the pending request generation ID.
     */
    public NativeWorkstationAgent.Status workstationAgentAction(
            NativeWorkstationAgent.Action action, String requestId) throws NativeApiException {
        if (action == null) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation agent: missing action");
        }
        String normalizedId = requestId == null ? null : requestId.trim();
        if (normalizedId != null && normalizedId.isEmpty()) {
            normalizedId = null;
        }
        if (action == NativeWorkstationAgent.Action.APPROVE && normalizedId == null) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "workstation agent: approve requires a non-empty pending request_id");
        }
        String payloadId = action == NativeWorkstationAgent.Action.APPROVE ? normalizedId : null;
        try {
            return NativeWorkstationAgent.Status.parse(
                    decode(transport.workstationAgentAction(host, action.wire, payloadId)));
        } catch (Json.SyntaxException e) {
            throw malformed("workstation agent", e);
        }
    }

    /** Pages saved DVR clips on the host ({@code dvr.clips}), newest first. */
    public NativeDvrClips.ClipPage dvrClips(int limit, String cursor) throws NativeApiException {
        Json.Obj query = Json.obj();
        if (limit > 0) query.put("limit", limit);
        if (cursor != null && !cursor.isEmpty()) query.put("cursor", cursor);
        String arg = query.keys().hasNext() ? query.toString() : "";
        try {
            return NativeDvrClips.ClipPage.parse(call("dvr.clips", arg));
        } catch (Json.SyntaxException e) {
            throw malformed("dvr clips", e);
        }
    }

    /** Creates a per-transfer cancellation handle for {@link #downloadDvrClip}. */
    public NativeApiTransport.DvrDownloadHandle createDvrDownloadHandle() {
        return transport.createDvrDownloadHandle();
    }

    /** Downloads one saved DVR clip MP4 to {@code destPath} ({@code dvr.clips.download}). */
    public NativeDvrClips.DownloadResult downloadDvrClip(String id, String destPath) throws NativeApiException {
        return downloadDvrClip(id, destPath, null, null);
    }

    /**
     * Downloads one saved DVR clip MP4 to {@code destPath} ({@code dvr.clips.download}) with
     * optional throttled byte progress and per-transfer cancellation.
     */
    public NativeDvrClips.DownloadResult downloadDvrClip(
            String id, String destPath,
            NativeApiTransport.DvrDownloadHandle handle,
            NativeApiTransport.DvrDownloadProgress progress) throws NativeApiException {
        if (!NativeDvrClips.isValidClipId(id)) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "dvr download: invalid clip id");
        }
        if (destPath == null || destPath.trim().isEmpty()) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "dvr download: dest_path must not be empty");
        }
        try {
            String reply = transport.downloadDvrClip(host, id, destPath.trim(), handle, progress);
            return NativeDvrClips.DownloadResult.parse(decode(reply, true));
        } catch (Json.SyntaxException e) {
            throw malformed("dvr download", e);
        }
    }

    /** Deletes one saved DVR clip on the host ({@code dvr.clips.delete}); requires Host control. */
    public void deleteDvrClip(String id) throws NativeApiException {
        if (!NativeDvrClips.isValidClipId(id)) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT,
                    "dvr delete: invalid clip id");
        }
        call("dvr.clips.delete", Json.obj().put("id", id).toString());
    }

    private NativeQuickSuspend quickSuspend(String op) throws NativeApiException {
        try {
            return NativeQuickSuspend.parse(call(op, ""));
        } catch (Json.SyntaxException e) {
            throw malformed("quick suspend", e);
        }
    }

    /** Stream Doctor 2.0's look at this device's stream. Only for a host that lists {@code stream.doctor_v2}. */
    public NativeStreamDoctor streamDoctor() throws NativeApiException {
        return streamDoctor("stream_doctor", "");
    }

    /**
     * Applies the host's bitrate step-down to this stream, or undoes the trial {@code trialId}. A refusal (a guest, the
     * floor, a bitrate changed since the trial) is a {@link NativeApiException} with the host's plain words.
     */
    public NativeStreamDoctor streamDoctorApply(boolean undo, String trialId) throws NativeApiException {
        return streamDoctorApply(NativeStreamDoctor.BITRATE_STEPDOWN, undo, trialId);
    }

    /**
     * Applies a host Stream Doctor remedy, by its name in {@link NativeStreamDoctor}, or undoes the trial {@code trialId}.
     */
    public NativeStreamDoctor streamDoctorApply(String remedy, boolean undo, String trialId) throws NativeApiException {
        return streamDoctor("stream_doctor.apply", NativeStreamDoctor.applyJson(remedy, undo, trialId));
    }

    private NativeStreamDoctor streamDoctor(String op, String argument) throws NativeApiException {
        try {
            return NativeStreamDoctor.parse(call(op, argument));
        } catch (Json.SyntaxException e) {
            throw malformed("stream doctor", e);
        }
    }

    public NativeRadeon radeon() throws NativeApiException {
        return parseRadeon(call("radeon", ""));
    }

    /** Writes settings of one GPU; needs the Host control permission. */
    public NativeRadeon writeRadeon(int gpu, List<NativeRadeon.Change> changes) throws NativeApiException {
        try {
            return parseRadeon(call("radeon_write", NativeRadeon.writeJson(gpu, changes)));
        } catch (Json.SyntaxException e) {
            throw new NativeApiException(NativeApiException.Kind.INVALID_ARGUMENT, "Radeon write: " + e.getMessage());
        }
    }

    /** Puts every setting this device changed back to its original value. */
    public NativeRadeon restoreRadeon() throws NativeApiException {
        return parseRadeon(call("radeon_restore", ""));
    }

    /** The host's version, its pending update and the updater's phase (GET /update). Only with feature update. */
    public NativePcPower.Update hostUpdate() throws NativeApiException {
        return hostUpdate("");
    }

    /**
     * {@link #hostUpdate()} while following an install to {@code target}: the answer also says whether setup gave up
     * ({@link NativePcPower.Update#gaveUp}).
     */
    public NativePcPower.Update hostUpdate(String target) throws NativeApiException {
        try {
            NativePcPower.Update update = NativePcPower.parseUpdate(call("update", target));
            KnownUpdates.record(host.hostUuid, update);
            return update;
        } catch (Json.SyntaxException e) {
            throw malformed("update", e);
        }
    }

    /**
     * Installs the host's pending update (POST /update/install), ending this device's own stream. Needs Host
     * control; refused, in the host's words, while another device streams.
     */
    public NativePcPower.Update installHostUpdate() throws NativeApiException {
        try {
            NativePcPower.Update update = NativePcPower.parseUpdate(call("update.install", ""));
            KnownUpdates.installing(host.hostUuid, update);
            return update;
        } catch (Json.SyntaxException e) {
            throw malformed("update", e);
        }
    }

    /**
     * The PC's Nucleus Co-op sessions (GET /coop). Only for a host that advertises {@link NativeCapabilities#COOP};
     * {@link NativeCoop.Problem#of} says what a failure means.
     */
    public NativeCoop coop() throws NativeApiException {
        try {
            return NativeCoop.parse(call("coop", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("co-op", e);
        }
    }

    /**
     * Seats this device in a co-op session, or back in its own slot (POST /coop/join). The host holds the slot for two
     * minutes, until this device launches {@link NativeCoop.Joined#appId} the normal way, which streams that slot.
     */
    public NativeCoop.Joined joinCoop(int session) throws NativeApiException {
        try {
            return NativeCoop.Joined.parse(call("coop.join", Integer.toUnsignedString(session)));
        } catch (Json.SyntaxException e) {
            throw malformed("co-op join", e);
        }
    }

    /** One answer of Sleep PC's routes, as power.rs parses it. */
    public static final class PowerReply {
        /** The HTTP status: 200 for an offer, 202 for an accepted sleep. */
        public final int status;
        public final String message;
        public final boolean sleepSupported;
        public final boolean sleepAllowed;
        /** Supported, allowed and idle. */
        public final boolean sleepAvailable;
        /** Null when the host handed out no token. */
        public final String token;
        public final int tokenLifetimeSeconds;
        public final boolean accepted;

        PowerReply(Json.Obj json) {
            status = json.getInt("status");
            message = json.getString("message");
            sleepSupported = json.getBoolean("sleep_supported");
            sleepAllowed = json.getBoolean("sleep_allowed");
            sleepAvailable = json.getBoolean("sleep_available");
            token = json.isNull("token") ? null : json.getString("token");
            tokenLifetimeSeconds = json.getInt("token_lifetime_seconds");
            accepted = json.getBoolean("accepted");
        }

        public static PowerReply unavailable(boolean sleepSupported, boolean sleepAllowed) {
            return new PowerReply(Json.obj()
                    .put("status", 200)
                    .put("message", "")
                    .put("sleep_supported", sleepSupported)
                    .put("sleep_allowed", sleepAllowed)
                    .put("sleep_available", false)
                    .put("token", (String) null)
                    .put("token_lifetime_seconds", 0)
                    .put("accepted", false));
        }
    }

    /** The devices waiting to pair (GET /pairing/requests). Only with feature pairing.approve and Host control. */
    public List<NativePairing.Request> pairingRequests() throws NativeApiException {
        try {
            return NativePairing.parseRequests(call("pairing.requests", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("pairing requests", e);
        }
    }

    /**
     * Sends the PIN a waiting device shows (POST /pairing/approve) and answers that device's name once it has paired.
     * Blocks while the host finishes the handshake; a refusal is in the host's words.
     */
    public String approvePairing(String id, String pin) throws NativeApiException {
        try {
            Json.Obj request = Json.obj().put("id", id).put("pin", pin);
            return call("pairing.approve", request.toString()).getString("name");
        } catch (Json.SyntaxException e) {
            throw malformed("pairing approval", e);
        }
    }

    /** The running game's guests and the joins waiting (GET /session/guests). Only with feature session.guests. */
    public NativeGuests guests() throws NativeApiException {
        try {
            return NativeGuests.parse(call("guests", ""));
        } catch (Json.SyntaxException e) {
            throw malformed("guests", e);
        }
    }

    /**
     * Answers a join or manages a guest (POST /session/guests/...), as the device playing. {@code action} is
     * approve, deny, kick, revoke, permission or keyboard_mouse; {@code id} is -1 for keyboard_mouse back to this
     * device, and {@code permission} may be null except for permission. Answers the list as it is afterwards.
     */
    public NativeGuests guestAction(String action, int id, String permission) throws NativeApiException {
        try {
            Json.Obj request = Json.obj()
                    .put("action", action)
                    .put("id", id < 0 ? null : id);
            if (permission != null) request.put("permission", permission);
            return NativeGuests.parse(call("guests.action", request.toString()));
        } catch (Json.SyntaxException e) {
            throw malformed("guests", e);
        }
    }

    /**
     * Makes an invite to play over the internet (POST /session/guests/invites), with the PC's default permission
     * and lifetime. Only with feature session.guest-invites; the link is a secret, shown once and never logged.
     */
    public NativeGuests.Invite createInvite() throws NativeApiException {
        try {
            Json.Obj made = call("guests.invite", "");
            return new NativeGuests.Invite(made.getString("link"), made.getLong("expires"));
        } catch (Json.SyntaxException e) {
            throw malformed("invite", e);
        }
    }

    /** Ends a waiting device's request (POST /pairing/deny) and answers the devices still waiting. */
    public List<NativePairing.Request> denyPairing(String id) throws NativeApiException {
        try {
            return NativePairing.parseRequests(call("pairing.deny", id));
        } catch (Json.SyntaxException e) {
            throw malformed("pairing requests", e);
        }
    }

    /** Raw JSON envelope request used by Rust host-flow loops (`SleepFlow`, `PcPowerFlow`, `HostUpdateFlow`). */
    public String requestRaw(String op, String argument) {
        String envelope;
        try {
            envelope = transport.request(host, op, argument);
        } catch (NativeApiException e) {
            Json.Obj err = Json.obj()
                    .put("kind", e.getKind().name().toLowerCase(java.util.Locale.ROOT))
                    .put("message", e.getMessage() == null ? "Native API error" : e.getMessage())
                    .put("http_status", e.getHttpStatus())
                    .put("retry_after_ms", e.getRetryAfterMs());
            if (e.getCode() != null) err.put("code", e.getCode());
            if (e.getSetting() != null) err.put("setting", e.getSetting());
            if (e.getTitle() != null) err.put("title", e.getTitle());
            if (e.getNextStep() != null) err.put("next_step", e.getNextStep());
            if (e.getTechnicalDetail() != null) err.put("technical_detail", e.getTechnicalDetail());
            return Json.obj().put("error", err).toString();
        }
        if ("update".equals(op)) {
            try {
                KnownUpdates.record(host.hostUuid, NativePcPower.parseUpdate(decode(envelope)));
            } catch (NativeApiException | Json.SyntaxException ignored) {
            }
        } else if ("update.install".equals(op)) {
            try {
                KnownUpdates.installing(host.hostUuid, NativePcPower.parseUpdate(decode(envelope)));
            } catch (NativeApiException | Json.SyntaxException ignored) {
            }
        }
        return envelope;
    }

    /** Invokes an additive Native API op returning its unwrapped {@code ok} JSON object. */
    public Json.Obj callJson(String op, String argument) throws NativeApiException {
        return call(op, argument);
    }

    private Json.Obj call(String op, String argument) throws NativeApiException {
        return decode(transport.request(host, op, argument));
    }

    private static NativeSession parseSession(Json.Obj json) throws NativeApiException {
        try {
            return NativeSession.parse(json);
        } catch (Json.SyntaxException e) {
            throw malformed("session", e);
        }
    }

    private static NativeRadeon parseRadeon(Json.Obj json) throws NativeApiException {
        try {
            return NativeRadeon.parse(json);
        } catch (Json.SyntaxException e) {
            throw malformed("radeon", e);
        }
    }

    private static NativeApiException malformed(String what, Json.SyntaxException e) {
        return new NativeApiException(NativeApiException.Kind.MALFORMED, "The host's " + what + " reply: " + e.getMessage());
    }

    /** Unwraps {"ok": ...} or throws the {"error": ...} as an exception. */
    static Json.Obj decode(String envelope) throws NativeApiException {
        return decode(envelope, false);
    }

    private static Json.Obj decode(String envelope, boolean workspace) throws NativeApiException {
        try {
            Json.Obj json = workspace ? Json.parseObjectWithUnsignedLongs(envelope) : Json.parseObject(envelope);
            Json.Obj ok = json.optObject("ok");
            if (ok != null) {
                return ok;
            }
            Json.Obj error = json.optObject("error");
            if (error == null) {
                throw new NativeApiException(NativeApiException.Kind.MALFORMED, "Unrecognized native API reply");
            }
            throw new NativeApiException(NativeApiException.Kind.of(error.optString("kind")),
                    error.optString("message", "Native API error"), error.optInt("http_status", 0),
                    error.isNull("code") ? null : error.optString("code", null),
                    error.isNull("setting") ? null : error.optString("setting", null),
                    error.optLong("retry_after_ms"),
                    error.isNull("title") ? null : error.optString("title", null),
                    error.isNull("next_step") ? null : error.optString("next_step", null),
                    error.isNull("technical_detail") ? null : error.optString("technical_detail", null));
        } catch (Json.SyntaxException e) {
            if (workspace) throw new NativeApiException(NativeApiException.Kind.MALFORMED, "Invalid workspace reply");
            throw malformed("envelope", e);
        }
    }
}
