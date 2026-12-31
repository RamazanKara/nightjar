package com.limelight.nativeapi;

import static com.limelight.nativeapi.NativeApiFixtures.error;
import static com.limelight.nativeapi.NativeApiFixtures.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static com.limelight.nativeapi.NativeApiFixtures.session;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.Json;

import org.json.JSONObject;
import org.junit.After;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.util.Arrays;
import java.util.Collections;

public class NativeApiClientTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();
    private final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();

    @After
    public void tearDown() {
        ConsoleRepository.resetForTests();
    }

    private NativeApiClient client() {
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        return new NativeApiClient(transport, NativeApiFixtures.endpoint(host, "unique", NativeApiFixtures.crypto()));
    }

    @Test
    public void aLibraryKeepsTheGameIdentityAndCoverAndSurvivesTheCacheRoundTrip() throws Exception {
        transport.reply("pc", "library", ok(library("r5",
                game("steam-1", 11, "Portal", "steam:400", true), game("local-2", 12, "Notepad", null, false))));
        transport.reply("pc", "session", ok(NativeApiFixtures.IDLE));
        Json.Obj raw = client().library();
        assertEquals("r5", raw.getString("revision"));
        assertEquals(2, raw.getArray("games").length());

        java.io.File dir = temporary.newFolder();
        ComputerDetails host = NativeApiFixtures.nativeHost("pc", "PC", true);
        ConsoleRepository repo = new ConsoleRepository(dir, transport,
                c -> NativeApiFixtures.endpoint(c, "unique", NativeApiFixtures.crypto()), c -> null, () -> 5000L, null);
        ConsoleSnapshot live = repo.refresh(Collections.singletonList(host));
        ConsoleRepository.evictCacheForTests(dir);
        ConsoleSnapshot cached = repo.cached(Collections.singletonList(host));
        assertEquals(live.titles.size(), cached.titles.size());

        ConsoleSnapshot.Source portal = cached.host("pc").sources.get(0);
        assertEquals("steam-1", portal.installId);
        assertEquals(11, portal.appId);
        assertEquals("steam:400", portal.gameId);
        assertEquals("steam", portal.storeSource);
        assertEquals(Boolean.TRUE, portal.installed);
        assertTrue(portal.running);
        assertEquals("/api/native/v1/cover/steam-1", portal.coverPath);
        assertEquals("v1", portal.coverVersion);
        assertNull(cached.host("pc").sources.get(1).gameId);
        assertFalse(cached.host("pc").sources.get(1).running);
    }

    @Test
    public void aSessionListsWhatThisDeviceMayDo() throws Exception {
        transport.reply("pc", "session", ok(session("suspended", "you",
                "{\"install_id\":\"steam-1\",\"app_id\":11,\"title\":\"Portal\"}",
                "[{\"id\":\"resume\",\"allowed\":true},{\"id\":\"end\",\"allowed\":true},"
                        + "{\"id\":\"close_game\",\"allowed\":false,\"reason\":\"not_session_owner\"},"
                        + "{\"id\":\"teleport\",\"allowed\":true}]")));
        NativeSession session = client().session();
        assertEquals(NativeSession.State.SUSPENDED, session.state);
        assertEquals(NativeSession.Owner.YOU, session.owner);
        assertEquals("Portal", session.app.title);
        assertTrue(session.isActive());
        assertTrue(session.allows(NativeSession.ActionId.RESUME));
        assertTrue(session.allows(NativeSession.ActionId.END));
        assertFalse(session.allows(NativeSession.ActionId.CLOSE_GAME));
        assertEquals("not_session_owner", session.action(NativeSession.ActionId.CLOSE_GAME).reason);
        // Disconnect is not listed, and an action this client does not know is kept apart from the known ones.
        assertNull(session.action(NativeSession.ActionId.DISCONNECT));
        assertEquals(NativeSession.ActionId.UNKNOWN, session.actions.get(3).id);
    }

    @Test
    public void anIdleSessionAndAnUnknownStateAreNotActive() throws Exception {
        transport.reply("pc", "session", ok(NativeApiFixtures.IDLE));
        assertFalse(client().session().isActive());
        transport.reply("pc", "session", ok(session("holographic", "somebody", "null", "[]")));
        NativeSession session = client().session();
        assertEquals(NativeSession.State.UNKNOWN, session.state);
        assertEquals(NativeSession.Owner.UNKNOWN, session.owner);
        assertFalse(session.isActive());
    }

    @Test
    public void sessionActionsGoOutByTheirWireName() throws Exception {
        transport.reply("pc", "session_action", ok(NativeApiFixtures.IDLE));
        NativeApiClient client = client();
        client.sessionAction(NativeSession.ActionId.DISCONNECT);
        client.sessionAction(NativeSession.ActionId.END);
        client.sessionAction(NativeSession.ActionId.CLOSE_GAME);
        assertEquals(Arrays.asList("disconnect", "end", "close_game"), transport.arguments);
    }

    @Test
    public void theHostMenuOpensWithOneStrictRequestAndARefusalKeepsItsCode() throws Exception {
        transport.reply("pc", "couch_menu", ok("{\"open\":true}"));
        assertTrue(client().openCouchMenu());
        assertEquals(Collections.singletonList("pc|couch_menu"), transport.calls);
        assertEquals(Collections.singletonList("{\"open\":true}"), transport.arguments);

        transport.reply("pc", "couch_menu", "{\"error\":{\"kind\":\"api\",\"message\":\"Start a stream first.\","
                + "\"http_status\":409,\"code\":\"no_session\"}}");
        try {
            client().openCouchMenu();
            fail();
        } catch (NativeApiException e) {
            assertEquals(NativeApiException.Kind.API, e.getKind());
            assertEquals("no_session", e.getCode());
            assertEquals("Start a stream first.", e.getMessage());
        }
    }

    @Test
    public void theAudioSwitchesReadTheHostAndAWriteSendsOneChange() throws Exception {
        transport.reply("pc", "audio", ok(NativeApiFixtures.audioJson(true, false)));
        NativeAudio audio = client().audio();
        assertEquals(3, audio.revision);
        assertTrue(audio.changesEndWithStream);
        assertTrue(audio.get(NativeCapabilities.NIGHT_MODE).switchable());
        assertEquals(Boolean.TRUE, audio.get(NativeCapabilities.NIGHT_MODE).value);
        assertEquals(Boolean.FALSE, audio.get(NativeCapabilities.HEADPHONE_SURROUND).value);
        assertNull(audio.get("audio.loudness"));

        transport.reply("pc", "audio_write", ok(NativeApiFixtures.audioJson(true, true)));
        NativeAudio changed = client().writeAudio(NativeCapabilities.HEADPHONE_SURROUND, true);
        assertEquals(Boolean.TRUE, changed.get(NativeCapabilities.HEADPHONE_SURROUND).value);
        assertEquals(Arrays.asList("pc|audio", "pc|audio_write"), transport.calls);
        // The host's AudioWrite: one change, a boolean, nothing else.
        JSONObject sent = new JSONObject(transport.arguments.get(1));
        assertEquals(1, sent.length());
        assertEquals(1, sent.getJSONArray("changes").length());
        JSONObject change = sent.getJSONArray("changes").getJSONObject(0);
        assertEquals(2, change.length());
        assertEquals("audio.headphone_surround", change.getString("id"));
        assertEquals(Boolean.TRUE, change.get("value"));

        // Without a stream the host lists both, but neither can change.
        transport.reply("pc", "audio", ok(NativeApiFixtures.AUDIO_WITHOUT_STREAM));
        NativeAudio idle = client().audio();
        assertFalse(idle.get(NativeCapabilities.NIGHT_MODE).switchable());
        assertEquals("no_session", idle.get(NativeCapabilities.NIGHT_MODE).reason);

        transport.reply("pc", "audio_write", "{\"error\":{\"kind\":\"api\",\"message\":\"Not your stream.\","
                + "\"http_status\":409,\"code\":\"not_session_owner\"}}");
        try {
            client().writeAudio(NativeCapabilities.NIGHT_MODE, false);
            fail();
        } catch (NativeApiException e) {
            assertEquals("not_session_owner", e.getCode());
        }
    }

    @Test
    public void anAudioSwitchNeedsTheHostsFeatureAndViewOrLaunch() {
        String features = "\"features\":[\"audio.night_mode\"]";
        assertTrue(NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,\"permissions\":{\"view\":true},"
                + features + "}")).offersAudio(NativeCapabilities.NIGHT_MODE));
        assertTrue(NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,\"permissions\":{\"launch\":true},"
                + features + "}")).offersAudio(NativeCapabilities.NIGHT_MODE));
        assertFalse("listing only", NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,"
                + "\"permissions\":{\"list\":true}," + features + "}")).offersAudio(NativeCapabilities.NIGHT_MODE));
        assertFalse("not advertised", NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,"
                + "\"permissions\":{\"view\":true}," + features + "}")).offersAudio(NativeCapabilities.HEADPHONE_SURROUND));
    }

    @Test
    public void invitesNeedTheHostsFeatureAndApproveNewDevicesOrHostControl() {
        String features = "\"features\":[\"session.guest-invites\"]";
        assertTrue(NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,\"permissions\":{\"pairing_approve\":true},"
                + features + "}")).mayInvite());
        assertTrue(NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,\"permissions\":{\"host_control\":true},"
                + features + "}")).mayInvite());
        assertFalse("a guest may not", NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,"
                + "\"permissions\":{\"view\":true,\"launch\":true}," + features + "}")).mayInvite());
        assertFalse("not offered", NativeCapabilities.parse(Json.parseObject("{\"api_version\":1,"
                + "\"permissions\":{\"host_control\":true},\"features\":[]}")).mayInvite());
    }

    @Test
    public void resumeIsTheLaunchPathAndNotASessionAction() {
        for (NativeSession.ActionId id : new NativeSession.ActionId[] {NativeSession.ActionId.RESUME,
                NativeSession.ActionId.UNKNOWN}) {
            try {
                client().sessionAction(id);
                fail(id.name());
            } catch (NativeApiException e) {
                assertEquals(NativeApiException.Kind.INVALID_ARGUMENT, e.getKind());
            }
        }
        assertTrue(transport.calls.isEmpty());
    }

    @Test
    public void anApiErrorKeepsItsCodeSettingAndRetryDelay() {
        transport.reply("pc", "radeon_write", "{\"error\":{\"kind\":\"api\",\"message\":\"Turn on Host control.\","
                + "\"http_status\":403,\"code\":\"host_control_required\",\"setting\":\"chill.enabled\","
                + "\"retry_after_ms\":250}}");
        try {
            client().writeRadeon(1, Collections.singletonList(new NativeRadeon.Change("chill.enabled", true)));
            fail();
        } catch (NativeApiException e) {
            assertEquals(NativeApiException.Kind.API, e.getKind());
            assertEquals("Turn on Host control.", e.getMessage());
            assertEquals(403, e.getHttpStatus());
            assertEquals("host_control_required", e.getCode());
            assertEquals("chill.enabled", e.getSetting());
            assertEquals(250, e.getRetryAfterMs());
            assertFalse(e.isUnreachable());
        }
    }

    @Test
    public void pairingRequestsAreReadAndARefusalKeepsTheHostsCode() throws Exception {
        transport.reply("pc", "pairing.requests", NativeApiFixtures.ok(
                "{\"requests\":[{\"id\":\"a1\",\"name\":\"TV\",\"address\":\"192.168.6.116\",\"age_seconds\":12}]}"));
        NativePairing.Request request = client().pairingRequests().get(0);
        assertEquals("a1", request.id);
        assertEquals("TV", request.name);
        assertEquals("192.168.6.116", request.address);
        assertEquals(12, request.ageSeconds);

        transport.reply("pc", "pairing.approve", NativeApiFixtures.ok("{\"name\":\"TV\"}"));
        assertEquals("TV", client().approvePairing("a1", "1234"));
        JSONObject sent = new JSONObject(transport.arguments.get(1));
        assertEquals("a1", sent.getString("id"));
        assertEquals("1234", sent.getString("pin"));

        transport.reply("pc", "pairing.approve", "{\"error\":{\"kind\":\"api\",\"message\":\"That is not the PIN TV shows.\","
                + "\"http_status\":422,\"code\":\"wrong_pin\"}}");
        try {
            client().approvePairing("a1", "0000");
            fail();
        } catch (NativeApiException e) {
            assertEquals("That is not the PIN TV shows.", e.getMessage());
            assertEquals(422, e.getHttpStatus());
        }

        transport.reply("pc", "pairing.deny", NativeApiFixtures.ok("{\"requests\":[]}"));
        assertTrue(client().denyPairing("a1").isEmpty());
    }

    @Test
    public void transportAndMalformedFailuresAreTold() {
        transport.reply("pc", "library", error("certificate_mismatch", "pinned certificate changed"));
        try {
            client().library();
            fail();
        } catch (NativeApiException e) {
            assertEquals(NativeApiException.Kind.CERTIFICATE_MISMATCH, e.getKind());
        }
        transport.reply("pc", "library", error("network", "timed out"));
        try {
            client().library();
            fail();
        } catch (NativeApiException e) {
            assertTrue(e.isUnreachable());
        }
        for (String garbage : new String[] {"not json", "{}", "{\"ok\":{\"revision\":\"x\"}}"}) {
            transport.reply("pc", "library", garbage);
            try {
                client().library();
                fail(garbage);
            } catch (NativeApiException e) {
                assertEquals(garbage, NativeApiException.Kind.MALFORMED, e.getKind());
            }
        }
    }

    @Test
    public void radeonStateParsesTheFiveControlStatesAndKeepsValuesTyped() throws Exception {
        transport.reply("pc", "radeon", ok("{\"revision\":3,\"state\":\"configurable\",\"host_control\":true,"
                + "\"writable_now\":true,\"gpus\":[{\"id\":9,\"name\":\"RX 7900 XT\",\"driver\":\"24.1\",\"settings\":["
                + "{\"id\":\"chill.enabled\",\"group\":\"chill\",\"kind\":\"toggle\",\"state\":\"configurable\","
                + "\"value\":false,\"restore\":{\"original\":false,\"written\":true}},"
                + "{\"id\":\"chill.max\",\"group\":\"chill\",\"kind\":\"integer\",\"state\":\"read_only\",\"value\":144,"
                + "\"range\":{\"min\":30,\"max\":240,\"step\":1},\"unit\":\"fps\",\"reason\":\"driver\"},"
                + "{\"id\":\"scaling\",\"group\":\"display\",\"kind\":\"choice\",\"state\":\"needs_external_setup\","
                + "\"value\":\"off\",\"options\":[{\"value\":\"off\",\"label\":\"Off\"}],\"message\":\"Use Adrenalin.\"},"
                + "{\"id\":\"a\",\"group\":\"g\",\"kind\":\"toggle\",\"state\":\"unsupported\"},"
                + "{\"id\":\"b\",\"group\":\"g\",\"kind\":\"toggle\",\"state\":\"temporarily_unavailable\","
                + "\"value\":{\"weird\":1}},"
                + "{\"id\":\"c\",\"group\":\"g\",\"kind\":\"toggle\",\"state\":\"from_the_future\"}]}]}"));
        NativeRadeon radeon = client().radeon();
        assertEquals(NativeRadeon.ControlState.CONFIGURABLE, radeon.state);
        assertTrue(radeon.hostControl);
        assertTrue(radeon.writableNow);
        NativeRadeon.Gpu gpu = radeon.gpus.get(0);
        assertEquals(9, gpu.id);
        NativeRadeon.Setting chill = gpu.settings.get(0);
        assertTrue(chill.isConfigurable());
        assertEquals(Boolean.FALSE, chill.value);
        assertEquals(Boolean.TRUE, chill.restore.written);
        NativeRadeon.Setting max = gpu.settings.get(1);
        assertEquals(NativeRadeon.ControlState.READ_ONLY, max.state);
        assertEquals(Long.valueOf(144), max.value);
        assertEquals(240, max.range.max);
        assertEquals("fps", max.unit);
        NativeRadeon.Setting scaling = gpu.settings.get(2);
        assertEquals(NativeRadeon.ControlState.NEEDS_EXTERNAL_SETUP, scaling.state);
        assertEquals("off", scaling.value);
        assertEquals("Off", scaling.options.get(0).label);
        assertEquals("Use Adrenalin.", scaling.message);
        assertEquals(NativeRadeon.ControlState.UNSUPPORTED, gpu.settings.get(3).state);
        // A value of a shape this client does not know is left out, as the host's own types do.
        assertEquals(NativeRadeon.ControlState.TEMPORARILY_UNAVAILABLE, gpu.settings.get(4).state);
        assertNull(gpu.settings.get(4).value);
        assertEquals(NativeRadeon.ControlState.UNKNOWN, gpu.settings.get(5).state);
    }

    @Test
    public void aRadeonWriteIsOneGpuAndTypedChanges() throws Exception {
        transport.reply("pc", "radeon_write", ok("{\"revision\":4,\"state\":\"configurable\",\"host_control\":true,"
                + "\"writable_now\":true,\"gpus\":[]}"));
        transport.reply("pc", "radeon_restore", ok("{\"revision\":5,\"state\":\"configurable\",\"host_control\":true,"
                + "\"writable_now\":true,\"gpus\":[]}"));
        NativeApiClient client = client();
        assertEquals(4, client.writeRadeon(9, Arrays.asList(new NativeRadeon.Change("chill.enabled", true),
                new NativeRadeon.Change("chill.max", 90L), new NativeRadeon.Change("scaling", "fsr"))).revision);
        JSONObject sent = new JSONObject(transport.arguments.get(0));
        assertEquals(9, sent.getLong("gpu"));
        assertEquals(true, sent.getJSONArray("changes").getJSONObject(0).get("value"));
        assertEquals(90, sent.getJSONArray("changes").getJSONObject(1).getLong("value"));
        assertEquals("fsr", sent.getJSONArray("changes").getJSONObject(2).get("value"));
        assertEquals(5, client.restoreRadeon().revision);
        assertEquals(Arrays.asList("pc|radeon_write", "pc|radeon_restore"), transport.calls);
    }

    @Test
    public void aRadeonGpuIdIsASigned32BitNumberAndAWiderOneIsMalformed() throws Exception {
        // The host's adapter id matches /api/hardware-metrics: signed, so a negative id is a real id.
        transport.reply("pc", "radeon", ok("{\"revision\":1,\"state\":\"configurable\",\"host_control\":true,"
                + "\"writable_now\":true,\"gpus\":[{\"id\":-2147483648,\"settings\":[]},{\"id\":2147483647,\"settings\":[]},"
                + "{\"id\":-12,\"settings\":[]}]}"));
        NativeRadeon radeon = client().radeon();
        assertEquals(Integer.MIN_VALUE, radeon.gpus.get(0).id);
        assertEquals(Integer.MAX_VALUE, radeon.gpus.get(1).id);
        assertEquals(-12, radeon.gpus.get(2).id);
        for (String id : new String[] {"2147483648", "-2147483649", "9223372036854775807"}) {
            transport.reply("pc", "radeon", ok("{\"revision\":1,\"state\":\"configurable\",\"gpus\":[{\"id\":" + id + "}]}"));
            try {
                client().radeon();
                fail(id);
            } catch (NativeApiException e) {
                assertEquals(id, NativeApiException.Kind.MALFORMED, e.getKind());
            }
        }
        transport.reply("pc", "radeon_write", ok("{\"revision\":2,\"state\":\"configurable\",\"gpus\":[]}"));
        client().writeRadeon(-12, Collections.singletonList(new NativeRadeon.Change("chill.enabled", true)));
        assertEquals(-12, new JSONObject(transport.arguments.get(transport.arguments.size() - 1)).getInt("gpu"));
    }

    private static String capabilities(boolean hostControl) {
        return ok("{\"api_version\":1,\"host\":{\"name\":\"GAMING-PC\",\"version\":\"3.0.0\",\"unique_id\":\"U\"},"
                + "\"features\":[\"library\",\"session.close_game\"],\"permissions\":{\"list\":true,\"view\":true,"
                + "\"launch\":true,\"host_control\":" + hostControl + "}}");
    }

    @Test
    public void capabilitiesCarryTheDevicePermissions() throws Exception {
        transport.reply("pc", "capabilities", capabilities(false));
        NativeCapabilities caps = client().capabilities();
        assertEquals("GAMING-PC", caps.hostName);
        assertTrue(caps.launch && caps.view && caps.list);
        assertFalse(caps.hostControl);
        assertTrue(caps.features.contains("session.close_game"));
    }

    @Test
    public void anInviteIsAskedWithThePcsDefaults() throws Exception {
        transport.reply("pc", "guests.invite", ok("{\"id\":4,\"link\":\"rubylight://invite#v=1\",\"expires\":1800000000,"
                + "\"permission\":\"controller\"}"));
        NativeGuests.Invite made = client().createInvite();
        assertEquals("rubylight://invite#v=1", made.link);
        assertEquals(1_800_000_000L, made.expires);
        assertEquals(java.util.Collections.singletonList("pc|guests.invite"), transport.calls);
        assertEquals(java.util.Collections.singletonList(""), transport.arguments);
    }

    @Test
    public void closeGameNeedsHostControlAndOtherwiseDoesNothing() throws Exception {
        transport.reply("pc", "capabilities", capabilities(false));
        assertFalse(client().closeGameIfAllowed());
        assertEquals(java.util.Collections.singletonList("pc|capabilities"), transport.calls);

        transport.calls.clear();
        transport.reply("pc", "capabilities", capabilities(true));
        transport.reply("pc", "session_action", ok(NativeApiFixtures.IDLE));
        assertTrue(client().closeGameIfAllowed());
        assertEquals(java.util.Arrays.asList("close_game"), transport.arguments.subList(transport.arguments.size() - 1,
                transport.arguments.size()));
    }

    @Test
    public void closeGameTurnedDownByTheHostAfterwardsIsNotAnError() throws Exception {
        transport.reply("pc", "capabilities", capabilities(true));
        transport.reply("pc", "session_action", "{\"error\":{\"kind\":\"status\",\"message\":\"x\",\"http_status\":403,"
                + "\"code\":\"host_control_required\"}}");
        assertFalse(client().closeGameIfAllowed());
        transport.reply("pc", "session_action", error("network", "down"));
        try {
            client().closeGameIfAllowed();
            fail("a network failure is an error");
        } catch (NativeApiException e) {
            assertEquals(NativeApiException.Kind.NETWORK, e.getKind());
        }
    }

    @Test
    public void aScopedRefusalNeverAuthorizesAnotherRunOfTheSameGame() throws Exception {
        String run = "11.b4ee41d4-887d-4c70-8b78-ff9b54b7af35.1";
        transport.reply("pc", "capabilities", capabilities(true)
                .replace("session.close_game", "session.targeted_quit"));
        transport.reply("pc", "close_game_target", "{\"error\":{\"kind\":\"status\",\"message\":\"changed\","
                + "\"http_status\":409,\"code\":\"not_session_owner\"}}");
        transport.reply("pc", "library", ok(library("2", game("t-portal", 11, "Portal", null, true))));
        NvApp portal = new NvApp("Portal", 11, false);
        portal.setStableId("t-portal");
        NativeApiException refused = org.junit.Assert.assertThrows(NativeApiException.class,
                () -> client().closeGameIfAllowed(portal, run));
        assertEquals(409, refused.getHttpStatus());
        assertEquals(Arrays.asList("pc|capabilities", "pc|close_game_target"), transport.calls);
        assertEquals(run, transport.arguments.get(1));
    }

    @Test
    public void aConfirmedQuitOfAnotherDevicesGameGoesOnToCancelOnlyWhileThatGameRuns() throws Exception {
        transport.reply("pc", "capabilities", capabilities(true));
        transport.reply("pc", "session_action", "{\"error\":{\"kind\":\"status\",\"message\":\"x\",\"http_status\":409,"
                + "\"code\":\"not_session_owner\"}}");
        NvApp portal = new NvApp("Portal", 11, false);
        portal.setStableId("t-portal");
        transport.reply("pc", "library", ok(library("1", game("t-portal", 11, "Portal", null, true))));
        assertFalse(client().closeGameIfAllowed(portal));

        // Leaving a stream asks nobody, so there the host's refusal stands; so does it once another game runs.
        assertNotOwner(null);
        transport.reply("pc", "library", ok(library("2", game("t-portal", 11, "Portal", null, false),
                game("t-zelda", 12, "Zelda", null, true))));
        assertNotOwner(portal);
        transport.reply("pc", "library", ok(library("3", game("t-other", 11, "Portal", null, true))));
        assertNotOwner(portal);
    }

    private void assertNotOwner(NvApp named) {
        try {
            client().closeGameIfAllowed(named);
            fail("another device's game is not quit unasked");
        } catch (NativeApiException e) {
            assertEquals("not_session_owner", e.getCode());
        }
    }

    @Test
    public void wakeKeepsEachTargetAndRefusesAReplyWithoutTargets() throws Exception {
        transport.reply("pc", "wake", ok("{\"revision\":1,\"primary\":\"02:3c:5a:b7:2d:6e\",\"targets\":["
                + "{\"mac\":\"02:3c:5a:b7:2d:6e\",\"kind\":\"ethernet\",\"connected\":true,\"route\":true,"
                + "\"broadcasts\":[\"192.168.6.255\"],\"state\":\"ready\",\"checks\":[]}]}"));
        NativeWake wake = client().wake();
        assertEquals("02:3c:5a:b7:2d:6e", wake.primary);
        assertEquals(1, wake.targets.size());
        assertEquals("ethernet", wake.targets.get(0).kind);
        assertTrue(wake.targets.get(0).route && wake.targets.get(0).connected);
        assertEquals(Collections.singletonList("192.168.6.255"), wake.targets.get(0).broadcasts);
        assertEquals("pc|wake", transport.calls.get(transport.calls.size() - 1));

        transport.reply("pc", "wake", ok("{\"revision\":1,\"primary\":null}"));
        try {
            client().wake();
            fail("a reply without targets is malformed");
        } catch (NativeApiException e) {
            assertEquals(NativeApiException.Kind.MALFORMED, e.getKind());
        }
    }
}
