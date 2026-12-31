/**
 * Unit and Robolectric tests for HostWebUiActivity strict X.509 SHA-256 certificate pinning
 * (matching cert proceeds; mismatched, missing, or unpinned certs are strictly canceled),
 * URL validation, and HostMenu Web Console visibility.
 */
package com.limelight;

import android.app.Application;
import android.app.Dialog;
import android.content.DialogInterface;
import android.content.Intent;
import android.net.Uri;
import android.net.http.SslCertificate;
import android.webkit.WebView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.computers.HostMenu;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;

import org.bouncycastle.asn1.x500.X500Name;
import org.bouncycastle.cert.jcajce.JcaX509CertificateConverter;
import org.bouncycastle.cert.jcajce.JcaX509v3CertificateBuilder;
import org.bouncycastle.operator.ContentSigner;
import org.bouncycastle.operator.jcajce.JcaContentSignerBuilder;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.math.BigInteger;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.cert.X509Certificate;
import java.util.Date;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class HostWebUiPinningTest {

    /** With large text the page's title and the PC's name under it need more than the bar's usual height. */
    @Test
    @Config(fontScale = 2f)
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void theBarGrowsWithLargeText() {
        android.content.Context context = new android.view.ContextThemeWrapper(
                org.robolectric.RuntimeEnvironment.getApplication(), R.style.AppTheme);
        android.view.View page = android.view.LayoutInflater.from(context).inflate(R.layout.activity_host_webui, null);
        android.widget.TextView name = page.findViewById(R.id.webui_subtitle);
        name.setText("Wohnzimmer");
        page.measure(android.view.View.MeasureSpec.makeMeasureSpec(720, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(1280, android.view.View.MeasureSpec.EXACTLY));
        page.layout(0, 0, 720, 1280);
        android.view.View words = (android.view.View) name.getParent();
        assertTrue(words.getTop() >= 0);
        assertTrue(words.getBottom() <= page.findViewById(R.id.webui_toolbar).getHeight());
    }

    private static final class RecordingSslErrorHandler implements HostWebUiActivity.SslDecisionHandler {
        int proceedCount;
        int cancelCount;

        @Override
        public void proceed() {
            proceedCount++;
        }

        @Override
        public void cancel() {
            cancelCount++;
        }
    }

    private static final java.util.Map<String, X509Certificate> CERT_CACHE = new java.util.HashMap<>();

    private static X509Certificate generateSelfSignedCert(String cn, long serial) throws Exception {
        String keyId = cn + ":" + serial;
        synchronized (CERT_CACHE) {
            X509Certificate cached = CERT_CACHE.get(keyId);
            if (cached != null) return cached;
            com.limelight.nvstream.http.TestHttpServer.ensureIdentities();
            java.security.PrivateKey key = com.limelight.nvstream.http.TestHttpServer.hostKey();
            java.security.PublicKey pub = com.limelight.nvstream.http.TestHttpServer.hostCert().getPublicKey();
            X500Name subject = new X500Name("CN=" + cn);
            Date now = new Date();
            Date expiry = new Date(now.getTime() + 86_400_000L);
            JcaX509v3CertificateBuilder builder = new JcaX509v3CertificateBuilder(
                    subject, BigInteger.valueOf(serial), now, expiry, subject, pub);
            ContentSigner signer = new JcaContentSignerBuilder("SHA256withRSA").build(key);
            X509Certificate cert = new JcaX509CertificateConverter().getCertificate(builder.build(signer));
            CERT_CACHE.put(keyId, cert);
            return cert;
        }
    }

    @Test
    public void matchingPinnedCertificateProceedsAndMismatchedIsRejected() throws Exception {
        X509Certificate pairedHostCert = generateSelfSignedCert("paired-host", 101L);
        X509Certificate attackerCert = generateSelfSignedCert("mitm-host", 202L);
        byte[] pinnedSha256 = HostWebUiActivity.sha256FingerprintFromDer(pairedHostCert.getEncoded());
        assertNotNull(pinnedSha256);
        assertEquals(32, pinnedSha256.length);

        // Matching X.509 cert -> proceeds cleanly.
        RecordingSslErrorHandler allowHandler = new RecordingSslErrorHandler();
        assertTrue(HostWebUiActivity.handlePinnedSslError(pinnedSha256, pairedHostCert, allowHandler));
        assertEquals(1, allowHandler.proceedCount);
        assertEquals(0, allowHandler.cancelCount);

        // Matching SslCertificate wrapper -> proceeds cleanly.
        RecordingSslErrorHandler allowWrapper = new RecordingSslErrorHandler();
        assertTrue(HostWebUiActivity.handlePinnedSslError(
                pinnedSha256, new SslCertificate(pairedHostCert), allowWrapper));
        assertEquals(1, allowWrapper.proceedCount);
        assertEquals(0, allowWrapper.cancelCount);

        // Mismatched certificate -> strictly canceled, NEVER proceeds.
        RecordingSslErrorHandler rejectHandler = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(pinnedSha256, attackerCert, rejectHandler));
        assertEquals(0, rejectHandler.proceedCount);
        assertEquals(1, rejectHandler.cancelCount);

        // Mismatched SslCertificate wrapper -> strictly canceled.
        RecordingSslErrorHandler rejectWrapper = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(
                pinnedSha256, new SslCertificate(attackerCert), rejectWrapper));
        assertEquals(0, rejectWrapper.proceedCount);
        assertEquals(1, rejectWrapper.cancelCount);
    }

    @Test
    public void missingPinnedOrPresentedCertificateAlwaysCancels() throws Exception {
        X509Certificate cert = generateSelfSignedCert("some-host", 303L);
        byte[] pinned = HostWebUiActivity.sha256FingerprintFromDer(cert.getEncoded());

        RecordingSslErrorHandler noPresented = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(pinned, (X509Certificate) null, noPresented));
        assertEquals(0, noPresented.proceedCount);
        assertEquals(1, noPresented.cancelCount);

        RecordingSslErrorHandler noPin = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(null, cert, noPin));
        assertEquals(0, noPin.proceedCount);
        assertEquals(1, noPin.cancelCount);

        RecordingSslErrorHandler shortPin = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(new byte[16], cert, shortPin));
        assertEquals(0, shortPin.proceedCount);
        assertEquals(1, shortPin.cancelCount);

        assertNull(HostWebUiActivity.sha256FingerprintFromDer(new byte[]{1, 2, 3}));
        assertNull(HostWebUiActivity.sha256FingerprintFromDer(null));
    }

    @Test
    public void webUiUrlValidationAllowsOnlyHttpsWithHost() {
        assertTrue(HostWebUiActivity.isAllowedWebUiUrl("https://192.168.6.10:47990/"));
        assertTrue(HostWebUiActivity.isAllowedWebUiUrl("https://[fe80::1]:47990/"));
        assertFalse(HostWebUiActivity.isAllowedWebUiUrl("http://192.168.6.10:47990/"));
        assertFalse(HostWebUiActivity.isAllowedWebUiUrl("file:///etc/passwd"));
        assertFalse(HostWebUiActivity.isAllowedWebUiUrl("javascript:alert(1)"));
        assertFalse(HostWebUiActivity.isAllowedWebUiUrl(""));
        assertFalse(HostWebUiActivity.isAllowedWebUiUrl(null));
    }

    @Test
    public void sameOriginAndHostMatchingRulesEnforceStrictScoping() {
        String initial = "https://192.168.6.10:47990/";
        assertTrue(HostWebUiActivity.isSameHostOrigin(initial, "https://192.168.6.10:47990/config"));
        assertTrue(HostWebUiActivity.isSameHostOrigin("https://MyHost.local/", "https://myhost.local:443/api"));
        assertTrue(HostWebUiActivity.isSameHostOrigin("https://[fe80::1]:47990/", "https://[FE80::1]:47990/apps"));

        assertFalse(HostWebUiActivity.isSameHostOrigin(initial, "https://192.168.6.10:8443/"));
        assertFalse(HostWebUiActivity.isSameHostOrigin(initial, "https://evil.example:47990/"));
        assertFalse(HostWebUiActivity.isSameHostOrigin(initial, "http://192.168.6.10:47990/"));
        assertFalse(HostWebUiActivity.isSameHostOrigin(initial, null));

        assertTrue(HostWebUiActivity.isSameHostName(initial, "192.168.6.10"));
        assertTrue(HostWebUiActivity.isSameHostName("https://[fe80::1]:47990/", "fe80::1"));
        assertTrue(HostWebUiActivity.isSameHostName("https://[fe80::1]:47990/", "[FE80::1]"));
        assertFalse(HostWebUiActivity.isSameHostName(initial, "192.168.6.11"));
        assertFalse(HostWebUiActivity.isSameHostName(initial, ""));
        assertFalse(HostWebUiActivity.isSameHostName(initial, null));
    }

    @Test
    public void crossOriginSslErrorAlwaysCancelsEvenWithMatchingCert() throws Exception {
        X509Certificate pairedHostCert = generateSelfSignedCert("paired-host", 505L);
        byte[] pinnedSha256 = HostWebUiActivity.sha256FingerprintFromDer(pairedHostCert.getEncoded());
        String initialUrl = "https://192.168.6.10:47990/";

        RecordingSslErrorHandler sameOrigin = new RecordingSslErrorHandler();
        assertTrue(HostWebUiActivity.handlePinnedSslError(
                initialUrl, "https://192.168.6.10:47990/api/settings", pinnedSha256, pairedHostCert, sameOrigin));
        assertEquals(1, sameOrigin.proceedCount);
        assertEquals(0, sameOrigin.cancelCount);

        RecordingSslErrorHandler otherHost = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(
                initialUrl, "https://attacker.example:47990/", pinnedSha256, pairedHostCert, otherHost));
        assertEquals(0, otherHost.proceedCount);
        assertEquals(1, otherHost.cancelCount);

        RecordingSslErrorHandler otherPort = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(
                initialUrl, "https://192.168.6.10:47991/", pinnedSha256, pairedHostCert, otherPort));
        assertEquals(0, otherPort.proceedCount);
        assertEquals(1, otherPort.cancelCount);

        RecordingSslErrorHandler missingErrorUrl = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(
                initialUrl, null, pinnedSha256, pairedHostCert, missingErrorUrl));
        assertEquals(0, missingErrorUrl.proceedCount);
        assertEquals(1, missingErrorUrl.cancelCount);
    }

    @Test
    public void missingServerCertFailsClosedBeforeLoadingWebView() {
        Intent intent = HostWebUiActivity.createIntent(
                RuntimeEnvironment.getApplication(),
                "https://192.168.6.10:47990/", "Desk PC", (byte[]) null);
        HostWebUiActivity activity = Robolectric.buildActivity(HostWebUiActivity.class, intent)
                .create().start().resume().get();
        WebView webView = activity.findViewById(R.id.webui_webview);
        assertNotNull(webView);
        assertNull("WebView must never load an unpinned URL", shadowOf(webView).getLastLoadedUrl());
        assertNotNull("Cert rejection dialog must be presented", ShadowDialog.getLatestDialog());
    }

    private static String toHex(byte[] bytes) {
        StringBuilder sb = new StringBuilder(bytes.length * 2);
        for (byte b : bytes) {
            sb.append(String.format("%02x", b & 0xff));
        }
        return sb.toString();
    }

    @Test
    public void consoleCertSha256PinMatchesRubylightConsoleAndRejectsMismatchedCert() throws Exception {
        X509Certificate identityCert = generateSelfSignedCert("rubylight-identity", 601L);
        X509Certificate consoleCert = generateSelfSignedCert("rubylight-console", 602L);
        X509Certificate attackerCert = generateSelfSignedCert("mitm-host", 603L);

        byte[] serverPin = HostWebUiActivity.sha256FingerprintFromDer(identityCert.getEncoded());
        byte[] consolePin = HostWebUiActivity.sha256FingerprintFromDer(consoleCert.getEncoded());
        assertNotNull(serverPin);
        assertNotNull(consolePin);

        String consoleHex = toHex(consolePin);
        assertArrayEquals(consolePin, HostWebUiActivity.sha256FingerprintFromHex(consoleHex));
        assertArrayEquals(consolePin, HostWebUiActivity.sha256FingerprintFromHex(consoleHex.toUpperCase()));
        assertNull(HostWebUiActivity.sha256FingerprintFromHex(null));
        assertNull(HostWebUiActivity.sha256FingerprintFromHex("abcd"));
        assertNull(HostWebUiActivity.sha256FingerprintFromHex(consoleHex.substring(0, 63) + "z"));

        String initialUrl = "https://192.168.6.10:47990/";

        // Rubylight host serving console.pem on 47990 matches console_cert_sha256.
        RecordingSslErrorHandler allowConsole = new RecordingSslErrorHandler();
        assertTrue(HostWebUiActivity.handlePinnedSslError(
                initialUrl, initialUrl, serverPin, consolePin, consoleCert, allowConsole));
        assertEquals(1, allowConsole.proceedCount);
        assertEquals(0, allowConsole.cancelCount);

        // Sunshine/Apollo/Vibepollo host serving identity cert on 47990 still matches serverPin.
        RecordingSslErrorHandler allowServer = new RecordingSslErrorHandler();
        assertTrue(HostWebUiActivity.handlePinnedSslError(
                initialUrl, initialUrl, serverPin, consolePin, identityCert, allowServer));
        assertEquals(1, allowServer.proceedCount);
        assertEquals(0, allowServer.cancelCount);

        // Unknown/MITM cert is rejected even when both server and console pins are configured.
        RecordingSslErrorHandler rejectMitm = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(
                initialUrl, initialUrl, serverPin, consolePin, attackerCert, rejectMitm));
        assertEquals(0, rejectMitm.proceedCount);
        assertEquals(1, rejectMitm.cancelCount);

        // Cross-origin URL is still rejected even when console cert matches.
        RecordingSslErrorHandler rejectCrossOrigin = new RecordingSslErrorHandler();
        assertFalse(HostWebUiActivity.handlePinnedSslError(
                initialUrl, "https://evil.example:47990/", serverPin, consolePin, consoleCert, rejectCrossOrigin));
        assertEquals(0, rejectCrossOrigin.proceedCount);
        assertEquals(1, rejectCrossOrigin.cancelCount);

        // NativeCapabilities extracts host.console_cert_sha256 cleanly from /capabilities JSON.
        String capsJson = "{\"api_version\":1,\"host\":{\"name\":\"Desk PC\",\"version\":\"7.4.0\","
                + "\"console_cert_sha256\":\"" + consoleHex + "\"}}";
        assertEquals(consoleHex, NativeCapabilities.consoleCertSha256(capsJson));
        assertNull(NativeCapabilities.consoleCertSha256("{\"api_version\":1,\"host\":{\"name\":\"Older\"}}"));
    }

    @Test
    public void consoleCertOnlyIntentLoadsWebViewAndExternalBrowserFallbackWorksOnOlderHostMismatch() throws Exception {
        X509Certificate identityCert = generateSelfSignedCert("older-rubylight-identity", 701L);
        X509Certificate consoleCert = generateSelfSignedCert("older-rubylight-console", 702L);
        String url = "https://192.168.6.10:47990/";

        // Console pin alone is sufficient to load the WebView without failing closed.
        String consoleHex = toHex(HostWebUiActivity.sha256FingerprintFromDer(consoleCert.getEncoded()));
        Intent consoleOnlyIntent = HostWebUiActivity.createIntent(
                RuntimeEnvironment.getApplication(), url, "Desk PC", (byte[]) null, consoleHex);
        HostWebUiActivity consoleActivity = Robolectric.buildActivity(HostWebUiActivity.class, consoleOnlyIntent)
                .create().start().resume().get();
        WebView consoleWebView = consoleActivity.findViewById(R.id.webui_webview);
        assertEquals(url, shadowOf(consoleWebView).getLastLoadedUrl());
        RecordingSslErrorHandler consoleSslHandler = new RecordingSslErrorHandler();
        assertTrue("Activity pinned with console_cert_sha256 must accept matching console cert",
                consoleActivity.onSslError(url, consoleCert, consoleSslHandler));
        assertEquals(1, consoleSslHandler.proceedCount);
        assertEquals(0, consoleSslHandler.cancelCount);

        // Older 7.3 host without console_cert_sha256: port 47990 presents a different cert ->
        // WebView blocks it (no silent TLS bypass) and offers "Open in browser" fallback.
        ShadowDialog.reset();
        Intent olderHostIntent = HostWebUiActivity.createIntent(
                RuntimeEnvironment.getApplication(), url, "Older PC", identityCert, null);
        HostWebUiActivity olderActivity = Robolectric.buildActivity(HostWebUiActivity.class, olderHostIntent)
                .create().start().resume().get();

        RecordingSslErrorHandler sslHandler = new RecordingSslErrorHandler();
        assertFalse("Older host mismatched cert must NOT silently bypass TLS",
                olderActivity.onSslError(url, consoleCert, sslHandler));
        assertEquals(0, sslHandler.proceedCount);
        assertEquals(1, sslHandler.cancelCount);

        Dialog dialog = ShadowDialog.getLatestDialog();
        assertTrue("Cert rejection dialog should be an AlertDialog", dialog instanceof AlertDialog);
        ((AlertDialog) dialog).getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        org.robolectric.shadows.ShadowLooper.idleMainLooper();

        Intent launched = shadowOf(olderActivity).getNextStartedActivity();
        assertNotNull("Clicking Open in browser must launch external browser intent", launched);
        assertEquals(Intent.ACTION_VIEW, launched.getAction());
        assertEquals(Uri.parse(url), launched.getData());
    }

    @Test
    public void hostMenuOffersWebUiOnlyForOnlinePairedHostWithUrl() throws Exception {
        ComputerDetails online = new ComputerDetails();
        online.state = ComputerDetails.State.ONLINE;
        online.activeAddress = new ComputerDetails.AddressTuple("192.168.1.25", 47989);
        online.httpsPort = 47984;
        online.caps = HostCapabilities.UNKNOWN;

        // Without a paired serverCert, HostMenu does not offer the TLS-pinned embedded viewer.
        assertFalse(HostMenu.offersWebUi(online, PcGridAdapter.RowState.READY));

        online.serverCert = generateSelfSignedCert("paired-pc", 404L);
        assertTrue(HostMenu.offersWebUi(online, PcGridAdapter.RowState.READY));
        assertTrue(HostMenu.offersWebUi(online, PcGridAdapter.RowState.RUNNING));
        assertFalse(HostMenu.offersWebUi(online, PcGridAdapter.RowState.OFFLINE));
        assertFalse(HostMenu.offersWebUi(online, PcGridAdapter.RowState.NOT_PAIRED));
    }
}
