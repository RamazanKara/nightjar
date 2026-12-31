package com.limelight.computers;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.net.ConnectivityManager;

import com.limelight.AppView;
import com.limelight.R;
import com.limelight.discovery.DiscoveryService;
import com.limelight.grid.assets.ChosenPictures;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nativeapi.HiddenStore;
import com.limelight.nativeapi.HostEndpoint;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.http.TestHttpServer;
import com.limelight.nvstream.jni.NightjarHostsJni;
import com.limelight.nvstream.mdns.MdnsComputer;
import com.limelight.nvstream.mdns.MdnsDiscoveryAgent;
import com.limelight.nvstream.mdns.MdnsDiscoveryListener;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.utils.CacheHelper;

import org.bouncycastle.asn1.x500.X500Name;
import org.bouncycastle.cert.jcajce.JcaX509CertificateConverter;
import org.bouncycastle.cert.jcajce.JcaX509v3CertificateBuilder;
import org.bouncycastle.operator.jcajce.JcaContentSignerBuilder;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowConnectivityManager;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.math.BigInteger;
import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.PrivateKey;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Date;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLServerSocket;
import javax.net.ssl.SSLSocket;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class ComputerManagerLifecycleTest {
    public static class Manager extends ComputerManagerService {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
            return false;
        }
    }

    /** Import a client identity in each sandbox, distinct from both the test server and the mismatched pin. */
    @Before
    public void useExistingClientIdentity() throws IOException {
        File directory = RuntimeEnvironment.getApplication().getFilesDir();
        try (InputStream certificate = NativeApiFixtures.class.getResourceAsStream("/other.pem")) {
            assertNotNull(certificate);
            Files.copy(certificate, new File(directory, "client.crt").toPath());
        }
        Files.write(new File(directory, "client.key").toPath(), NativeApiFixtures.otherIdentity().keys.getPrivate().getEncoded());
    }

    @After
    public void cleanup() {
        NightjarHostsJni.hostManagerResetForTests();
        HostMetaStores.resetForTests();
        ComputerDatabaseManager.resetForTests();
    }

    /** A device whose system refuses the default network callback, as WorkManager found on some tablets. */
    @Implements(ConnectivityManager.class)
    public static class RefusingConnectivity extends ShadowConnectivityManager {
        static int asked;

        @Implementation
        @Override protected void registerDefaultNetworkCallback(ConnectivityManager.NetworkCallback callback) {
            asked++;
            throw new SecurityException("Package android does not belong to 10123");
        }
    }

    private static void seedHost(ComputerDetails computer) {
        ComputerDatabaseManager db = new ComputerDatabaseManager(RuntimeEnvironment.getApplication());
        try {
            db.updateComputer(computer);
        } finally {
            db.close();
        }
    }

    private static final class FakeServerInfoServer implements AutoCloseable {
        final ServerSocket listener;
        final int port;
        final Thread thread;
        volatile String body;
        volatile int requests;

        FakeServerInfoServer(String xml) throws IOException {
            this.body = xml;
            this.listener = new ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"));
            this.port = listener.getLocalPort();
            this.thread = new Thread(() -> {
                while (!listener.isClosed()) {
                    try (Socket sock = listener.accept()) {
                        requests++;
                        InputStream in = sock.getInputStream();
                        byte[] buf = new byte[2048];
                        in.read(buf);
                        String xmlBody = body;
                        String reply = "HTTP/1.1 200 OK\r\nContent-Length: " + xmlBody.length()
                                + "\r\nConnection: close\r\n\r\n" + xmlBody;
                        OutputStream out = sock.getOutputStream();
                        out.write(reply.getBytes(StandardCharsets.US_ASCII));
                        out.flush();
                    } catch (IOException ignored) {
                    }
                }
            }, "fake-serverinfo");
            this.thread.start();
        }

        @Override public void close() throws Exception {
            listener.close();
            thread.join(2000);
        }
    }

    @Test
    public void anOldStreamCannotRestoreSoundMemoryAfterRemoval() throws Exception {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        ComputerManagerService service = controller.get();
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "sound-pc";
        HostSoundMemory old = new HostSoundMemory(service, pc.uuid, 40);
        try {
            old.levelMs("speaker");
            for (int s = 0; s < 60; s++) old.second(74, s % 10 == 0);
            HostSoundMemory.awaitWritten();
            HostSoundMemory check = new HostSoundMemory(service, pc.uuid, 40);
            assertEquals(74, check.levelMs("speaker"));
            check.close();
            service.removeComputer(pc);
            for (int s = 0; s < 60; s++) old.second(99, s % 10 == 0);
            HostSoundMemory.awaitWritten();
            HostSoundMemory next = new HostSoundMemory(service, pc.uuid, 40);
            assertEquals(0, next.levelMs("speaker"));
            next.close();
        } finally {
            old.close();
            HostSoundMemory.awaitWritten();
            controller.destroy();
        }
    }

    @Test
    public void deletingComputerRemovesItsCachedLibraryArtworkAndHiddenAppsOnly() throws Exception {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        ComputerManagerService service = controller.get();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "removed-host";
        try {
            for (String host : new String[] {computer.uuid, "another-host"}) {
                Files.writeString(CacheHelper.openPath(true, service.getCacheDir(), "applist", host).toPath(), "library");
                Files.writeString(CacheHelper.openPath(true, service.getCacheDir(), "boxart", host, "42.png").toPath(), "cover");
                service.getSharedPreferences(AppView.HIDDEN_APPS_PREF_FILENAME, 0).edit()
                        .putStringSet(host, Collections.singleton("42"))
                        .putStringSet(HiddenStore.Preferences.idsKey(host), Collections.singleton("42:install")).commit();
            }

            service.removeComputer(computer);

            assertFalse(CacheHelper.openPath(false, service.getCacheDir(), "applist", computer.uuid).exists());
            assertFalse(CacheHelper.openPath(false, service.getCacheDir(), "boxart", computer.uuid).exists());
            assertTrue(new HiddenStore.Preferences(service).of(computer.uuid).isEmpty());
            assertTrue(new HiddenStore.Preferences(service).ids(computer.uuid).isEmpty());
            assertEquals(Collections.singletonMap("install", 42),
                    new HiddenStore.Preferences(service).ids("another-host"));
            assertTrue(CacheHelper.openPath(false, service.getCacheDir(), "applist", "another-host").isFile());
            assertTrue(CacheHelper.openPath(false, service.getCacheDir(), "boxart", "another-host", "42.png").isFile());
            assertEquals(Collections.singleton(42),
                    new HiddenStore.Preferences(service).of("another-host"));
        } finally {
            com.limelight.nativeapi.ConsoleRepository.resetForTests();
            controller.destroy();
        }
    }

    /** A chosen picture may be somebody's own photo: no copy stays behind, and the PC added again starts anew. */
    @Test
    public void deletingComputerRemovesThePicturesChosenForItsApps() {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        ComputerManagerService service = controller.get();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "removed-host";
        NvApp app = new NvApp("Desktop", 42, false);
        DiskAssetLoader files = new DiskAssetLoader(service);
        try {
            assertTrue(ChosenPictures.choose(service, computer.uuid, app, new byte[] {1, 2, 3}));
            assertTrue(ChosenPictures.choose(service, "another-host", app, new byte[] {4, 5, 6}));
            File picture = files.getFile(computer.uuid, ChosenPictures.artKey(service, computer.uuid, app));
            assertTrue(picture.isFile());

            service.removeComputer(computer);

            assertFalse(picture.exists());
            assertEquals("the PC's own picture again", "42", ChosenPictures.artKey(service, computer.uuid, app));
            assertTrue(files.getFile("another-host", ChosenPictures.artKey(service, "another-host", app)).isFile());
        } finally {
            com.limelight.nativeapi.ConsoleRepository.resetForTests();
            controller.destroy();
        }
    }

    @Test
    public void deletingComputerRemovesOnlyItsSavedStreamSettings() {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        ComputerManagerService service = controller.get();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "removed-host";
        String[] files = {"HostStreamProfiles", "HostDisplayChoices", "AdaptiveBitrate", "PyroWaveBitrate",
                "AdaptiveQuality", "ControllerMapLayers"};
        try {
            for (String file : files) {
                service.getSharedPreferences(file, 0).edit()
                        .putString(computer.uuid, "saved").putString("another-host", "retained").commit();
            }
            HostCapabilityCache.save(service, computer.uuid, TestHosts.rubylight());
            HostCapabilityCache.save(service, "another-host", TestHosts.rubylight());
            assertTrue(HostNotices.claim(service, computer.uuid, HostNotices.Notice.PYROWAVE_FALLBACK));
            assertTrue(HostNotices.claim(service, "another-host", HostNotices.Notice.PYROWAVE_FALLBACK));
            HostNames.set(service, computer.uuid, "Removed PC");
            HostNames.set(service, "another-host", "Retained PC");
            HiddenDevices.set(service, computer.uuid, true);
            HiddenDevices.set(service, "another-host", true);

            service.removeComputer(computer);
            for (String file : files) {
                assertFalse(service.getSharedPreferences(file, 0).contains(computer.uuid));
                assertEquals("retained", service.getSharedPreferences(file, 0).getString("another-host", null));
            }
            assertSame(HostCapabilities.UNKNOWN, HostCapabilityCache.load(service, computer.uuid));
            assertEquals(TestHosts.rubylight(), HostCapabilityCache.load(service, "another-host"));
            assertTrue(HostNotices.claim(service, computer.uuid, HostNotices.Notice.PYROWAVE_FALLBACK));
            assertFalse(HostNotices.claim(service, "another-host", HostNotices.Notice.PYROWAVE_FALLBACK));
            assertNull(HostNames.get(service, computer.uuid));
            assertEquals("Retained PC", HostNames.get(service, "another-host"));
            assertEquals("added again, it is in sight",
                    Collections.singleton("another-host"), HiddenDevices.keys(service));
        } finally {
            controller.destroy();
        }
    }

    @Test
    @Config(shadows = RefusingConnectivity.class)
    public void aRefusedNetworkCallbackLeavesThePcListWorking() {
        ComputerDetails stored = new ComputerDetails();
        stored.uuid = "kept-host";
        stored.name = "DESKTOP-2";
        seedHost(stored);
        RefusingConnectivity.asked = 0;
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        try {
            assertTrue(RefusingConnectivity.asked > 0);
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) controller.get().onBind(null);
            assertEquals("DESKTOP-2", binder.getComputer("kept-host").name);
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void aNameGivenToAPcSurvivesPollsThatRenameTheHost() {
        ComputerDetails stored = new ComputerDetails();
        stored.uuid = "named-host";
        stored.name = "DESKTOP-1";
        seedHost(stored);
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        try {
            assertNull(binder.getComputer("named-host").alias);

            service.renameComputer("named-host", "Den PC");
            ComputerDetails tuple = binder.getComputer("named-host");
            assertEquals("Den PC", tuple.alias);
            assertEquals("Den PC", tuple.displayName());
            assertEquals("Den PC", HostNames.get(service, "named-host"));

            service.renameComputer("named-host", null);
            assertEquals("DESKTOP-1", binder.getComputer("named-host").displayName());
            assertNull(HostNames.get(service, "named-host"));
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void aRediscoveredPcIsFirstShownWithItsStoredName() throws Exception {
        try (FakeServerInfoServer srv = new FakeServerInfoServer(
                "<root status_code=\"200\"><hostname>DESKTOP-9</hostname><uniqueid>named-host</uniqueid>"
                        + "<state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>")) {
            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            try {
                HostNames.set(service, "named-host", "Den PC");
                List<String> shown = new CopyOnWriteArrayList<>();
                CountDownLatch notified = new CountDownLatch(1);
                binder.startPolling(details -> {
                    if ("named-host".equals(details.uuid)) {
                        shown.add(details.displayName());
                        notified.countDown();
                    }
                });

                ComputerDetails found = new ComputerDetails();
                found.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", srv.port);
                assertTrue(service.addComputerBlocking(found));
                assertTrue(notified.await(5, TimeUnit.SECONDS));
                assertEquals(Collections.singletonList("Den PC"), shown);
                assertEquals("DESKTOP-9", found.name);
            } finally {
                controller.destroy();
            }
        }
    }

    @Test
    public void persistedSiblingHasTheSameIdentityInTheDatabaseAndLiveManager() throws Exception {
        Context context = RuntimeEnvironment.getApplication();
        Files.writeString(context.getFilesDir().toPath().resolve("hosts.json"),
                "[{\"unique_id\":\"pc#48989\",\"name\":\"PC\",\"nightjar_sibling_of\":\"pc\","
                        + "\"address\":\"192.0.2.1\",\"http_port\":48989}]");
        ComputerDatabaseManager db = new ComputerDatabaseManager(context);
        try {
            ComputerDetails stored = db.getComputerByUUID("pc#48989");
            assertEquals("pc", stored.serverId());
            db.updateComputer(stored);
        } finally {
            db.close();
        }
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        try {
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) controller.get().onBind(null);
            ComputerDetails live = binder.getComputer("pc#48989");
            assertEquals("pc#48989", live.uuid);
            assertEquals("pc", live.serverId());
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void cachedCapabilitiesSurviveRestartBeforeTheFirstPoll() {
        Context context = RuntimeEnvironment.getApplication();
        ComputerDetails computer = new ComputerDetails();
        computer.uuid = "cached-caps-host";
        computer.name = "Cached";
        seedHost(computer);
        HostCapabilityCache.save(context, computer.uuid, TestHosts.fixture("vibepollo-serverinfo.xml"));
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        try {
            ComputerDetails restored = binder.getComputer(computer.uuid);
            assertNotNull(restored);
            assertEquals(HostCapabilities.Family.VIBEPOLLO, restored.caps.family());
            assertTrue(restored.caps.has(HostCapabilities.Feature.VIRTUAL_DISPLAY));
        } finally {
            controller.destroy();
        }
    }

    public static class NativeManager extends Manager {
        final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();

        @Override NativeApiClient nativeClient(ComputerDetails computer) {
            HostEndpoint endpoint = HostEndpoint.of(computer, "unique", NativeApiFixtures.crypto());
            return endpoint == null ? null : new NativeApiClient(transport, endpoint);
        }
    }

    @Test
    public void aPollOfAPcThatListsWakeKeepsItsTargetsForThePcListAndShortcuts() throws Exception {
        java.util.concurrent.atomic.AtomicInteger httpsPort = new java.util.concurrent.atomic.AtomicInteger();
        try (TestHttpServer srv = new TestHttpServer(req -> {
            int paired = "https".equals(req.scheme) ? 1 : 0;
            return TestHttpServer.Response.xml(200,
                    "<root status_code=\"200\"><hostname>Tower</hostname><uniqueid>tower</uniqueid>"
                            + "<state>MJ_SERVER_FREE</state><PairStatus>" + paired + "</PairStatus>"
                            + "<HttpsPort>" + httpsPort.get() + "</HttpsPort>"
                            + "<RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion></root>");
        })) {
            httpsPort.set(srv.httpsPort());
            ComputerDetails initial = new ComputerDetails();
            initial.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", srv.httpPort());

            ServiceController<NativeManager> controller = Robolectric.buildService(NativeManager.class).create();
            NativeManager service = controller.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            try {
                service.transport.reply("tower", "capabilities", NativeApiFixtures.ok("{\"api_version\":1,"
                        + "\"features\":[\"wake\"],\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,"
                        + "\"host_control\":false}}"));
                service.transport.reply("tower", "wake", NativeApiFixtures.ok("{\"revision\":1,\"targets\":["
                        + "{\"mac\":\"02:e0:4c:68:00:01\",\"broadcasts\":[\"10.0.0.255\"]}]}"));
                assertTrue(service.addComputerBlocking(initial));
                String selection = binder.pairingSelection(binder.getComputer("tower"));
                assertTrue(binder.savePairing(selection, srv.serverCert().getEncoded()));
                CountDownLatch online = new CountDownLatch(1);
                binder.startPolling(details -> {
                    if ("tower".equals(details.uuid) && details.state == ComputerDetails.State.ONLINE
                            && details.serverCert != null
                            && details.caps.has(HostCapabilities.Feature.NATIVE_API)) {
                        online.countDown();
                    }
                });
                assertTrue(online.await(5, TimeUnit.SECONDS));
                awaitWakeRequests(service);

                WakeTargets.Targets targets = new WakeTargets(service).load("tower");
                assertEquals(Collections.singletonList("02:e0:4c:68:00:01"), targets.macs);
                assertEquals(Collections.singletonList("10.0.0.255"), targets.broadcasts);
            } finally {
                controller.destroy();
            }
        }
    }

    private static void awaitWakeRequests(ComputerManagerService service) throws Exception {
        ExecutorService requests = ReflectionHelpers.getField(service, "wakeRequests");
        requests.submit(() -> { }).get(10, TimeUnit.SECONDS);
    }

    @Test
    public void discoveryUsesIpv6TooAndPreservesTheDiscoveredV4AndV6Addresses() throws Exception {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        List<ComputerDetails> added = new ArrayList<>();
        try {
            DiscoveryService.DiscoveryBinder discovery = new DiscoveryService().new DiscoveryBinder() {
                @Override public void setListener(MdnsDiscoveryListener listener) {
                    ComputerDetails details = new ComputerDetails();
                    try {
                        Inet4Address v4 = (Inet4Address) InetAddress.getByAddress(new byte[] {(byte) 192, (byte) 168, 4, 21});
                        Inet6Address v6 = (Inet6Address) InetAddress.getByAddress(
                                new byte[] {0x20, 1, 0x0d, (byte) 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x21});
                        MdnsComputer discovered = new MdnsComputer("Desk", v4, v6, 47989);
                        if (discovered.getLocalAddress() != null) {
                            details.localAddress = new ComputerDetails.AddressTuple(
                                    discovered.getLocalAddress().getHostAddress(), discovered.getPort());
                        }
                        if (discovered.getIpv6Address() != null) {
                            details.ipv6Address = new ComputerDetails.AddressTuple(
                                    discovered.getIpv6Address().getHostAddress(), discovered.getPort());
                        }
                        added.add(details);
                    } catch (Exception e) {
                        throw new AssertionError(e);
                    }
                }
            };
            discovery.setListener(null);
            assertEquals(1, added.size());
            assertEquals("192.168.4.21", added.get(0).localAddress.address);
            assertEquals("2001:db8:0:0:0:0:0:21", added.get(0).ipv6Address.address);
            assertEquals(47989, added.get(0).ipv6Address.port);
            assertFalse(Arrays.asList(MdnsDiscoveryAgent.class.getInterfaces()).isEmpty());
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void networkChangeRespectsAtMsGuardAndNeverBlocks() throws Exception {
        try (FakeServerInfoServer srv = new FakeServerInfoServer(
                "<root status_code=\"200\"><hostname>NetPC</hostname><uniqueid>network-host</uniqueid>"
                        + "<state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>")) {
            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            try {
                long handle = binder.hostManagerHandle();
                long beforePollMs = NightjarHostsJni.hostManagerNowMs(handle);
                Thread.sleep(15);

                ComputerDetails computer = new ComputerDetails();
                computer.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", srv.port);
                assertTrue(service.addComputerBlocking(computer));
                long afterPollMs = NightjarHostsJni.hostManagerNowMs(handle) + 100;

                // Network transition timestamped before the successful poll leaves the host ONLINE.
                service.resetStateForNetworkChange(true, beforePollMs);
                assertEquals(ComputerDetails.State.ONLINE, binder.getComputer("network-host").state);

                // Newer transition after the poll resets state to UNKNOWN (or OFFLINE when !available).
                service.resetStateForNetworkChange(false, afterPollMs);
                assertEquals(ComputerDetails.State.OFFLINE, binder.getComputer("network-host").state);
            } finally {
                controller.destroy();
            }
        }
    }

    @Test
    public void unpairingForgetsTheCertificateInMemoryAndSaved() {
        ComputerDetails stored = new ComputerDetails();
        stored.uuid = "unpaired-host";
        stored.name = "PC";
        stored.activeAddress = new ComputerDetails.AddressTuple("192.168.1.9", 47989);
        stored.remoteAddress = stored.activeAddress;
        stored.serverCert = NativeApiFixtures.certificate();
        seedHost(stored);

        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        try {
            service.forgetCertificate("unpaired-host");
            assertNull(binder.getComputer("unpaired-host").serverCert);
            ComputerDatabaseManager db = new ComputerDatabaseManager(service);
            try {
                ComputerDetails saved = db.getComputerByUUID("unpaired-host");
                assertNull(saved.serverCert);
                assertEquals("PC", saved.name);
            } finally {
                db.close();
            }
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void manualPollContactsOnlyTheChosenSavedPcAndBypassesCooldown() throws Exception {
        String reply = "<root status_code=\"200\"><hostname>Studio</hostname><uniqueid>chosen-pc</uniqueid>"
                + "<state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>";
        try (FakeServerInfoServer chosen = new FakeServerInfoServer(reply);
             FakeServerInfoServer other = new FakeServerInfoServer(reply.replace("chosen-pc", "other-pc"))) {
            for (FakeServerInfoServer server : new FakeServerInfoServer[]{chosen, other}) {
                ComputerDetails stored = new ComputerDetails();
                stored.uuid = server == chosen ? "chosen-pc" : "other-pc";
                stored.name = "Saved";
                stored.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", server.port);
                seedHost(stored);
            }
            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            try {
                assertTrue(binder.waitForHostManagerReady());
                service.resetStateForNetworkChange(false, NightjarHostsJni.hostManagerNowMs(binder.hostManagerHandle()) + 1);
                assertEquals(ComputerDetails.State.OFFLINE, binder.getComputer("chosen-pc").state);
                assertEquals(ComputerDetails.State.ONLINE, binder.pollComputerNow("chosen-pc").state);
                assertEquals("Studio", binder.getComputer("chosen-pc").name);
                chosen.body = reply.replace("Studio", "Updated");
                assertEquals("Updated", binder.pollComputerNow("chosen-pc").name);
                assertEquals(ComputerDetails.State.OFFLINE, binder.getComputer("other-pc").state);
                assertEquals("Saved", binder.getComputer("other-pc").name);
                assertNull(binder.pollComputerNow("forgotten-pc"));
                assertEquals(0, other.requests);
            } finally {
                controller.destroy();
            }
        }
    }

    @Test
    public void invalidateStateForComputerResetsToUnknown() throws Exception {
        try (FakeServerInfoServer srv = new FakeServerInfoServer(
                "<root status_code=\"200\"><hostname>Busy</hostname><uniqueid>busy-host</uniqueid>"
                        + "<state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>")) {
            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            try {
                ComputerDetails comp = new ComputerDetails();
                comp.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", srv.port);
                assertTrue(service.addComputerBlocking(comp));
                assertEquals(ComputerDetails.State.ONLINE, binder.getComputer("busy-host").state);
                binder.invalidateStateForComputer("busy-host");
                assertEquals(ComputerDetails.State.UNKNOWN, binder.getComputer("busy-host").state);
            } finally {
                controller.destroy();
            }
        }
    }

    @Test
    public void pollComputerSetsAnotherCertificateWhenMismatchAndNoFallbackSucceeds() throws Exception {
        com.limelight.nvstream.http.TestHttpServer.ensureIdentities();
        X509Certificate serverCert = com.limelight.nvstream.http.TestHttpServer.hostCert();
        KeyStore ks = KeyStore.getInstance(KeyStore.getDefaultType());
        ks.load(null, null);
        ks.setKeyEntry("k", com.limelight.nvstream.http.TestHttpServer.hostKey(), new char[0], new java.security.cert.Certificate[] {serverCert});
        KeyManagerFactory kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        kmf.init(ks, new char[0]);
        SSLContext ssl = SSLContext.getInstance("TLS");
        ssl.init(kmf.getKeyManagers(), null, null);

        try (SSLServerSocket tlsSock = (SSLServerSocket) ssl.getServerSocketFactory()
                .createServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))) {
            int httpsPort = tlsSock.getLocalPort();
            Thread tlsSrv = new Thread(() -> {
                try (SSLSocket s = (SSLSocket) tlsSock.accept()) {
                    s.startHandshake();
                } catch (IOException ignored) {
                }
            }, "mismatch-tls");
            tlsSrv.start();

            try (FakeServerInfoServer httpDisc = new FakeServerInfoServer(
                    "<root status_code=\"200\"><hostname>Other</hostname><uniqueid>pc-mismatch</uniqueid>"
                            + "<state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>" + httpsPort
                            + "</HttpsPort></root>")) {
                ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
                Manager service = controller.get();
                try {
                    ComputerDetails details = new ComputerDetails();
                    details.uuid = "pc-mismatch";
                    details.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", httpDisc.port);
                    details.httpsPort = httpsPort;
                    details.serverCert = NativeApiFixtures.certificate();

                    assertFalse(service.pollComputer(details));
                    assertTrue(details.anotherCertificate);
                    assertNotNull("mismatch must preserve pinned certificate", details.serverCert);
                } finally {
                    controller.destroy();
                }
            }
            tlsSrv.join(2000);
        }
    }

    @Test
    public void pollComputerPopulatesLocalAddressSessionIdleAndNvidiaServer() throws Exception {
        String xml = "<root status_code=\"200\"><hostname>NvidiaPC</hostname><uniqueid>nv-host</uniqueid>"
                + "<state>MJOLNIR_STATE_SERVER_FREE</state><PairStatus>0</PairStatus><LocalIP>192.168.1.50</LocalIP>"
                + "<GfeVersion>3.23.0.74</GfeVersion><ServerCodecModeSupport>8457985</ServerCodecModeSupport></root>";
        try (FakeServerInfoServer srv = new FakeServerInfoServer(xml)) {
            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            try {
                ComputerDetails details = new ComputerDetails();
                // A manual connection can teach us a LAN address. A confirmed local
                // address takes precedence over LocalIP (PollSavesOnlyChangesTest).
                details.manualAddress = new ComputerDetails.AddressTuple("127.0.0.1", srv.port);

                assertTrue(service.pollComputer(details));
                assertEquals("nv-host", details.uuid);
                assertEquals(details.manualAddress, details.activeAddress);
                assertEquals(new ComputerDetails.AddressTuple("192.168.1.50", srv.port), details.localAddress);
                assertTrue(details.sessionIdle);
                assertTrue(details.nvidiaServer);
                assertEquals(ComputerDetails.State.ONLINE, details.state);
            } finally {
                controller.destroy();
            }
        }
    }

    @Test
    public void pollComputerTriesInternetPlayMappedWhileStateIsUnknown() throws Exception {
        String xml = "<root status_code=\"200\"><hostname>WanPC</hostname><uniqueid>wan-pc</uniqueid>"
                + "<state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>";
        try (FakeServerInfoServer srv = new FakeServerInfoServer(xml)) {
            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            try {
                ComputerDetails details = new ComputerDetails();
                details.uuid = "wan-pc";
                details.state = ComputerDetails.State.UNKNOWN;
                details.localAddress = new ComputerDetails.AddressTuple("127.0.0.2", 1);
                String reply = "{\"version\":1,\"enabled\":false,\"externalIpv4\":\"127.0.0.1\","
                        + "\"mappedPorts\":true,\"ports\":{\"http\":" + srv.port
                        + ",\"https\":47984,\"rtsp\":48010,\"video\":47998,\"audio\":48000,\"control\":47999,\"mic\":48002}}";
                InternetPlay.save(service, "wan-pc", reply);

                assertTrue(service.pollComputer(details));
                assertEquals(new ComputerDetails.AddressTuple("127.0.0.1", srv.port), details.activeAddress);
                assertEquals("mapped", details.internetPath);
            } finally {
                InternetPlay.forget(service, "wan-pc");
                controller.destroy();
            }
        }
    }

    @Test
    public void playOverTheInternetIsTakenInAtStartAndTurningItOffEndsTheTunnelsAtOnce() throws Exception {
        String enabledReply = "{\"version\":1,\"enabled\":true,\"portMapping\":false,\"externalIpv4\":null,"
                + "\"mappedPorts\":false,\"ipv6\":[],\"ports\":{\"http\":47989,\"https\":47984,\"rtsp\":48010,"
                + "\"video\":47998,\"audio\":48000,\"control\":47999,\"mic\":48002}}";
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        try {
            ExecutorService executor = ReflectionHelpers.getField(controller.get(), "internetPlayCalls");
            Future<?> startDone = executor.submit(() -> {});
            startDone.get(5, TimeUnit.SECONDS);
            String before = InternetPlay.unreachable(enabledReply, new InternetPlay.Tried());
            assertFalse("service start enables internet play: " + before,
                    before.contains("off in Nightjar's settings"));

            android.preference.PreferenceManager.getDefaultSharedPreferences(controller.get()).edit()
                    .putBoolean(com.limelight.preferences.PreferenceConfiguration.INTERNET_PLAY_PREF_STRING, false).commit();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            Future<?> offDone = executor.submit(() -> {});
            offDone.get(5, TimeUnit.SECONDS);
            String after = InternetPlay.unreachable(enabledReply, new InternetPlay.Tried());
            assertTrue("switching the setting off reaches the tunnels: " + after,
                    after.contains("off in Nightjar's settings"));
        } finally {
            InternetPlay.setEnabled(true);
            controller.destroy();
        }
    }

    /** Nightjar #440: the row said "Checking…" until the PC read as offline, some 20 seconds after the start. */
    @Test
    public void awayFromHomeTheFirstCheckWithoutAnAnswerSaysThatThePcIsLookedForOverTheInternet() throws Exception {
        ComputerDetails stored = new ComputerDetails();
        stored.uuid = "away-pc";
        stored.name = "Studio";
        stored.serverCert = NativeApiFixtures.certificate();
        stored.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", 1);
        seedHost(stored);
        InternetPlay.save(RuntimeEnvironment.getApplication(), "away-pc", "{\"version\":1,\"enabled\":true,\"secret\":\""
                + "07".repeat(32) + "\",\"session\":\"" + "01".repeat(16) + "\",\"endpoints\":[],\"ports\":{\"http\":47989,"
                + "\"https\":47984,\"rtsp\":48010,\"video\":47998,\"audio\":48000,\"control\":47999,\"mic\":48002}}");
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        try {
            assertTrue(binder.waitForHostManagerReady());
            ExecutorService setting = ReflectionHelpers.getField(service, "internetPlayCalls");
            setting.submit(() -> { }).get(5, TimeUnit.SECONDS);
            // The PC is at home on a network that this machine is not on.
            new WakeTargets(service).store("away-pc", NativeApiFixtures.wakeOn("203.0.113.255", "02:e0:4c:68:00:01"));
            org.junit.Assume.assumeTrue("this machine has a network", AwayWake.isAway(service, binder.getComputer("away-pc")));
            assertEquals("not asked yet", R.string.pc_checking, Away.checkingText(binder.getComputer("away-pc")));

            for (int check = 1; check <= 2; check++) {
                ComputerDetails silent = binder.pollComputerNow("away-pc");
                assertEquals(ComputerDetails.State.UNKNOWN, silent.state);
                assertEquals("check " + check, R.string.pc_looking, Away.checkingText(silent));
                assertEquals("read again without a check", R.string.pc_looking, Away.checkingText(binder.getComputer("away-pc")));
            }
            ComputerDetails offline = binder.pollComputerNow("away-pc");
            assertEquals(ComputerDetails.State.OFFLINE, offline.state);
            assertEquals(R.string.pc_offline_looking, Away.offlineText(offline));
        } finally {
            InternetPlay.forget(service, "away-pc");
            controller.destroy();
        }
    }

    @Test
    public void pollComputerAfterShutdownDoesNotCrash() {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        ComputerManagerService service = controller.get();
        ComputerDetails details = new ComputerDetails();
        details.uuid = "internet-host";
        details.state = ComputerDetails.State.ONLINE;
        details.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", 47989);
        controller.destroy();

        assertFalse(service.pollComputer(details));
    }

    @Test
    public void stopPollingAndOnDestroyReturnUnder500msWhenHostStallsRead() throws Exception {
        CountDownLatch[] entered = {new CountDownLatch(1), new CountDownLatch(1)};
        CountDownLatch[] disconnected = {new CountDownLatch(1), new CountDownLatch(1)};
        java.util.concurrent.atomic.AtomicInteger round = new java.util.concurrent.atomic.AtomicInteger(0);
        try (ServerSocket stalled = new ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))) {
            int stalledPort = stalled.getLocalPort();
            Thread srv = new Thread(() -> {
                while (!stalled.isClosed()) {
                    int idx = round.getAndIncrement();
                    if (idx >= 2) break;
                    try (Socket sock = stalled.accept()) {
                        sock.setSoTimeout(5000);
                        InputStream in = sock.getInputStream();
                        StringBuilder head = new StringBuilder();
                        int b;
                        while (head.length() < 8192 && (b = in.read()) >= 0) {
                            head.append((char) b);
                            if (head.length() >= 4 && head.substring(head.length() - 4).equals("\r\n\r\n")) {
                                break;
                            }
                        }
                        entered[idx].countDown();
                        byte[] buf = new byte[64];
                        while (in.read(buf) >= 0) {
                            // Block until the client cancels and closes the socket.
                        }
                    } catch (IOException ignored) {
                    } finally {
                        disconnected[idx].countDown();
                    }
                }
            }, "stalled-host-test");
            srv.start();

            ComputerDetails stored = new ComputerDetails();
            stored.uuid = "stalled-host";
            stored.name = "StalledPC";
            stored.localAddress = new ComputerDetails.AddressTuple("127.0.0.1", stalledPort);
            seedHost(stored);

            ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
            Manager service = controller.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            try {
                binder.startPolling(details -> { });
                assertTrue("round 1 request never arrived", entered[0].await(5, TimeUnit.SECONDS));

                long stopStartMs = System.nanoTime();
                binder.stopPolling();
                long stopElapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - stopStartMs);
                assertTrue("stopPolling blocked for " + stopElapsedMs + "ms", stopElapsedMs < 500);

                long waitStartMs = System.nanoTime();
                binder.waitForPollingStopped();
                long waitElapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - waitStartMs);
                assertTrue("waitForPollingStopped blocked for " + waitElapsedMs + "ms", waitElapsedMs < 500);
                assertTrue("round 1 socket did not disconnect", disconnected[0].await(2, TimeUnit.SECONDS));

                binder.startPolling(details -> { });
                assertTrue("round 2 request never arrived", entered[1].await(5, TimeUnit.SECONDS));

                long destroyStartMs = System.nanoTime();
                controller.destroy();
                long destroyElapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - destroyStartMs);
                assertTrue("onDestroy blocked for " + destroyElapsedMs + "ms", destroyElapsedMs < 500);
                assertTrue("round 2 socket did not disconnect", disconnected[1].await(2, TimeUnit.SECONDS));
            } finally {
                stalled.close();
                srv.join(2000);
            }
        }
    }

    @Test
    public void savedPairedHostBeforeFirstPollHasNullPairStateAndIsListedByGetSavedComputers() {
        ComputerDetails stored = new ComputerDetails();
        stored.uuid = "unpolled-paired-host";
        stored.name = "Living Room";
        stored.localAddress = new ComputerDetails.AddressTuple("192.168.1.77", 47989);
        stored.serverCert = NativeApiFixtures.certificate();
        seedHost(stored);

        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        try {
            ComputerDetails snap = binder.getComputer("unpolled-paired-host");
            assertNotNull(snap);
            assertEquals(ComputerDetails.State.UNKNOWN, snap.state);
            assertNull("unpolled saved host keeps null pairState so Home waits for first answer", snap.pairState);
            assertNotNull(snap.serverCert);
            List<ComputerDetails> saved = binder.getSavedComputers();
            assertEquals(1, saved.size());
            assertEquals("unpolled-paired-host", saved.get(0).uuid);
            assertNull(saved.get(0).pairState);
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void pairingFailureWhenClientCreateReturnsZeroStillDeliversPairingResult() {
        org.robolectric.android.controller.ActivityController<com.limelight.ui.ToolbarIconTintTest.Screen> act =
                Robolectric.buildActivity(com.limelight.ui.ToolbarIconTintTest.Screen.class).setup();
        try {
            com.limelight.ui.ToolbarIconTintTest.Screen screen = act.get();
            java.util.concurrent.atomic.AtomicInteger resumed = new java.util.concurrent.atomic.AtomicInteger();
            HostActions actions = new HostActions(screen, new HostActions.Callbacks() {
                @Override public ComputerManagerService.ComputerManagerBinder binder() { return null; }
                @Override public boolean isForeground() { return true; }
                @Override public void onPaired(ComputerDetails computer) { }
                @Override public void onRemoved(ComputerDetails computer) { }
                @Override public void onRenamed(ComputerDetails computer) { }
                @Override public void onWakeSent(ComputerDetails computer) { }
                @Override public void pausePolling() { }
                @Override public void resumePolling() { resumed.incrementAndGet(); }
            });
            ComputerDetails target = new ComputerDetails();
            target.uuid = "bad-handle-pc";
            target.name = "PC";
            // Invalid host address triggers NightjarHttpJni.clientCreate returning 0.
            target.activeAddress = new ComputerDetails.AddressTuple("invalid host!", 47989);
            ComputerManagerService mgr = new ComputerManagerService();
            ComputerManagerService.ComputerManagerBinder binder = mgr.new ComputerManagerBinder() {
                @Override public void waitForPollingStopped() { }
                @Override public String getUniqueId() { return "uid"; }
            };
            HostFlowRoutes.runPairWorker(screen, actions, binder, target, null, "1234", false, null, 0);
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            assertEquals("failed clientCreate must resume polling via showPairingResult", 1, resumed.get());
            assertTrue("failed clientCreate must show pairing error dialog", actions.isShowingError());
        } finally {
            act.pause().stop().destroy();
        }
    }

    /** nightjar#531: the list starts without a PC that was only discovered and stayed away for 30 days of use. */
    @Test
    public void theListStartsWithoutLongMissedDiscoveries() throws Exception {
        File hosts = new File(RuntimeEnvironment.getApplication().getFilesDir(), "hosts.json");
        String pc = "{\"unique_id\":\"%s\",\"name\":\"%s\",\"address\":\"192.168.1.10\",\"http_port\":47989," +
                "\"missed_days\":%d,\"missed_day\":20800}";
        Files.write(hosts.toPath(), ("[" + String.format(java.util.Locale.ROOT, pc, "gone", "gone", 30) + "," +
                String.format(java.util.Locale.ROOT, pc, "away", "away", 29) + "," +
                String.format(java.util.Locale.ROOT, pc, "set-up", "set-up", 30) + "," +
                String.format(java.util.Locale.ROOT, pc, "own-buttons", "own-buttons", 30) + "]").getBytes(StandardCharsets.UTF_8));
        // Settings are offered for a PC that is not paired, too.
        com.limelight.preferences.HostDisplayChoice.save(RuntimeEnvironment.getApplication(), "set-up",
                com.limelight.preferences.HostDisplayChoice.values()[1]);
        com.limelight.binding.input.TouchLayout.setEnabled(RuntimeEnvironment.getApplication(),
                com.limelight.binding.input.TouchLayout.profileKey("own-buttons", "game", 7), true);
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        try {
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) controller.get().onBind(null);
            assertTrue(binder.hostManagerHandle() != 0);
            assertNull(binder.getComputer("gone"));
            assertNotNull(binder.getComputer("away"));
            assertNotNull("a PC with settings of its own stays", binder.getComputer("set-up"));
            assertNotNull("and one with a touch layout for a game", binder.getComputer("own-buttons"));
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void onDestroyDoesNotBlockMainThreadJoiningStuckEventThread() throws Exception {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        // Ensure async init finishes cleanly and exposes a live handle.
        assertTrue("async hostManagerOpen completed", binder.hostManagerHandle() != 0);

        CountDownLatch started = new CountDownLatch(1);
        CountDownLatch release = new CountDownLatch(1);
        CountDownLatch interrupted = new CountDownLatch(1);
        Thread stuckEvents = new Thread(() -> {
            started.countDown();
            while (release.getCount() > 0) {
                try {
                    release.await(5, TimeUnit.SECONDS);
                } catch (InterruptedException e) {
                    interrupted.countDown();
                }
            }
        }, "stuck-event-thread-test");
        stuckEvents.start();
        assertTrue(started.await(2, TimeUnit.SECONDS));
        ReflectionHelpers.setField(service, "eventThread", stuckEvents);

        try {
            long startNs = System.nanoTime();
            controller.destroy();
            long elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
            assertTrue("onDestroy must not join eventThread (took " + elapsedMs + "ms)", elapsedMs < 300);
            assertTrue("onDestroy interrupted eventThread", interrupted.await(2, TimeUnit.SECONDS));
            assertNull("onDestroy cleared eventThread reference", ReflectionHelpers.getField(service, "eventThread"));
        } finally {
            release.countDown();
            stuckEvents.join(2000);
        }
    }

    @Test
    public void getComputerWithNullUuidAndWaitForHostManagerReadyWorkWithoutDiscoveryBinding() throws Exception {
        ComputerDetails stored = new ComputerDetails();
        stored.uuid = "no-discovery-pc";
        stored.name = "Workstation";
        seedHost(stored);

        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        ComputerManagerService.ComputerManagerBinder binder =
                (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
        try {
            assertTrue("waitForHostManagerReady succeeds when DiscoveryService is unbound", binder.waitForHostManagerReady());
            Object lock = ReflectionHelpers.getField(service, "hostManagerLock");
            long originalHandle = ReflectionHelpers.getField(service, "hostManagerHandle");
            ReflectionHelpers.setField(service, "hostManagerInitStarted", true);
            ReflectionHelpers.setField(service, "hostManagerInitDone", false);
            ReflectionHelpers.setField(service, "hostManagerHandle", 0L);

            long startNs = System.nanoTime();
            assertNull("getComputer(null) returns immediately without blocking on init", binder.getComputer(null));
            assertTrue(TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs) < 200);

            synchronized (lock) {
                ReflectionHelpers.setField(service, "hostManagerHandle", originalHandle);
                ReflectionHelpers.setField(service, "hostManagerInitDone", true);
                lock.notifyAll();
            }
            assertNotNull(binder.getComputer("no-discovery-pc"));
            assertNotNull(binder.getUniqueId());
        } finally {
            controller.destroy();
        }
    }

    @Test
    public void serviceDestroyCleansUpAwaitingCapsEntryAndDropsServiceReference() throws Exception {
        ServiceController<Manager> controller = Robolectric.buildService(Manager.class).create();
        Manager service = controller.get();
        com.limelight.nativeapi.HubSyncController.ClientFactory factory =
                ReflectionHelpers.getField(service, "hubSyncClients");
        ComputerDetails details = new ComputerDetails();
        details.uuid = "awaiting-caps-leak-test";
        details.state = ComputerDetails.State.ONLINE;
        details.pairState = com.limelight.nvstream.http.PairingManager.PairState.PAIRED;
        details.caps = TestHosts.caps(TestHosts.serverInfo("rubylight-serverinfo.xml")
                .replace("</root>", "<NativeApiVersion>1</NativeApiVersion></root>"));
        com.limelight.nativeapi.KnownCapabilities.forget(details.uuid);
        try {
            com.limelight.nativeapi.HubSyncController.onHostOnline(service, details, factory);
            Map<?, ?> awaiting = ReflectionHelpers.getStaticField(
                    com.limelight.nativeapi.HubSyncController.class, "AWAITING_CAPS");
            assertTrue("Online host without KnownCapabilities queues into AWAITING_CAPS",
                    awaiting.containsKey(details.uuid));

            controller.destroy();
            assertFalse("Service destroy removes its AWAITING_CAPS entry",
                    awaiting.containsKey(details.uuid));
            assertNull("Cleared HubSyncClientFactory refuses new clients after destroy",
                    factory.create(details));

            // Verify HubSyncClientFactory does not strongly retain a garbage-collected Service even if kept externally.
            Manager ephemeral = new Manager();
            java.lang.ref.WeakReference<Manager> ephemeralRef = new java.lang.ref.WeakReference<>(ephemeral);
            com.limelight.nativeapi.HubSyncController.ClientFactory ephemeralFactory =
                    ReflectionHelpers.getField(ephemeral, "hubSyncClients");
            ephemeral = null;
            for (int i = 0; i < 8 && ephemeralRef.get() != null; i++) {
                System.gc();
                Thread.sleep(10);
            }
            assertNull("HubSyncClientFactory must not strongly retain ComputerManagerService", ephemeralRef.get());
            assertNull(ephemeralFactory.create(details));
        } finally {
            com.limelight.nativeapi.HubSyncController.forget(RuntimeEnvironment.getApplication(), details.uuid);
        }
    }
}
