/**
 * Embedded TLS-pinned WebView viewer for the paired host's Web Console (e.g. Rubylight Web UI
 * on https://<host>:47990). Strictly pins SSL error handling against the paired host's X.509
 * certificate SHA-256 fingerprint and rejects any mismatched or unknown certificate.
 *
 * Adapted in concept from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus,
 * SunshineWebUiActivity.kt, GPL-3.0), hardened to strict fail-closed certificate pinning.
 */
package com.limelight;

import android.annotation.SuppressLint;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.net.http.SslCertificate;
import android.net.http.SslError;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.HttpAuthHandler;
import android.webkit.SslErrorHandler;
import android.webkit.WebChromeClient;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeCapabilities;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.NightjarActivity;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;

import java.io.ByteArrayInputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.security.cert.CertificateEncodingException;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;

/**
 * Opens a paired host's HTTPS Web Console inside Nightjar with strict X.509 SHA-256 certificate
 * pinning and a toolbar fallback to open the URL in the system browser.
 */
public class HostWebUiActivity extends NightjarActivity {
    public static final String EXTRA_URL = "com.limelight.HostWebUi.URL";
    public static final String EXTRA_TITLE = "com.limelight.HostWebUi.TITLE";
    public static final String EXTRA_SERVER_CERT_DER = "com.limelight.HostWebUi.SERVER_CERT_DER";
    public static final String EXTRA_CONSOLE_CERT_SHA256 = "com.limelight.HostWebUi.CONSOLE_CERT_SHA256";
    public static final String EXTRA_HOST_UUID = "com.limelight.HostWebUi.HOST_UUID";

    private WebView webView;
    private View errorPanel;
    private boolean loadFailed;
    private ProgressBar progressBar;
    private TextView titleView;
    private String initialUrl;
    private byte[] pinnedCertSha256;
    private byte[] pinnedConsoleCertSha256;
    private boolean certMismatchAlertShown;

    /** Creates an intent to open {@code url} pinned to {@code serverCert}'s DER encoding. */
    public static Intent createIntent(Context context, String url, String hostTitle, X509Certificate serverCert) {
        return createIntent(context, url, hostTitle, serverCert, null);
    }

    /**
     * Creates an intent to open {@code url} pinned to {@code serverCert}'s DER encoding and/or an
     * optional mTLS-advertised Web Console leaf certificate SHA-256 hex fingerprint.
     */
    public static Intent createIntent(Context context, String url, String hostTitle,
                                      X509Certificate serverCert, String consoleCertSha256) {
        byte[] der = null;
        if (serverCert != null) {
            try {
                der = serverCert.getEncoded();
            } catch (CertificateEncodingException e) {
                LimeLog.warning("HostWebUiActivity: could not encode paired server cert: " + e.getMessage());
            }
        }
        return createIntent(context, url, hostTitle, der, consoleCertSha256);
    }

    /** Creates an intent to open {@code url} pinned to {@code serverCertDer}. */
    public static Intent createIntent(Context context, String url, String hostTitle, byte[] serverCertDer) {
        return createIntent(context, url, hostTitle, serverCertDer, null);
    }

    /**
     * Creates an intent to open {@code url} pinned to {@code serverCertDer} and/or an optional
     * mTLS-advertised Web Console leaf certificate SHA-256 hex fingerprint.
     */
    public static Intent createIntent(Context context, String url, String hostTitle,
                                      byte[] serverCertDer, String consoleCertSha256) {
        Intent intent = new Intent(context, HostWebUiActivity.class);
        intent.putExtra(EXTRA_URL, url);
        if (hostTitle != null) {
            intent.putExtra(EXTRA_TITLE, hostTitle);
        }
        if (serverCertDer != null && serverCertDer.length > 0) {
            intent.putExtra(EXTRA_SERVER_CERT_DER, serverCertDer);
        }
        if (consoleCertSha256 != null && !consoleCertSha256.trim().isEmpty()) {
            intent.putExtra(EXTRA_CONSOLE_CERT_SHA256, consoleCertSha256.trim());
        }
        return intent;
    }

