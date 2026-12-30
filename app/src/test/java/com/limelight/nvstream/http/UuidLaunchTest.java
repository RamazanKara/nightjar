package com.limelight.nvstream.http;

import android.app.Application;
import android.net.Uri;

import com.limelight.nvstream.ConnectionContext;
import com.limelight.nvstream.ConnectionStartup;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.NvConnectionListener;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.jni.MoonBridge;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;

import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

/**
 * The launch query a UUID tile sends once NvConnection has resolved its numeric ID. It sits in
 * this package to build the query with {@link NvHTTP#getLaunchQuery}.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = UuidLaunchTest.FakeHost.class)
public class UuidLaunchTest {
    private static final String UUID = "0F3C2B1A-1111-4222-8333-944455556666";
    // Every permission but List, so the client cannot look the UUID up in the app list.
    private static final String NO_LIST = Long.toString(0xFFFFFFFFL & ~ComputerDetails.PERMISSION_LIST);
    private static final LimelightCryptoProvider CRYPTO = ConnectionStartup.crypto();

    @Before public void resetHost() {
        FakeHost.listed = null;
        FakeHost.lookups = 0;
        FakeHost.requests.clear();
        FakeHost.launches.clear();
    }

    private static String serverInfo(String host, boolean list, boolean running) {
        String xml = TestHosts.serverInfo(host + "-serverinfo.xml");
        String permission = "<Permission>4294967295</Permission>";
        String idle = "<currentgame>0</currentgame><currentgameuuid></currentgameuuid><state>SUNSHINE_SERVER_FREE</state>";
        assertTrue(host, xml.contains(permission) && xml.contains(idle));
        if (!list) {
            xml = xml.replace(permission, "<Permission>" + NO_LIST + "</Permission>");
        }
        if (running) {
            xml = xml.replace(idle, "<currentgame>5</currentgame>" +
                    "<currentgameuuid>5A5A5A5A-0000-4000-8000-000000000005</currentgameuuid><state>SUNSHINE_SERVER_BUSY</state>");
        }
        return xml;
    }

    private static Uri launch(String serverInfo) throws Exception {
        NvApp app = new NvApp("Game", 73, false);
        app.setAppUuid(UUID);
        start(serverInfo, app, null);
        assertEquals(1, FakeHost.launches.size());
        return FakeHost.launches.get(0);
    }

    private static void start(String serverInfo, NvApp app, String shortcutTitle) throws Exception {
        FakeHost.serverInfo = serverInfo;
        NvConnection connection = new NvConnection(RuntimeEnvironment.getApplication(),
                new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984, "device",
                new StreamConfiguration.Builder().setApp(app).setShortcutTitle(shortcutTitle).setResolution(1280, 720).setRefreshRate(60)
                        .setSupportedVideoFormats(MoonBridge.VIDEO_FORMAT_H264).build(), CRYPTO, null);
        NvConnectionListener listener = (NvConnectionListener) Proxy.newProxyInstance(
                NvConnectionListener.class.getClassLoader(), new Class<?>[] {NvConnectionListener.class},
                (proxy, method, args) -> null);
        connection.start(null, ConnectionStartup.refusingRenderer(), listener);
        Thread worker = ConnectionStartup.await(connection);
        if (worker.isAlive()) {
            connection.stop();
            worker.join(5000);
            fail("Connection startup did not finish");
        }
    }

    @Test
    public void legacyShortcutMustStillNameTheLiveGameBeforeAnySessionChange() throws Exception {
        for (boolean running : new boolean[] {false, true}) {
            String xml = serverInfo("apollo", true, running);
            FakeHost.listed = new NvApp("Replacement", 73, false);
            start(xml, new NvApp("Saved", 73, false), "Saved");
            assertTrue(FakeHost.requests.toString(), FakeHost.requests.isEmpty());
            FakeHost.listed = null;
            start(xml, new NvApp("Saved", 73, false), "Saved");
            assertTrue(FakeHost.requests.isEmpty());
        }
        FakeHost.listed = new NvApp("Saved", 73, false);
        start(serverInfo("apollo", true, false), new NvApp("Saved", 73, false), "Saved");
        assertEquals(List.of("launch"), FakeHost.requests);
        assertEquals("73", FakeHost.launches.get(0).getQueryParameter("appid"));
    }

    @Test
    public void aLauncherEntryWithOnlyANumberStartsThatGame() throws Exception {
        // client/docs/FRONTENDS.md offers AppId as an extra of its own.
        for (String host : new String[] {"apollo", "rubylight"}) {
            resetHost();
            start(serverInfo(host, true, false), new NvApp("", 73, false), "");
            assertEquals(host, List.of("launch"), FakeHost.requests);
            assertEquals(host, "73", FakeHost.launches.get(0).getQueryParameter("appid"));
        }
    }

    @Test
    public void aMissingShortcutUuidCannotFallBackToItsOldNumber() throws Exception {
        NvApp app = new NvApp("Saved", 73, false);
        app.setAppUuid(UUID);
        start(serverInfo("apollo", true, true), app, "Saved");
        assertTrue(FakeHost.requests.isEmpty());
        start(serverInfo("apollo", false, false), app, "Saved");
        assertTrue(FakeHost.requests.isEmpty());
        start(serverInfo("apollo", true, true).replace("<currentgame>5</currentgame>", "<currentgame>73</currentgame>")
                .replace("5A5A5A5A-0000-4000-8000-000000000005", ""), app, "Saved");
        assertTrue(FakeHost.requests.isEmpty());
        start(serverInfo("rubylight", false, false), app, "Saved");
        assertEquals(List.of("launch"), FakeHost.requests);
        assertEquals("0", FakeHost.launches.get(0).getQueryParameter("appid"));
        assertEquals(UUID, FakeHost.launches.get(0).getQueryParameter("appuuid"));
    }

    @Test
    public void shortcutChecksFreshLaunchPermissionBeforeReplacement() throws Exception {
        FakeHost.listed = new NvApp("Saved", 73, false);
        String denied = serverInfo("apollo", true, true).replace("<Permission>4294967295</Permission>",
                "<Permission>" + (ComputerDetails.PERMISSION_VIEW | ComputerDetails.PERMISSION_LIST) + "</Permission>");
        start(denied, new NvApp("Saved", 73, false), "Saved");
        assertTrue(FakeHost.requests.isEmpty());
    }

    @Test
    public void apolloKeepsTheTilesIdWhenItCannotListApps() throws Exception {
        // Apollo checks appid against its running app before it reads appuuid; zero on an idle
        // Apollo is taken as a resume and streams without starting the app.
        Uri query = launch(serverInfo("apollo", false, false));
        assertEquals("73", query.getQueryParameter("appid"));
        assertEquals(UUID, query.getQueryParameter("appuuid"));
        assertEquals(List.of("launch"), FakeHost.requests);
    }

    @Test
    public void apolloReplacementLaunchCarriesTheIdAfterCancelling() throws Exception {
        // Apollo has no replacement confirmation: the game is cancelled, then the tile launched
        // on an idle host, where zero would again mean "resume".
        Uri query = launch(serverInfo("apollo", false, true));
        assertEquals(List.of("cancel", "launch"), FakeHost.requests);
        assertEquals("73", query.getQueryParameter("appid"));
        assertEquals(UUID, query.getQueryParameter("appuuid"));
    }

    @Test
    public void apolloInputOnlyModeCountsTheGameItHidesAsRunning() throws Exception {
        String xml = TestHosts.serverInfo("apollo-input-only-serverinfo.xml");
        ComputerDetails details = new NvHTTP(new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984,
                "device", null, CRYPTO).getComputerDetails(xml);
        assertEquals(0, details.runningGameId);
        assertTrue(details.sessionIdle);
        assertTrue(details.hasRunningGame());
        NvApp game = new NvApp("Game", 73, false);
        game.setAppUuid(UUID);
        assertTrue(game.matchesRunningApp(details.runningGameId, details.runningGameUuid));
        NvApp other = new NvApp("Other", 74, false);
        other.setAppUuid("5A5A5A5A-0000-4000-8000-000000000005");
        assertFalse(other.matchesRunningApp(details.runningGameId, details.runningGameUuid));
    }

    @Test
    public void apolloInputOnlyLaunchKeepsTheTilesId() throws Exception {
        // The running game matches by UUID alone; its ID from serverinfo is 0 and must not replace the tile's.
        String xml = TestHosts.serverInfo("apollo-input-only-serverinfo.xml")
                .replace("<Permission>4294967295</Permission>", "<Permission>" + NO_LIST + "</Permission>");
        Uri query = launch(xml);
        assertEquals(List.of("launch"), FakeHost.requests);
        assertEquals("73", query.getQueryParameter("appid"));
        assertEquals(UUID, query.getQueryParameter("appuuid"));
    }

    @Test
    public void hostsThatLookTheUuidUpFirstGetNoStaleId() throws Exception {
        for (String host : new String[] {"vibepollo", "rubylight"}) {
            for (boolean running : new boolean[] {false, true}) {
                resetHost();
                Uri query = launch(serverInfo(host, false, running));
                // The host confirms replacement itself, so nothing is cancelled first.
                assertEquals(host, List.of("launch"), FakeHost.requests);
                assertEquals(host, "0", query.getQueryParameter("appid"));
                assertEquals(host, UUID, query.getQueryParameter("appuuid"));
            }
        }
    }

    @Test
    public void aRenumberedTileSkipsOnlyTheLookupTheHostCanDo() throws Exception {
        for (String host : new String[] {"apollo", "vibepollo", "rubylight", "updated"}) {
            for (boolean shortcut : new boolean[] {false, true}) {
                resetHost();
                FakeHost.listed = new NvApp("Game", 99, false);
                FakeHost.listed.setAppUuid(UUID);
                NvApp tile = new NvApp("Game", 73, false);
                tile.setAppUuid(UUID);
                boolean updated = host.equals("updated");
                String info = serverInfo(updated ? "rubylight" : host, true, false);
                if (updated) {
                    info = info.replace("</root>", "<GuestLaunchVersion>1</GuestLaunchVersion></root>");
                }
                start(info, tile, shortcut ? "Game" : null);
                boolean lookup = shortcut || !updated;
                assertEquals(host, lookup ? 1 : 0, FakeHost.lookups);
                assertEquals(host, List.of("launch"), FakeHost.requests);
                Uri query = FakeHost.launches.get(0);
                assertEquals(host, lookup ? "99" : "0", query.getQueryParameter("appid"));
                assertEquals(host, UUID, query.getQueryParameter("appuuid"));
                // The Activity shares this object. Auto-recovery and returning
                // from Home both require a nonzero ID alongside the UUID.
                assertEquals(host, lookup ? 99 : 73, tile.getAppId());
            }
        }
    }

    @Test
    public void renumberedGameResumesByTheRunningUuidWithoutListing() throws Exception {
        String xml = serverInfo("rubylight", true, true)
                .replace("5A5A5A5A-0000-4000-8000-000000000005", UUID);
        Uri query = launch(xml);
        assertEquals(0, FakeHost.lookups);
        assertEquals(List.of("resume"), FakeHost.requests);
        assertEquals("5", query.getQueryParameter("appid"));
    }

    @Implements(value = NvHTTP.class, isInAndroidSdk = false)
    public static class FakeHost {
        static String serverInfo;
        static NvApp listed;
        static int lookups;
        static final List<String> requests = new ArrayList<>();
        static final List<Uri> launches = new ArrayList<>();

        @Implementation public String getServerInfo(boolean likelyOnline) { return serverInfo; }
        @Implementation public NvApp getAppById(int id) { return listed; }
        @Implementation public NvApp getAppByUuid(String uuid) { lookups++; return listed; }
        @Implementation public boolean quitApp() {
            requests.add("cancel");
            return true;
        }
        @Implementation public boolean launchApp(ConnectionContext context, String verb, int appId, boolean hdr)
                throws HostHttpResponseException {
            requests.add(verb);
            launches.add(Uri.parse("https://host/" + verb + "?" + NvHTTP.getLaunchQuery(context, appId, hdr)));
            // Stop here: the stream itself is not under test.
            throw new HostHttpResponseException(503, "Test host stops after the launch request");
        }
    }
}
