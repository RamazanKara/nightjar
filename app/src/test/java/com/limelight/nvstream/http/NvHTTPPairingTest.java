package com.limelight.nvstream.http;

import android.app.Application;

import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.jni.NightjarHostsJni;

import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowBuild;

import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;
import java.util.stream.Collectors;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class NvHTTPPairingTest {
    private static final String SERVER_INFO =
            "<root status_code=\"200\"><uniqueid>host-1</uniqueid><state>SUNSHINE_SERVER_FREE</state>"
                    + "<PairStatus>0</PairStatus><appversion>7.1.431.-1</appversion></root>";

    private static JSONObject pairLink(NvHTTP http, long manager, String key, String uri, boolean pinned)
            throws Exception {
        return new JSONObject(NightjarHostsJni.hostFlowPair(
                http.httpHandle(), manager, NightjarHostsJni.hostManagerGetSnapshot(manager, key),
                2, "", "", uri, pinned, false));
    }

    @Test
    public void aFailedPinWriteNeverPublishesTheCertificate() throws Exception {
        Path dir = Files.createTempDirectory(RuntimeEnvironment.getApplication().getFilesDir().toPath(), "pair-");
        Path registry = dir.resolve("hosts.json");
        Files.writeString(registry, "[{\"unique_id\":\"pc\",\"name\":\"PC\"}]");
        long manager = NightjarHostsJni.hostManagerOpen(dir.toString(), "", "", "", new String[0]);
        assertTrue(manager > 0);
        try {
            String before = NightjarHostsJni.hostManagerGetSnapshot(manager, "pc");
            assertNotNull(before);
            byte[] der = TestHttpServer.otherCert().getEncoded();
            assertFalse(NightjarHostsJni.hostManagerSavePairing(manager, "missing", der));
            Files.delete(registry);
            Files.createDirectory(registry);
            assertFalse(NightjarHostsJni.hostManagerSavePairing(manager, before, der));
            assertEquals(before, NightjarHostsJni.hostManagerGetSnapshot(manager, "pc"));
            Files.delete(registry);
            assertTrue(NightjarHostsJni.hostManagerSavePairing(manager, before, der));
            assertTrue(Files.isRegularFile(registry));
        } finally {
            NightjarHostsJni.hostManagerDestroy(manager);
        }
    }

    @Test
    public void changingRoutesDuringPairingRejectsTheOldCertificate() throws Exception {
        Path dir = Files.createTempDirectory(RuntimeEnvironment.getApplication().getFilesDir().toPath(), "route-");
        Files.writeString(dir.resolve("hosts.json"), "[{\"unique_id\":\"pc\",\"name\":\"PC\"}]");
        long manager = NightjarHostsJni.hostManagerOpen(dir.toString(), "", "", "", new String[0]);
        assertTrue(manager > 0);
        try {
            assertTrue(NightjarHostsJni.hostManagerPinAddress(manager, "pc", "192.0.2.1", 47989));
            String before = NightjarHostsJni.hostManagerGetSnapshot(manager, "pc");
            assertTrue(NightjarHostsJni.hostManagerPinAddress(manager, "pc", "192.0.2.2", 47989));
            String after = NightjarHostsJni.hostManagerGetSnapshot(manager, "pc");
            byte[] der = TestHttpServer.otherCert().getEncoded();
            assertFalse(NightjarHostsJni.hostManagerSavePairing(manager, before, der));
            assertEquals(after, NightjarHostsJni.hostManagerGetSnapshot(manager, "pc"));
            assertTrue(NightjarHostsJni.hostManagerSavePairing(manager, after, der));
        } finally {
            NightjarHostsJni.hostManagerDestroy(manager);
        }
    }

    @Test
    public void linkPairingChecksTheSelectedSiblingAndItsOwnCertificate() throws Exception {
        AtomicReference<String> info = new AtomicReference<>(SERVER_INFO);
        try (TestHttpServer server = new TestHttpServer(req -> TestHttpServer.Response.xml(200,
                "/serverinfo".equals(req.path) ? info.get() : "<root status_code=\"200\"><paired>0</paired></root>"));
             NvHTTP http = server.newClient(false)) {
            String key = "host-1#" + server.httpPort();
            Path dir = RuntimeEnvironment.getApplication().getFilesDir().toPath();
            Files.writeString(dir.resolve("hosts.json"), "[{\"unique_id\":\"host-1\",\"name\":\"First\"},"
                    + "{\"unique_id\":\"" + key + "\",\"nightjar_sibling_of\":\"host-1\",\"name\":\"Second\","
                    + "\"address\":\"127.0.0.1\",\"http_port\":" + server.httpPort() + "}]");
            long manager = NightjarHostsJni.hostManagerOpen(dir.toString(), "", "", "", new String[0]);
            assertTrue(manager > 0);
            try {
                byte[] first = TestHttpServer.otherCert().getEncoded();
                byte[] second = server.serverCert().getEncoded();
                String uri = "rubylight://pair?v=1&host=127.0.0.1&port=" + server.httpPort() + "&otp=4821&fp=";
                MessageDigest sha = MessageDigest.getInstance("SHA-256");
                String link = uri + HexFormat.of().formatHex(sha.digest(second));
                String original = NightjarHostsJni.hostManagerGetSnapshot(manager, "host-1");
                assertFalse(NightjarHostsJni.hostManagerPinAddress(manager, "host-1", "127.0.0.1",
                        server.httpPort()));
                assertEquals(original, NightjarHostsJni.hostManagerGetSnapshot(manager, "host-1"));
                assertTrue(NightjarHostsJni.hostManagerSavePairing(manager,
                        NightjarHostsJni.hostManagerGetSnapshot(manager, "host-1"), first));

                // The unpaired sibling must reach the handshake even though the plain key has another pin.
                assertFalse(pairLink(http, manager, key, link, false).getBoolean("ok"));
                assertTrue(server.requests().stream().anyMatch(req -> "/pair".equals(req.path)));
                assertEquals(7, pairLink(http, manager, "host-1", link, false).getInt("kind"));

                assertTrue(NightjarHostsJni.hostManagerSavePairing(manager,
                        NightjarHostsJni.hostManagerGetSnapshot(manager, key), second));
                http.setServerCert(server.serverCert());
                info.set(SERVER_INFO.replace("PairStatus>0", "PairStatus>1"));
                JSONObject paired = pairLink(http, manager, key, link, true);
                assertTrue(paired.toString(), paired.getBoolean("ok"));
                assertArrayEquals(second, java.util.Base64.getDecoder().decode(paired.getString("cert_b64")));
                String wrong = uri + HexFormat.of().formatHex(sha.digest(first));
                assertEquals(7, pairLink(http, manager, key, wrong, true).getInt("kind"));
                info.set(info.get().replace("host-1", key));
                assertEquals(4, pairLink(http, manager, key, link, true).getInt("kind"));
            } finally {
                NightjarHostsJni.hostManagerDestroy(manager);
            }
        }
    }

    @Test
    public void pairingRequestsPreserveDeviceNamesWithoutAddingQueryParameters() throws Exception {
        try (TestHttpServer server = new TestHttpServer(req -> {
            if ("/serverinfo".equals(req.path)) {
                return TestHttpServer.Response.xml(200, SERVER_INFO);
            }
            return TestHttpServer.Response.xml(200, "<root status_code=\"200\"><paired>0</paired></root>");
        })) {
            for (String model : new String[] {"Odin2 Portal", "SM-F956B", "München's handheld",
                    "Model &uniqueid=other+50%#"}) {
                ShadowBuild.setModel(model);
                NvHTTP http = server.newClient("client", false, NativeApiFixtures.crypto());
                int before = server.requests().size();
                JSONObject pinRes = new JSONObject(NightjarHostsJni.hostFlowPair(
                        http.httpHandle(), 0, null, 0, "0042", "", "", false, false));
                JSONObject otpRes = new JSONObject(NightjarHostsJni.hostFlowPair(
                        http.httpHandle(), 0, null, 1, "0042", "secret", "", false, false));
                assertFalse(pinRes.optBoolean("ok"));
                assertFalse(otpRes.optBoolean("ok"));

                List<TestHttpServer.RecordedRequest> reqs = server.requests().subList(before, server.requests().size())
                        .stream().filter(r -> "/pair".equals(r.path)).collect(Collectors.toList());
                assertEquals(2, reqs.size());
                for (TestHttpServer.RecordedRequest req : reqs) {
                    assertEquals("http", req.scheme);
                    assertEquals("/pair", req.path);
                    assertEquals(List.of(model), req.queryValues("devicename"));
                    assertEquals(List.of("client"), req.queryValues("uniqueid"));
                    assertEquals("1", req.queryParam("updateState"));
                    assertNotNull(req.queryParam("uuid"));
                    assertEquals("getservercert", req.queryParam("phrase"));
                    assertNotNull(req.queryParam("salt"));
                    assertNotNull(req.queryParam("clientcert"));
                }
                assertNull(reqs.get(0).queryParam("otpauth"));
                assertTrue(reqs.get(1).queryParam("otpauth").matches("[0-9A-F]{64}"));
            }
        }
    }
}