    /** Convenience launcher for a {@link ComputerDetails} entry. Returns false if no Web UI URL exists. */
    public static boolean openForComputer(Context context, ComputerDetails computer) {
        if (computer == null) {
            return false;
        }
        String url = ServerHelper.getHostSettingsUrl(computer);
        if (url == null) {
            return false;
        }
        String consoleCertSha256 = NativeCapabilities.consoleCertSha256(KnownCapabilities.of(computer.uuid));
        Intent intent = createIntent(context, url, computer.displayName(), computer.serverCert, consoleCertSha256);
        if (computer.uuid != null && !computer.uuid.isEmpty()) {
            intent.putExtra(EXTRA_HOST_UUID, computer.uuid);
        }
        context.startActivity(intent);
        return true;
    }

    /**
     * Parses a 64-character hexadecimal SHA-256 fingerprint into its 32-byte digest, or returns
     * {@code null} when null, empty, wrong length, or containing non-hex characters.
     */
    public static byte[] sha256FingerprintFromHex(String hex) {
        if (hex == null) {
            return null;
        }
        String trimmed = hex.trim();
        if (trimmed.length() != 64) {
            return null;
        }
        byte[] out = new byte[32];
        for (int i = 0; i < 32; i++) {
            int hi = Character.digit(trimmed.charAt(i * 2), 16);
            int lo = Character.digit(trimmed.charAt(i * 2 + 1), 16);
            if (hi < 0 || lo < 0) {
                return null;
            }
            out[i] = (byte) ((hi << 4) | lo);
        }
        return out;
    }

    /**
     * Parses DER-encoded X.509 certificate bytes and returns their 32-byte SHA-256 fingerprint,
     * or null if invalid or empty.
     */
    public static byte[] sha256FingerprintFromDer(byte[] certDer) {
        if (certDer == null || certDer.length == 0) {
            return null;
        }
        try {
            X509Certificate cert = (X509Certificate) CertificateFactory.getInstance("X.509")
                    .generateCertificate(new ByteArrayInputStream(certDer));
            return sha256(cert.getEncoded());
        } catch (CertificateException | ClassCastException e) {
            return null;
        }
    }

