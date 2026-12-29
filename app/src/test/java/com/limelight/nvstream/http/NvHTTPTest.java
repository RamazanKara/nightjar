package com.limelight.nvstream.http;

import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.NightjarHttpJni;

import org.junit.Test;
import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.io.StringReader;
import java.util.LinkedList;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertThrows;
import static org.junit.Assert.assertTrue;

public class NvHTTPTest {
    @Test
    public void launchLookupUsesTheFirstExactMatchAndTheWholeCatalogueForRoles() throws Exception {
        // This host identifies Disconnect Monitor by UUID alone. NvApp trims decoded entities.
        String monitor = "9a1c5a25-58fe-40e0-b9aa-7d3f00000002";
        String list = TestHosts.serverInfo("butterpollo-monitor-applist.xml")
                .replace("<ID>2147483502</ID>", "<ID>314</ID>")
                .replace(monitor, "&#x1c;" + monitor + "&#x1c;")
                .replace("</root>",
                "<App><ID>7</ID><UUID> Game </UUID><AppTitle>Game &amp; tools</AppTitle><IDX>4</IDX>"
                + "<ArtVersion>v2</ArtVersion><IsHdrSupported>1</IsHdrSupported></App>"
                + "<App><ID>8</ID><UUID>Game</UUID></App></root>");
        try (TestHttpServer server = new TestHttpServer(req -> TestHttpServer.Response.xml(200, list));
             NvHTTP http = server.newClient()) {
            http.setHostCapabilities(TestHosts.rubylight());
            assertNull(http.getAppByUuid(null));
            assertNull(http.getAppByUuid(""));
            assertTrue(server.requests().isEmpty());
            assertNull(http.getAppByUuid("game"));
            assertNull(http.getAppById(99));
            NvApp game = http.getAppByUuid("Game");
            assertEquals(7, game.getAppId());
            assertEquals("Game", game.getAppUuid());
            assertEquals("Game & tools", game.getAppName());
            assertEquals(4, game.getHostIndex());
            assertEquals("v2", game.getArtVersion());
            assertTrue(game.isHdrSupported());
            assertEquals(314, http.getAppByUuid(monitor).getAppId());
            assertEquals(NvApp.Role.REMOTE_MONITOR, http.getAppById(2147483501).getRole());
            assertEquals(NvApp.Role.REMOTE_MONITOR, http.getAppList().getFirst().getRole());
            http.setHostCapabilities(TestHosts.fixture("sunshine-serverinfo.xml"));
            assertEquals(NvApp.Role.STREAM, http.getAppById(2147483501).getRole());
        }
    }

    @Test
    public void launchLookupDistinguishesBadWireDataFromInvalidXmlAfterAMatch() throws Exception {
        byte[] invalidUtf8 = {(byte) 0xff};
        String truncated = "<root status_code=\"200\"><App><ID>7</ID></App>";
        try (TestHttpServer server = new TestHttpServer(req -> TestHttpServer.Response.bytes(200, "text/xml", invalidUtf8));
             NvHTTP http = server.newClient()) {
            assertThrows(IOException.class, () -> http.getAppById(7));
        }
        try (TestHttpServer server = new TestHttpServer(req -> TestHttpServer.Response.xml(200, truncated));
             NvHTTP http = server.newClient()) {
            assertThrows(XmlPullParserException.class, () -> http.getAppById(7));
        }
    }

    @Test
    public void aRefusalKeepsTheReasonThePcNames() throws Exception {
        for (String named : new String[] {"", ",\"refusal\":\"other_account\""}) {
            try {
                NvHttpJson.unwrapOkObj("{\"error\":{\"kind\":\"status\",\"message\":\"host error 503: No\","
                        + "\"http_status\":503,\"error_code\":503,\"error_message\":\"No\"" + named + "}}", true);
                org.junit.Assert.fail();
            } catch (HostHttpResponseException refused) {
                assertEquals(503, refused.getErrorCode());
                assertEquals("No", refused.getErrorMessage());
                assertEquals(!named.isEmpty(), refused.isOtherAccount());
            }
        }
    }

