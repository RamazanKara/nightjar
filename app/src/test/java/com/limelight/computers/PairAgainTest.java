/** "Pair again" for a PC that answers with another certificate than the one saved when it was paired. */
package com.limelight.computers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.os.Looper;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.TestHttpServer;
import com.limelight.nvstream.http.TestHttpServer.Response;
import com.limelight.nvstream.jni.NightjarHostsJni;
import com.limelight.ui.ToolbarIconTintTest;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.Signature;
import java.security.cert.X509Certificate;
import java.util.Arrays;
import java.util.Base64;

import javax.crypto.Cipher;
import javax.crypto.spec.SecretKeySpec;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class PairAgainTest {
    /** The PC, set up again: it kept its ID and shows a certificate this device has never seen. */
    private static final class Pc implements TestHttpServer.Handler {
        final String id;
        final String pin;
        int httpsPort;
        X509Certificate certificate;
        byte[] key;
        final byte[] secret = new byte[16];

        Pc(String id, String pin) {
            this.id = id;
            this.pin = pin;
        }

        @Override public Response handle(TestHttpServer.RecordedRequest request) throws IOException {
            if (!request.path.endsWith("/pair")) {
                return Response.xml(200, "<root status_code=\"200\"><hostname>" + id + "</hostname><uniqueid>" + id
                        + "</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus>"
                        + "<appversion>7.1.431.-1</appversion><HttpsPort>" + httpsPort + "</HttpsPort></root>");
            }
            try {
                return Response.xml(200, "<root status_code=\"200\"><paired>1</paired>" + answer(request) + "</root>");
            } catch (GeneralSecurityException e) {
                throw new IOException(e);
            }
        }

        private String answer(TestHttpServer.RecordedRequest request) throws GeneralSecurityException {
            if ("getservercert".equals(request.queryParam("phrase"))) {
                key = Arrays.copyOf(sha256(unhex(request.queryParam("salt")), pin.getBytes(StandardCharsets.UTF_8)), 16);
                String pem = "-----BEGIN CERTIFICATE-----\n" + Base64.getMimeEncoder(64, new byte[] {'\n'})
                        .encodeToString(certificate.getEncoded()) + "\n-----END CERTIFICATE-----\n";
                return "<plaincert>" + hex(pem.getBytes(StandardCharsets.UTF_8)) + "</plaincert>";
            }
            if (request.queryParam("clientchallenge") != null) {
                byte[] challenge = aes(Cipher.DECRYPT_MODE, unhex(request.queryParam("clientchallenge")));
                byte[] proof = sha256(challenge, certificate.getSignature(), secret);
                return "<challengeresponse>" + hex(aes(Cipher.ENCRYPT_MODE, join(proof, new byte[16]))) + "</challengeresponse>";
            }
            if (request.queryParam("serverchallengeresp") != null) {
                Signature signature = Signature.getInstance("SHA256withRSA");
                signature.initSign(TestHttpServer.hostKey());
                signature.update(secret);
                return "<pairingsecret>" + hex(join(secret, signature.sign())) + "</pairingsecret>";
            }
            return "";
        }

        private byte[] aes(int mode, byte[] data) throws GeneralSecurityException {
            Cipher cipher = Cipher.getInstance("AES/ECB/NoPadding");
            cipher.init(mode, new SecretKeySpec(key, "AES"));
            return cipher.doFinal(data);
        }
    }

    private static byte[] join(byte[]... parts) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (byte[] part : parts) out.write(part, 0, part.length);
        return out.toByteArray();
    }

    private static byte[] sha256(byte[]... parts) throws GeneralSecurityException {
        return MessageDigest.getInstance("SHA-256").digest(join(parts));
    }

    private static String hex(byte[] data) {
        StringBuilder out = new StringBuilder();
        for (byte b : data) out.append(String.format("%02x", b));
        return out.toString();
    }

    private static byte[] unhex(String text) {
        byte[] out = new byte[text.length() / 2];
        for (int i = 0; i < out.length; i++) out[i] = (byte) Integer.parseInt(text.substring(2 * i, 2 * i + 2), 16);
        return out;
    }

    /** What this device knows, the screen that asks, and the PC that answers at the saved address. */
    private static final class Bench implements AutoCloseable {
        final TestHttpServer server;
        final ServiceController<ComputerManagerLifecycleTest.Manager> service;
        final ActivityController<ToolbarIconTintTest.Screen> activity;
        final ComputerManagerService.ComputerManagerBinder binder;
        final X509Certificate old = NativeApiFixtures.certificate();
        ComputerDetails paired;

        Bench(Pc pc) throws Exception {
            TestHttpServer.ensureIdentities();
            server = new TestHttpServer(pc);
            pc.certificate = server.serverCert();
            pc.httpsPort = server.httpsPort();
            ComputerDetails saved = new ComputerDetails();
            saved.uuid = "tower";
            saved.name = "Tower";
            // A loopback address counts only as a typed one: copies of the details drop a local one.
            saved.manualAddress = new ComputerDetails.AddressTuple("127.0.0.1", server.httpPort());
            saved.httpsPort = server.httpsPort();
            saved.serverCert = old;
            ComputerDatabaseManager db = new ComputerDatabaseManager(RuntimeEnvironment.getApplication());
            db.updateComputer(saved);
            db.close();
            service = Robolectric.buildService(ComputerManagerLifecycleTest.Manager.class).create();
            binder = (ComputerManagerService.ComputerManagerBinder) service.get().onBind(null);
            activity = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup();
        }

        ComputerDetails away() {
            ComputerDetails polled = null;
            // One check alone does not call a PC offline.
            for (int i = 0; i < 6 && (polled == null || polled.state != ComputerDetails.State.OFFLINE); i++) {
                polled = binder.pollComputerNow("tower");
                assertNotNull(polled);
            }
            assertEquals(ComputerDetails.State.OFFLINE, polled.state);
            assertTrue(polled.anotherCertificate);
            return polled;
        }

        /** Pairs and expects these words of failure, or none. */
        void pair(ComputerDetails pc, String pin, String failure) {
            paired = null;
            HostActions actions = new HostActions(activity.get(), new HostActions.Callbacks() {
                @Override public ComputerManagerService.ComputerManagerBinder binder() { return binder; }
                @Override public boolean isForeground() { return true; }
                @Override public void onPaired(ComputerDetails computer) { paired = computer; }
                @Override public void onRemoved(ComputerDetails computer) { }
                @Override public void onRenamed(ComputerDetails computer) { }
                @Override public void onWakeSent(ComputerDetails computer) { }
                @Override public void pausePolling() { }
                @Override public void resumePolling() { }
            });
            HostFlowRoutes.runPairWorker(activity.get(), actions, binder, pc, null, pin, false, null, 0);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            AlertDialog shown = ReflectionHelpers.getField(actions, "errorDialog");
            if (failure == null) assertNull(shown);
            else HostFailureDialog.check(shown, failure);
            actions.destroy();
        }

        boolean askedToPair() {
            return server.requests().stream().anyMatch(request -> request.path.endsWith("/pair"));
        }

        @Override public void close() throws Exception {
            activity.pause().stop().destroy();
            service.destroy();
            server.close();
        }
    }

    @Before
    public void useExistingClientIdentity() throws IOException {
        File directory = RuntimeEnvironment.getApplication().getFilesDir();
        try (InputStream certificate = NativeApiFixtures.class.getResourceAsStream("/other.pem")) {
            Files.copy(certificate, new File(directory, "client.crt").toPath());
        }
        Files.write(new File(directory, "client.key").toPath(),
                NativeApiFixtures.otherIdentity().keys.getPrivate().getEncoded());
    }

    @After
    public void cleanup() {
        NightjarHostsJni.hostManagerResetForTests();
        HostMetaStores.resetForTests();
        ComputerDatabaseManager.resetForTests();
    }

    @Test
    public void theOldCertificateStaysUntilThePinWasRight() throws Exception {
        try (Bench bench = new Bench(new Pc("tower", "1234"))) {
            bench.binder.renameComputer("tower", "Den");
            bench.pair(bench.away(), "9999", RuntimeEnvironment.getApplication().getString(R.string.pair_incorrect_pin));
            assertNull(bench.paired);
            assertEquals(bench.old, bench.binder.getComputer("tower").serverCert);

            bench.pair(bench.away(), "1234", null);
            assertNotNull(bench.paired);
            assertEquals(ComputerDetails.State.ONLINE, bench.paired.state);
            ComputerDetails now = bench.binder.getComputer("tower");
            assertNotEquals(bench.old, bench.server.serverCert());
            assertEquals(bench.server.serverCert(), now.serverCert);
            assertEquals("Den", now.displayName());
            assertEquals(1, bench.binder.getSavedComputers().size());
        }
    }

    @Test
    public void anotherPcNeverTakesThePlaceOfTheSavedOne() throws Exception {
        try (Bench bench = new Bench(new Pc("other", "1234"))) {
            bench.pair(bench.away(), "1234",
                    RuntimeEnvironment.getApplication().getString(R.string.pair_again_other_pc, "other", "Tower"));
            assertNull(bench.paired);
            assertFalse("no PIN for a PC the player did not choose", bench.askedToPair());
            assertEquals(bench.old, bench.binder.getComputer("tower").serverCert);
            ComputerDetails other = bench.binder.getComputer("other");
            assertNotNull("it gets a card of its own", other);
            assertNull(other.serverCert);
        }
    }
}