    /**
     * Constant-time verification that {@code presented} matches any valid 32-byte SHA-256 digest
     * in {@code pinnedSha256s}. Always returns false when {@code presented} is missing or no valid
     * pin matches.
     */
    public static boolean matchesAnyPinnedCertificate(X509Certificate presented, byte[]... pinnedSha256s) {
        if (presented == null || pinnedSha256s == null || pinnedSha256s.length == 0) {
            return false;
        }
        byte[] actual;
        try {
            actual = sha256(presented.getEncoded());
        } catch (CertificateEncodingException e) {
            return false;
        }
        for (byte[] pin : pinnedSha256s) {
            if (pin != null && pin.length == 32 && MessageDigest.isEqual(pin, actual)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Constant-time verification that {@code presented} matches {@code pinnedSha256}.
     * Always returns false when either input is missing, invalid, or mismatched.
     */
    public static boolean matchesPinnedCertificate(byte[] pinnedSha256, X509Certificate presented) {
        return matchesAnyPinnedCertificate(presented, pinnedSha256);
    }

    /**
     * Extracts the underlying {@link X509Certificate} from an Android {@link SslCertificate}
     * across API 25–37+.
     */
    public static X509Certificate extractX509Certificate(SslCertificate sslCertificate) {
        if (sslCertificate == null) {
            return null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            X509Certificate direct = sslCertificate.getX509Certificate();
            if (direct != null) {
                return direct;
            }
        }
        Bundle state = SslCertificate.saveState(sslCertificate);
        if (state == null) {
            return null;
        }
        byte[] der = state.getByteArray("x509-certificate");
        if (der == null || der.length == 0) {
            return null;
        }
        try {
            return (X509Certificate) CertificateFactory.getInstance("X.509")
                    .generateCertificate(new ByteArrayInputStream(der));
        } catch (CertificateException | ClassCastException e) {
            return null;
        }
    }

    /** Minimal callback abstraction over Android's package-private-constructor {@link SslErrorHandler}. */
    public interface SslDecisionHandler {
        void proceed();
        void cancel();
    }

    /**
     * Strictly enforces X.509 SHA-256 certificate pinning AND same-origin host scoping for a
     * WebView SSL error: calls {@link SslDecisionHandler#proceed()} ONLY when {@code errorUrl}
     * matches {@code initialUrl}'s HTTPS origin (scheme, host, effective port) AND {@code presented}
     * matches either {@code serverCertSha256} (pairing identity cert, e.g. Sunshine/Apollo/Vibepollo)
     * or {@code consoleCertSha256} (Rubylight Web Console leaf cert advertised over mTLS
     * {@code /api/native/v1/capabilities}). Unconditionally calls {@link SslDecisionHandler#cancel()}
     * otherwise.
     *
     * @return {@code true} if same-origin + pinned certificate matched and proceeded; {@code false} if rejected.
     */
    public static boolean handlePinnedSslError(String initialUrl, String errorUrl,
                                               byte[] serverCertSha256, byte[] consoleCertSha256,
                                               X509Certificate presented,
                                               SslDecisionHandler handler) {
        if (isSameHostOrigin(initialUrl, errorUrl)
                && matchesAnyPinnedCertificate(presented, consoleCertSha256, serverCertSha256)) {
            handler.proceed();
            return true;
        }
        handler.cancel();
        return false;
    }

    /** Overload accepting Android's {@link SslCertificate} directly with both server and console pins. */
    public static boolean handlePinnedSslError(String initialUrl, String errorUrl,
                                               byte[] serverCertSha256, byte[] consoleCertSha256,
                                               SslCertificate sslCertificate,
                                               SslDecisionHandler handler) {
        return handlePinnedSslError(initialUrl, errorUrl, serverCertSha256, consoleCertSha256,
                extractX509Certificate(sslCertificate), handler);
    }

    /** Overload accepting Android's {@link SslCertificate} and {@link SslErrorHandler} with both pins. */
    public static boolean handlePinnedSslError(String initialUrl, String errorUrl,
                                               byte[] serverCertSha256, byte[] consoleCertSha256,
                                               SslCertificate sslCertificate,
                                               SslErrorHandler handler) {
        return handlePinnedSslError(initialUrl, errorUrl, serverCertSha256, consoleCertSha256,
                extractX509Certificate(sslCertificate),
                new SslDecisionHandler() {
                    @Override public void proceed() { handler.proceed(); }
                    @Override public void cancel() { handler.cancel(); }
                });
    }

    /**
     * Strictly enforces X.509 SHA-256 certificate pinning AND same-origin host scoping for a
     * WebView SSL error against a single pinned SHA-256 fingerprint.
     */
    public static boolean handlePinnedSslError(String initialUrl, String errorUrl,
                                               byte[] pinnedSha256, X509Certificate presented,
                                               SslDecisionHandler handler) {
        return handlePinnedSslError(initialUrl, errorUrl, pinnedSha256, null, presented, handler);
    }

    /** Overload accepting an {@link X509Certificate} directly when the caller already verified origin. */
    public static boolean handlePinnedSslError(byte[] pinnedSha256, X509Certificate presented,
                                               SslDecisionHandler handler) {
        if (matchesPinnedCertificate(pinnedSha256, presented)) {
            handler.proceed();
            return true;
        }
        handler.cancel();
        return false;
    }

    /** Overload accepting Android's {@link SslCertificate} directly with origin verification. */
    public static boolean handlePinnedSslError(String initialUrl, String errorUrl,
                                               byte[] pinnedSha256, SslCertificate sslCertificate,
                                               SslDecisionHandler handler) {
        return handlePinnedSslError(initialUrl, errorUrl, pinnedSha256,
                extractX509Certificate(sslCertificate), handler);
    }

    /** Overload accepting Android's {@link SslCertificate} directly. */
    public static boolean handlePinnedSslError(byte[] pinnedSha256, SslCertificate sslCertificate,
                                               SslDecisionHandler handler) {
        return handlePinnedSslError(pinnedSha256, extractX509Certificate(sslCertificate), handler);
    }

    /** Overload accepting Android's {@link SslCertificate} and {@link SslErrorHandler} directly. */
    public static boolean handlePinnedSslError(String initialUrl, String errorUrl,
                                               byte[] pinnedSha256, SslCertificate sslCertificate,
                                               SslErrorHandler handler) {
        return handlePinnedSslError(initialUrl, errorUrl, pinnedSha256,
                extractX509Certificate(sslCertificate),
                new SslDecisionHandler() {
                    @Override public void proceed() { handler.proceed(); }
                    @Override public void cancel() { handler.cancel(); }
                });
    }

    /** Validates that {@code url} is a non-empty HTTPS URL before loading in WebView. */
    public static boolean isAllowedWebUiUrl(String url) {
        if (url == null || url.isEmpty()) {
            return false;
        }
        Uri parsed = Uri.parse(url);
        return "https".equalsIgnoreCase(parsed.getScheme())
                && parsed.getHost() != null
                && !parsed.getHost().isEmpty();
    }

    /**
     * Returns true only when both URLs are valid HTTPS URLs sharing the same case-insensitive
     * host and effective TCP port (defaulting to 443).
     */
    public static boolean isSameHostOrigin(String initialUrl, String candidateUrl) {
        if (!isAllowedWebUiUrl(initialUrl) || !isAllowedWebUiUrl(candidateUrl)) {
            return false;
        }
        Uri base = Uri.parse(initialUrl);
        Uri cand = Uri.parse(candidateUrl);
        String baseHost = normalizeHost(base.getHost());
        String candHost = normalizeHost(cand.getHost());
        if (baseHost == null || candHost == null || !baseHost.equalsIgnoreCase(candHost)) {
            return false;
        }
        int basePort = base.getPort() != -1 ? base.getPort() : 443;
        int candPort = cand.getPort() != -1 ? cand.getPort() : 443;
        return basePort == candPort;
    }

    /** Returns true when {@code authHost} matches the pinned host name from {@code initialUrl}. */
    public static boolean isSameHostName(String initialUrl, String authHost) {
        if (!isAllowedWebUiUrl(initialUrl) || authHost == null || authHost.isEmpty()) {
            return false;
        }
        String baseHost = normalizeHost(Uri.parse(initialUrl).getHost());
        String candHost = normalizeHost(authHost);
        return baseHost != null && candHost != null && baseHost.equalsIgnoreCase(candHost);
    }

    private static String normalizeHost(String host) {
        if (host == null || host.isEmpty()) {
            return null;
        }
        if (host.startsWith("[") && host.endsWith("]") && host.length() > 2) {
            return host.substring(1, host.length() - 1);
        }
        return host;
    }

    private static byte[] sha256(byte[] data) {
        try {
            return MessageDigest.getInstance("SHA-256").digest(data);
        } catch (NoSuchAlgorithmException e) {
            throw new IllegalStateException("SHA-256 unavailable", e);
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        UiHelper.setLocale(this);
        super.onCreate(savedInstanceState);
        setContentView(R.layout.activity_host_webui);

        initialUrl = getIntent().getStringExtra(EXTRA_URL);
        if (!isAllowedWebUiUrl(initialUrl)) {
            Toast.makeText(this, R.string.webui_unavailable, Toast.LENGTH_SHORT).show();
            finish();
            return;
        }
        pinnedCertSha256 = sha256FingerprintFromDer(getIntent().getByteArrayExtra(EXTRA_SERVER_CERT_DER));
        String consoleCertHex = getIntent().getStringExtra(EXTRA_CONSOLE_CERT_SHA256);
        if (consoleCertHex == null || consoleCertHex.trim().isEmpty()) {
            String hostUuid = getIntent().getStringExtra(EXTRA_HOST_UUID);
            if (hostUuid != null && !hostUuid.isEmpty()) {
                consoleCertHex = NativeCapabilities.consoleCertSha256(KnownCapabilities.of(hostUuid));
            }
        }
        pinnedConsoleCertSha256 = sha256FingerprintFromHex(consoleCertHex);

        titleView = findViewById(R.id.webui_title);
        TextView subtitleView = findViewById(R.id.webui_subtitle);
        progressBar = findViewById(R.id.webui_progress);
        webView = findViewById(R.id.webui_webview);
        errorPanel = findViewById(R.id.webui_error_panel);
        findViewById(R.id.webui_error_retry).setOnClickListener(v -> {
            loadFailed = false;
            errorPanel.setVisibility(View.GONE);
            webView.setVisibility(View.VISIBLE);
            webView.loadUrl(initialUrl);
        });
        findViewById(R.id.webui_error_back).setOnClickListener(v -> {
            if (webView.canGoBack()) {
                loadFailed = false;
                errorPanel.setVisibility(View.GONE);
                webView.setVisibility(View.VISIBLE);
                webView.goBack();
            } else {
                finish();
            }
        });

        String hostTitle = getIntent().getStringExtra(EXTRA_TITLE);
        titleView.setText(hostTitle != null && !hostTitle.isEmpty()
                ? hostTitle : getString(R.string.host_administration_menu));
        subtitleView.setText(initialUrl);

        findViewById(R.id.webui_back).setOnClickListener(v -> {
            if (webView.canGoBack()) {
                webView.goBack();
            } else {
                finish();
            }
        });
        findViewById(R.id.webui_refresh).setOnClickListener(v -> {
            if (!hasAnyCertificatePin()) {
                showCertRejectedDialog();
                return;
            }
            certMismatchAlertShown = false;
            webView.reload();
        });
        findViewById(R.id.webui_open_browser).setOnClickListener(v -> openInExternalBrowser());

        // Fail closed BEFORE loading any network resource when no paired host certificate pin is present.
        if (!hasAnyCertificatePin()) {
            LimeLog.warning("HostWebUiActivity: refusing unpinned WebUI load (missing paired serverCert and console_cert_sha256)");
            showCertRejectedDialog();
            UiHelper.notifyNewRootView(this);
            return;
        }

        WebSettings settings = webView.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setUseWideViewPort(true);
        settings.setLoadWithOverviewMode(true);
        settings.setBuiltInZoomControls(true);
        settings.setDisplayZoomControls(false);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);

        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, android.webkit.WebResourceRequest request) {
                Uri target = request != null ? request.getUrl() : null;
                if (target == null) {
                    return true;
                }
                String targetUrl = target.toString();
                if (isSameHostOrigin(initialUrl, targetUrl)) {
                    return false;
                }
                if (isAllowedWebUiUrl(targetUrl)) {
                    openUrlInExternalBrowser(targetUrl);
                }
                return true;
            }

            @Override
            public void onReceivedSslError(WebView view, SslErrorHandler handler, SslError error) {
                SslCertificate cert = error != null ? error.getCertificate() : null;
                String errorUrl = error != null ? error.getUrl() : null;
                onSslError(errorUrl, extractX509Certificate(cert), new SslDecisionHandler() {
                    @Override public void proceed() { handler.proceed(); }
                    @Override public void cancel() { handler.cancel(); }
                });
            }

            @Override
            public void onReceivedHttpAuthRequest(WebView view, HttpAuthHandler handler,
                                                  String host, String realm) {
                if (!isSameHostName(initialUrl, host)) {
                    LimeLog.warning("HostWebUiActivity: rejected cross-host HTTP auth request from " + host);
                    handler.cancel();
                    return;
                }
                promptHttpAuth(handler, host, realm);
            }

            @Override
            public void onReceivedError(WebView view, android.webkit.WebResourceRequest request,
                                        android.webkit.WebResourceError error) {
                if (request != null && request.isForMainFrame()) {
                    loadFailed = true;
                    LimeLog.warning("HostWebUiActivity: page failed to load: "
                            + (error != null ? error.getDescription() : "unknown error"));
                    showLoadError();
                }
            }

            @Override
            public void onPageStarted(WebView view, String url, Bitmap favicon) {
                loadFailed = false;
                progressBar.setVisibility(View.VISIBLE);
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                progressBar.setVisibility(View.GONE);
                // A failed load still finishes: the error panel, not a blank page, is the outcome.
                if (loadFailed) showLoadError();
            }
        });

        webView.setWebChromeClient(new WebChromeClient() {
            @Override
            public void onProgressChanged(WebView view, int newProgress) {
                progressBar.setProgress(newProgress);
            }

            @Override
            public void onReceivedTitle(WebView view, String title) {
                if (title != null && !title.isEmpty()) {
                    titleView.setText(title);
                }
            }
        });

        if (savedInstanceState != null) {
            webView.restoreState(savedInstanceState);
        } else {
            webView.loadUrl(initialUrl);
        }
        UiHelper.notifyNewRootView(this);
    }