    @Test
    public void liveServerInfoAddsMetadataWithoutReplacingTheManagersConfirmedEndpoint() throws Exception {
        String xml = "<root status_code=\"200\"><uniqueid>stable</uniqueid>"
                + "<state>MJOLNIR_STATE_SERVER_FREE</state><GfeVersion>3.23.0.74</GfeVersion>"
                + "<mac>00:00:00:00:00:00</mac><LocalIP>192.0.2.77</LocalIP></root>";
        Json.Obj raw = NvHttpJson.unwrapOkObj(NightjarHttpJni.parseServerInfoXml(xml, 47989, false), true);
        // A standalone lookup has only the PC's advertised address.
        assertEquals(new ComputerDetails.AddressTuple("192.0.2.77", 47989),
                NvHttpJson.detailsFromSnapshot(raw, 47989).localAddress);

        ComputerDetails merged = new ComputerDetails();
        ComputerDetails.AddressTuple confirmed = new ComputerDetails.AddressTuple("127.0.0.1", 48020);
        merged.localAddress = confirmed;
        merged.macAddress = "02:00:00:00:00:01";
        merged.pairState = PairingManager.PairState.PAIRED;
        NvHTTP.applyServerInfoSnapshot(merged, raw);

        assertSame(confirmed, merged.localAddress);
        assertEquals("02:00:00:00:00:01", merged.macAddress);
        assertEquals(PairingManager.PairState.PAIRED, merged.pairState);
        assertTrue(merged.sessionIdle);
        assertTrue(merged.nvidiaServer);
    }

    @Test
    public void appListStripsLegacyOrderZeroWidthPrefixFromAppTitle() throws Exception {
        LinkedList<NvApp> apps = NvHTTP.getAppListByReader(new StringReader(
                "<root status_code=\"200\">" +
                        "<App><ID>1</ID><AppTitle>&#x200b;&#x200c;MoonDeckStream</AppTitle></App>" +
                        "<App><ID>2</ID><AppTitle>Desktop</AppTitle></App>" +
                        "</root>"));
        assertEquals(2, apps.size());
        assertEquals("MoonDeckStream", apps.get(0).getAppName());
        assertEquals("Desktop", apps.get(1).getAppName());
    }

    @Test
    public void fetchedServerInfoNeedsNoSecondXmlParse() throws Exception {
        String xml = TestHosts.serverInfo("rubylight-serverinfo.xml");
        AtomicInteger parses = new AtomicInteger();
        try (TestHttpServer server = new TestHttpServer(req -> TestHttpServer.Response.xml(200, xml));
             NvHTTP http = new NvHTTP(new ComputerDetails.AddressTuple("127.0.0.1", server.httpPort()),
                     server.httpsPort(), "0123456789abcdef", null, null, (raw, port, strict) -> {
                 parses.incrementAndGet();
                 return NightjarHttpJni.parseServerInfoXml(raw, port, strict);
             })) {
            String fetched = http.getServerInfo(true);
            assertEquals(xml, fetched);
            assertEquals(0, http.getCurrentGame(fetched));
            assertEquals(0, http.getComputerDetails(fetched).runningGameId);
            assertEquals(0, parses.get());
        }
    }

    @Test
    public void serverInfoGettersReuseParsedSnapshotUntilXmlChanges() throws Exception {
        String xmlA = "<root status_code=\"200\">" +
                "<appversion>7.1.431.-1</appversion>" +
                "<GfeVersion>3.23.0.74</GfeVersion>" +
                "<PairStatus>1</PairStatus>" +
                "<ServerCodecModeSupport>259</ServerCodecModeSupport>" +
                "<currentgame>42</currentgame>" +
                "<state>SUNSHINE_SERVER_BUSY</state>" +
                "</root>";
        String xmlB = "<root status_code=\"200\">" +
                "<appversion>7.1.432.-1</appversion>" +
                "<PairStatus>0</PairStatus>" +
                "<ServerCodecModeSupport>3</ServerCodecModeSupport>" +
                "<currentgame>0</currentgame>" +
                "</root>";

        AtomicInteger parseCalls = new AtomicInteger();
        try (NvHTTP http = new NvHTTP(new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984,
                "0123456789abcdef", null, null, (raw, port, strict) -> {
            parseCalls.incrementAndGet();
            return NightjarHttpJni.parseServerInfoXml(raw, port, strict);
        })) {
            assertEquals("7.1.431.-1", http.getServerVersion(xmlA));
            assertEquals(PairingManager.PairState.PAIRED, http.getPairState(xmlA));
            assertEquals(259L, http.getServerCodecModeSupport(xmlA));
            assertEquals(42, http.getCurrentGame(xmlA));
            assertEquals(1, parseCalls.get());
            // A partial parse lacks the unique ID required for a full computer snapshot.
            assertThrows(XmlPullParserException.class, () -> http.getComputerDetails(xmlA));
            assertEquals(2, parseCalls.get());

            assertEquals("7.1.432.-1", http.getServerVersion(xmlB));
            assertEquals(PairingManager.PairState.NOT_PAIRED, http.getPairState(xmlB));
            assertEquals(3L, http.getServerCodecModeSupport(xmlB));
            assertEquals(0, http.getCurrentGame(xmlB));
            assertEquals(3, parseCalls.get());
        }
    }
}