    /** A localized panel over the blank failed page: retry the load, or leave. */
    private void showLoadError() {
        progressBar.setVisibility(View.GONE);
        webView.setVisibility(View.GONE);
        errorPanel.setVisibility(View.VISIBLE);
    }

    private boolean hasAnyCertificatePin() {
        return pinnedCertSha256 != null || pinnedConsoleCertSha256 != null;
    }

    /** Package-private entry shared by {@link WebViewClient#onReceivedSslError} and Robolectric tests. */
    boolean onSslError(String errorUrl, X509Certificate presented, SslDecisionHandler handler) {
        boolean allowed = handlePinnedSslError(
                initialUrl, errorUrl, pinnedCertSha256, pinnedConsoleCertSha256, presented, handler);
        if (!allowed) {
            LimeLog.warning("HostWebUiActivity: rejected unpinned/mismatched/cross-origin TLS certificate for "
                    + (errorUrl != null ? errorUrl : initialUrl));
            if (isSameHostOrigin(initialUrl, errorUrl)) {
                showCertRejectedDialog();
            }
        }
        return allowed;
    }

    private void showCertRejectedDialog() {
        if (isFinishing() || isDestroyed() || certMismatchAlertShown) {
            return;
        }
        certMismatchAlertShown = true;
        int msgRes = !hasAnyCertificatePin()
                ? R.string.webui_ssl_no_pinned_cert
                : R.string.webui_ssl_mismatch_blocked;
        new NavigationDialogBuilder(this)
                .setTitle(R.string.webui_ssl_blocked_title)
                .setMessage(msgRes)
                .setPositiveButton(R.string.webui_open_in_browser, (d, w) -> {
                    if (openInExternalBrowser()) {
                        finish();
                    }
                })
                .setNegativeButton(android.R.string.cancel, (d, w) -> finish())
                .show();
    }

    private void promptHttpAuth(HttpAuthHandler handler, String host, String realm) {
        if (isFinishing() || isDestroyed()) {
            handler.cancel();
            return;
        }
        int pad = Math.round(16 * getResources().getDisplayMetrics().density);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(pad, pad, pad, 0);

        EditText userEdit = new EditText(this);
        userEdit.setHint(R.string.webui_auth_user_hint);
        userEdit.setInputType(InputType.TYPE_CLASS_TEXT);
        box.addView(userEdit);

        EditText passEdit = new EditText(this);
        passEdit.setHint(R.string.webui_auth_pass_hint);
        passEdit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        box.addView(passEdit);

        new NavigationDialogBuilder(this)
                .setTitle(getString(R.string.webui_auth_title, host != null ? host : ""))
                .setView(box)
                .setPositiveButton(android.R.string.ok, (d, w) ->
                        handler.proceed(userEdit.getText().toString(), passEdit.getText().toString()))
                .setNegativeButton(android.R.string.cancel, (d, w) -> handler.cancel())
                .setOnCancelListener(d -> handler.cancel())
                .show();
    }

    private boolean openInExternalBrowser() {
        String url = (webView != null && webView.getUrl() != null && isAllowedWebUiUrl(webView.getUrl()))
                ? webView.getUrl() : initialUrl;
        return openUrlInExternalBrowser(url);
    }

    private boolean openUrlInExternalBrowser(String url) {
        if (url == null || !isAllowedWebUiUrl(url)) {
            return false;
        }
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            return true;
        } catch (ActivityNotFoundException | SecurityException e) {
            Toast.makeText(this, R.string.host_administration_no_browser, Toast.LENGTH_LONG).show();
            return false;
        }
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        if (webView != null) {
            webView.saveState(outState);
        }
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (keyCode == KeyEvent.KEYCODE_BACK && webView != null && webView.canGoBack()) {
            webView.goBack();
            return true;
        }
        return super.onKeyDown(keyCode, event);
    }

    @Override
    protected void onDestroy() {
        if (webView != null) {
            if (webView.getParent() instanceof ViewGroup) {
                ((ViewGroup) webView.getParent()).removeView(webView);
            }
            webView.stopLoading();
            webView.destroy();
            webView = null;
        }
        super.onDestroy();
    }
}
