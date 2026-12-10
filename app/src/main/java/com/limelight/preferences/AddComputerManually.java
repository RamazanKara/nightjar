package com.limelight.preferences;

import java.io.IOException;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.SocketException;
import java.net.URI;
import java.net.URISyntaxException;
import java.net.UnknownHostException;
import java.util.Collections;
import java.util.concurrent.LinkedBlockingQueue;

import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.computers.InternetPlay;
import com.limelight.computers.Invites;
import com.limelight.nvstream.http.InviteLink;
import com.limelight.nvstream.http.PairingLink;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.Dialog;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.SpinnerDialog;
import com.limelight.utils.UiHelper;
import com.limelight.ui.TopAppBar;

import com.limelight.PcView;
import com.limelight.ui.NightjarActivity;
import android.Manifest;
import android.app.Activity;
import android.app.Service;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.IBinder;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.TextView;
import android.widget.Toast;

import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.core.content.ContextCompat;

public class AddComputerManually extends NightjarActivity {
    private TextView hostText;
    private com.google.android.material.textfield.TextInputLayout hostInput;
    private boolean submitting;
    private ComputerManagerService.ComputerManagerBinder managerBinder;
    private final LinkedBlockingQueue<String> computersToAdd = new LinkedBlockingQueue<>();
    // Written on the UI thread; the add thread reads it to learn that Back replaced it.
    private volatile Thread addThread;
    // The spinner an add thread shows, so coming back to the front can show it again (onStop
    // dismisses it without cancelling; the attempt itself keeps running and is still cancellable).
    private volatile String spinnerTitle;
    private volatile String spinnerMessage;
    private boolean managerServiceBound;
    private boolean foreground;
    // Opened to pair a link the user confirmed in PairLinkActivity: the link stays in memory, and this mark in the
    // intent also tells a screen back from Recents that it leaves to the PC list.
    static final String EXTRA_FROM_LINK = "com.limelight.preferences.FROM_LINK";
    /** Opens the camera at once: the + on the PCs page offers it. */
    public static final String EXTRA_SCAN = "com.limelight.preferences.SCAN_PAIRING_CODE";
    private boolean openedFromLink;
    // Pairs a PC added from a QR pairing link (Experimental); a typed address only adds it.
    private final HostActions hostActions = new HostActions(this, new HostActions.Callbacks() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return managerBinder; }
        @Override public boolean isForeground() { return foreground; }
        @Override public void onPaired(ComputerDetails computer) {
            Toast.makeText(AddComputerManually.this, R.string.addpc_qr_paired, Toast.LENGTH_LONG).show();
            finish();
        }
        @Override public void onRemoved(ComputerDetails computer) { }
        @Override public void onRenamed(ComputerDetails computer) { }
        @Override public void onWakeSent(ComputerDetails computer) { }
        @Override public void pausePolling() { }
        @Override public void resumePolling() { }
    });
    private final ActivityResultLauncher<Intent> scanner = registerForActivityResult(
            new ActivityResultContracts.StartActivityForResult(), result -> {
                Intent data = result.getData();
                if (result.getResultCode() == Activity.RESULT_OK && data != null) {
                    String link = data.getStringExtra(QrScanActivity.EXTRA_LINK);
                    if (link != null && !submitting) submit(link);
                }
            });
    // The camera is asked for only when Scan QR code is tapped.
    private final ActivityResultLauncher<String> cameraPermission = registerForActivityResult(
            new ActivityResultContracts.RequestPermission(), granted -> {
                if (granted) {
                    scanner.launch(new Intent(this, QrScanActivity.class));
                } else {
                    Dialog.displayDialog(this, getString(R.string.conn_error_title),
                            getString(R.string.addpc_qr_camera_denied), false);
                }
            });
    private final ServiceConnection serviceConnection = new ServiceConnection() {
        public void onServiceConnected(ComponentName className, final IBinder binder) {
            if (isFinishing() || isDestroyed()) {
                return;
            }
            managerBinder = ((ComputerManagerService.ComputerManagerBinder)binder);
            startAddThread();
        }

        public void onServiceDisconnected(ComponentName className) {
            joinAddThread();
            managerBinder = null;
        }
    };

    private boolean isWrongSubnetSiteLocalAddress(String address) {
        try {
            InetAddress targetAddress = InetAddress.getByName(address);
            if (!(targetAddress instanceof Inet4Address) || !targetAddress.isSiteLocalAddress()) {
                return false;
            }

            // We have a site-local address. Look for a matching local interface.
            for (NetworkInterface iface : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                for (InterfaceAddress addr : iface.getInterfaceAddresses()) {
                    if (!(addr.getAddress() instanceof Inet4Address) || !addr.getAddress().isSiteLocalAddress()) {
                        // Skip non-site-local or non-IPv4 addresses
                        continue;
                    }

                    if (isInSubnet(targetAddress.getAddress(), addr.getAddress().getAddress(), addr.getNetworkPrefixLength())) {
                        return false;
                    }
                }
            }

            // Couldn't find a matching interface
            return true;
        } catch (Exception e) {
            // Catch all exceptions because some broken Android devices
            // will throw an NPE from inside getNetworkInterfaces().
            e.printStackTrace();
            return false;
        }
    }

    static boolean isInSubnet(byte[] address, byte[] subnet, int prefixLength) {
        for (int i = 0; i < prefixLength; i++) {
            int mask = 0x80 >> (i % 8);
            if ((address[i / 8] & mask) != (subnet[i / 8] & mask)) {
                return false;
            }
        }
        return true;
    }

    static URI parseRawUserInputToUri(String rawUserInput) {
        try {
            // Try adding a scheme and parsing the remaining input.
            // This handles input like 127.0.0.1:47989, [::1], [::1]:47989, and 127.0.0.1.
            URI uri = new URI("moonlight://" + rawUserInput);
            if (isHostAddress(uri)) {
                return uri;
            }
        } catch (URISyntaxException ignored) {}

        try {
            // Attempt to escape the input as an IPv6 literal.
            // This handles input like ::1.
            URI uri = new URI("moonlight://[" + rawUserInput + "]");
            if (isHostAddress(uri)) {
                return uri;
            }
        } catch (URISyntaxException ignored) {}

        return null;
    }

    private static boolean isHostAddress(URI uri) {
        return uri.getHost() != null && !uri.getHost().isEmpty()
                && uri.getRawUserInfo() == null && uri.getRawQuery() == null && uri.getRawFragment() == null
                && (uri.getRawPath() == null || uri.getRawPath().isEmpty())
                && (uri.getPort() == -1 || (uri.getPort() > 0 && uri.getPort() <= 65535));
    }

    static final class HostPort {
        final String host;
        final int port;

        HostPort(String host, int port) {
            this.host = host;
            this.port = port;
        }
    }

    /**
     * Parses user-entered host[:port] or raw IPv6 literals, including hostnames with underscores
     * which {@link URI#getHost()} rejects per RFC 2396.
     */
    static HostPort parseHostInput(String rawUserInput) {
        if (rawUserInput == null || rawUserInput.isEmpty()) {
            return null;
        }
        URI uri = parseRawUserInputToUri(rawUserInput);
        if (uri != null) {
            return new HostPort(uri.getHost(), uri.getPort());
        }
        for (int i = 0; i < rawUserInput.length(); i++) {
            char c = rawUserInput.charAt(i);
            if (Character.isWhitespace(c) || c == '/' || c == '?' || c == '#' || c == '@') {
                return null;
            }
        }
        if (rawUserInput.startsWith("[")) {
            int close = rawUserInput.indexOf(']');
            if (close <= 1) return null;
            String host = rawUserInput.substring(1, close);
            if (close == rawUserInput.length() - 1) return new HostPort(host, -1);
            if (rawUserInput.charAt(close + 1) != ':') return null;
            return parsePortSuffix(host, rawUserInput.substring(close + 2));
        }
        int colon = rawUserInput.indexOf(':');
        if (colon < 0) {
            return rawUserInput.indexOf('_') >= 0 ? new HostPort(rawUserInput, -1) : null;
        }
        if (rawUserInput.indexOf(':', colon + 1) >= 0 || colon == 0) {
            return null;
        }
        String host = rawUserInput.substring(0, colon);
        if (host.indexOf('_') < 0) {
            return null;
        }
        return parsePortSuffix(host, rawUserInput.substring(colon + 1));
    }

    private static HostPort parsePortSuffix(String host, String portText) {
        if (portText.isEmpty()) return null;
        try {
            int port = Integer.parseInt(portText);
            return port > 0 && port <= 65535 ? new HostPort(host, port) : null;
        } catch (NumberFormatException e) {
            return null;
        }
    }

    /**
     * Opens an invite to play over the internet: the PC is looked for through the link's rendezvous (up to about a
     * minute), this device pairs as a guest with the link's secret, and the PC is kept with its internet details.
     */
    private void redeemInvite(String text, ComputerManagerService.ComputerManagerBinder binder) throws InterruptedException {
        InviteLink invite = InviteLink.parse(text);
        String name = Invites.shownName(this, invite);
        final Thread attempt = Thread.currentThread();
        spinnerTitle = getString(R.string.invite_connecting, name);
        spinnerMessage = getString(R.string.invite_connecting_hint);
        SpinnerDialog dialog = SpinnerDialog.displayDialog(this, spinnerTitle,
                spinnerMessage, () -> cancelAdd(attempt));
        ComputerDetails added = null;
        String failure = null;
        try {
            if (invite == null) {
                failure = getString(R.string.invite_not_a_link);
            } else if (invite.expired(System.currentTimeMillis() / 1000)) {
                failure = getString(R.string.invite_expired);
            } else {
                added = Invites.redeem(this, invite.text, binder);
            }
        } catch (InternetPlay.Unreachable e) {
            failure = Invites.errorText(this, e.getMessage());
        }
        dialog.dismiss();
        if (Thread.currentThread().isInterrupted() || isFinishing() || isDestroyed()) {
            throw new InterruptedException();
        }
        if (added != null) {
            String shown = added.name == null || added.name.isEmpty() ? name : added.name;
            forAttempt(attempt, () -> Dialog.displayDialog(this, getString(R.string.invite_accepted_title),
                    getString(R.string.invite_accepted, shown), true));
        } else {
            String words = failure;
            forAttempt(attempt, () -> Dialog.displayDialog(this, getString(R.string.invite_failed_title), words, false));
        }
    }

    private void doAddPc(String rawUserInput, ComputerManagerService.ComputerManagerBinder binder) throws InterruptedException {
        if (InviteLink.looksLikeLink(rawUserInput)) {
            redeemInvite(rawUserInput, binder);
            return;
        }
        boolean wrongSiteLocal = false;
        boolean invalidInput = false;
        boolean pinnedElsewhere = false;
        PairingLink link = PairingLink.parse(rawUserInput);
        boolean invalidLink = link == null && PairingLink.looksLikeLink(rawUserInput);
        ComputerDetails details = new ComputerDetails();
        boolean success;
        int portTestResult;

        // Back on the spinner stops this attempt and keeps the screen with the address, to be corrected.
        final Thread attempt = Thread.currentThread();
        spinnerTitle = getResources().getString(R.string.title_add_pc);
        spinnerMessage = getResources().getString(R.string.msg_add_pc);
        SpinnerDialog dialog = SpinnerDialog.displayDialog(this, spinnerTitle,
            spinnerMessage, () -> cancelAdd(attempt));

        try {
            // Check if we parsed a host address successfully
            HostPort parsed = link != null || invalidLink ? null : parseHostInput(rawUserInput);
            if (link != null) {
                details.manualAddress = new ComputerDetails.AddressTuple(link.host, link.port);
                ComputerManagerService.LinkAdd added = binder.addComputerForLink(details, link);
                pinnedElsewhere = added == ComputerManagerService.LinkAdd.CERTIFICATE_MISMATCH;
                success = added == ComputerManagerService.LinkAdd.ADDED;
                if (added == ComputerManagerService.LinkAdd.UNREACHABLE) {
                    wrongSiteLocal = isWrongSubnetSiteLocalAddress(link.host);
                }
            } else if (parsed != null && parsed.host != null && !parsed.host.isEmpty()) {
                String host = parsed.host;
                int port = parsed.port;

                // If a port was not specified, use the default
                if (port == -1) {
                    port = NvHTTP.DEFAULT_HTTP_PORT;
                }

                details.manualAddress = new ComputerDetails.AddressTuple(host, port);
                success = binder.addComputerBlocking(details);
                if (!success){
                    wrongSiteLocal = isWrongSubnetSiteLocalAddress(host);
                }
            } else {
                // Invalid user input
                success = false;
                invalidInput = true;
            }
        } catch (InterruptedException e) {
            // Propagate the InterruptedException to the caller for proper handling
            dialog.dismiss();
            throw e;
        } catch (IllegalArgumentException e) {
            // This can be thrown from OkHttp if the host fails to canonicalize to a valid name.
            // https://github.com/square/okhttp/blob/okhttp_27/okhttp/src/main/java/com/squareup/okhttp/HttpUrl.java#L705
            e.printStackTrace();
            success = false;
            invalidInput = true;
        }

        if (Thread.currentThread().isInterrupted()) {
            dialog.dismiss();
            throw new InterruptedException();
        }

        // Keep the SpinnerDialog open while testing connectivity
        if (!success && !wrongSiteLocal && !invalidInput && !pinnedElsewhere
                && PreferenceReader.conntestAuto(this)) {
            // Run the test before dismissing the spinner because it can take a few seconds.
            portTestResult = MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER, 443,
                    MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989);
        } else {
            // Don't bother with the test if we succeeded or the IP address was bogus
            portTestResult = MoonBridge.ML_TEST_RESULT_INCONCLUSIVE;
        }

        dialog.dismiss();

        if (Thread.currentThread().isInterrupted() || isFinishing() || isDestroyed()) {
            throw new InterruptedException();
        }

        if (invalidLink) {
            forAttempt(attempt, () -> Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), getResources().getString(R.string.addpc_qr_invalid), false));
        }
        else if (pinnedElsewhere) {
            forAttempt(attempt, () -> Dialog.displayDialog(this, getResources().getString(R.string.pair_pairing_title), getResources().getString(R.string.pair_qr_cert_mismatch), false));
        }
        else if (invalidInput) {
            forAttempt(attempt, () -> Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), getResources().getString(R.string.addpc_unknown_host), false));
        }
        else if (wrongSiteLocal) {
            forAttempt(attempt, () -> Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), getResources().getString(R.string.addpc_wrong_sitelocal), false));
        }
        else if (!success) {
            String dialogText;
            if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0)  {
                dialogText = getResources().getString(R.string.nettest_text_blocked);
            }
            else {
                dialogText = getResources().getString(R.string.addpc_fail);
            }
            forAttempt(attempt, () -> Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), dialogText, false));
        }
        else if (link != null) {
            // Added: pair now with the link's one-time PIN, refused if the PC's certificate is not the link's.
            final PairingLink pairingLink = link;
            ComputerDetails stored = binder.getComputer(details.uuid);
            final ComputerDetails computer = stored != null ? stored : details;
            forAttempt(attempt, () -> hostActions.pairWithLink(computer, pairingLink));
        }
        else {
            forAttempt(attempt, new Runnable() {
                @Override
                public void run() {
                Toast.makeText(AddComputerManually.this, getResources().getString(R.string.addpc_success), Toast.LENGTH_LONG).show();

                if (!isFinishing()) {
                    // Close the activity
                    AddComputerManually.this.finish();
                }
                }
            });
        }

    }

    private void startAddThread() {
        final ComputerManagerService.ComputerManagerBinder binder = managerBinder;
        addThread = new Thread() {
            @Override
            public void run() {
                final Thread self = this;
                // A thread Back replaced takes no further address, even if its interrupt was swallowed on the way.
                while (!isInterrupted() && addThread == self) {
                    try {
                        String computer = computersToAdd.take();
                        try {
                            doAddPc(computer, binder);
                        } finally {
                            runOnUiThread(() -> {
                                // After Back the form is the replacing thread's, which may be adding again already.
                                if (!isFinishing() && !isDestroyed() && (addThread == self || addThread == null)) {
                                    setSubmitting(false);
                                }
                            });
                        }
                    } catch (InterruptedException e) {
                        return;
                    }
                }
            }
        };
        addThread.setName("UI - AddComputerManually");
        addThread.start();
    }

    /** Back on the spinner: the attempt stops, a new thread takes the next address, and the form keeps its text. */
    private void cancelAdd(Thread attempt) {
        if (addThread != attempt) return;
        attempt.interrupt();
        if (openedFromLink) {
            // A link typed nothing into the form: Back leaves, as it does on the form itself.
            finish();
            return;
        }
        startAddThread();
        setSubmitting(false);
    }

    /** Runs {@code action} on the UI thread unless Back stopped {@code attempt} meanwhile or the screen is closing. */
    private void forAttempt(Thread attempt, Runnable action) {
        runOnUiThread(() -> {
            if (addThread == attempt && !isFinishing() && !isDestroyed()) action.run();
        });
    }

    private void joinAddThread() {
        if (addThread != null) {
            addThread.interrupt();

            addThread = null;
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        foreground = true;
        // onStop dismissed the spinner without cancelling the attempt (the thread keeps running
        // with the form disabled): show it again, still wired to the same cancel callback.
        Thread attempt = addThread;
        if (submitting && spinnerTitle != null && attempt != null && attempt.isAlive()) {
            SpinnerDialog.displayDialog(this, spinnerTitle, spinnerMessage, () -> cancelAdd(attempt));
        }
        hostActions.deliverPendingResult();
        // A screen an earlier link left open comes back rather than being created again, so this is not in onCreate.
        String confirmed = openedFromLink ? LinkGate.takeConfirmed() : null;
        if (confirmed != null) {
            submit(confirmed);
        }
    }

    @Override
    protected void onPause() {
        foreground = false;
        super.onPause();
    }

    @Override
    protected void onStop() {
        super.onStop();

        Dialog.closeDialogs(AddComputerManually.this);
        SpinnerDialog.closeDialogs(this);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();

        LinkGate.release(this, this);
        hostActions.destroy();
        joinAddThread();
        SpinnerDialog.closeDialogs(this);
        if (managerServiceBound) {
            unbindService(serviceConnection);
            managerServiceBound = false;
        }
        managerBinder = null;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        UiHelper.setLocale(this);
        boolean tv = com.limelight.ui.GlassForm.of(this) == com.limelight.ui.GlassForm.TELEVISION;
        if (tv) {
            // Prevent TV's floating IME from covering the QR button and hint on open; show only when the field is activated.
            getWindow().setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN
                    | android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        }

        setContentView(R.layout.activity_add_computer_manually);
        View content = findViewById(android.R.id.content);
        TopAppBar.setNavigation(TopAppBar.configure(this, R.id.add_pc_toolbar, getString(R.string.title_add_pc), 0),
                R.drawable.ic_close, android.R.string.cancel, R.id.add_pc_back, v -> finish());

        UiHelper.notifyNewRootView(this);

        this.hostText = content.findViewById(R.id.hostTextView);
        this.hostInput = content.findViewById(R.id.host_input);
        hostText.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {
                hostInput.setError(null);
            }
            @Override public void afterTextChanged(Editable value) { }
        });
        if (savedInstanceState != null) hostText.setText(savedInstanceState.getString("address", ""));
        hostText.setImeOptions(EditorInfo.IME_ACTION_DONE);
        hostText.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView textView, int actionId, KeyEvent keyEvent) {
                if (actionId == EditorInfo.IME_ACTION_DONE ||
                        (keyEvent != null &&
                                keyEvent.getAction() == KeyEvent.ACTION_DOWN &&
                                keyEvent.getKeyCode() == KeyEvent.KEYCODE_ENTER)) {
                    return handleDoneEvent();
                }
                else if (actionId == EditorInfo.IME_ACTION_PREVIOUS) {
                    // This is how the Fire TV dismisses the keyboard
                    InputMethodManager imm = (InputMethodManager)getSystemService(Context.INPUT_METHOD_SERVICE);
                    imm.hideSoftInputFromWindow(hostText.getWindowToken(), 0);
                    return false;
                }

                return false;
            }
        });

        content.findViewById(R.id.addPcButton).setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                handleDoneEvent();
            }
        });

        View scan = content.findViewById(R.id.scanQrButton);
        if (getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            scan.setVisibility(View.VISIBLE);
            content.findViewById(R.id.scanQrHint).setVisibility(View.VISIBLE);
            scan.setOnClickListener(view -> scanQr());
        }

        // Bind to the ComputerManager service
        managerServiceBound = bindService(new Intent(AddComputerManually.this,
                    ComputerManagerService.class), serviceConnection, Service.BIND_AUTO_CREATE);

        openedFromLink = getIntent().getBooleanExtra(EXTRA_FROM_LINK, false);
        // Once: coming back from the camera, the address field is the way on.
        if (savedInstanceState == null && getIntent().getBooleanExtra(EXTRA_SCAN, false)
                && getPackageManager().hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            scanQr();
        }
    }

    /** A screen opened for a link has nothing under it when the app was closed: the PC list comes next. */
    @Override
    public void finish() {
        if (openedFromLink && isTaskRoot()) {
            startActivity(new Intent(this, PcView.class));
        }
        super.finish();
    }

    @Override
    protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putString("address", hostText.getText().toString());
    }

    // Returns true if the event should be eaten
    private boolean handleDoneEvent() {
        if (submitting) return true;
        return submit(hostText.getText().toString());
    }

    private void scanQr() {
        if (submitting) return;
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            scanner.launch(new Intent(this, QrScanActivity.class));
        } else {
            cameraPermission.launch(Manifest.permission.CAMERA);
        }
    }

    /** Adds the PC at a typed address, or adds and pairs the one a pairing link (typed, pasted or scanned) names. */
    private boolean submit(String hostAddress) {
        hostAddress = hostAddress.trim();
        if (hostAddress.length() == 0) {
            hostInput.setError(getString(R.string.addpc_enter_ip));
            hostText.requestFocus();
            return true;
        }
        boolean isInvite = InviteLink.looksLikeLink(hostAddress);
        if (isInvite && InviteLink.parse(hostAddress) == null) {
            hostInput.setError(getString(R.string.invite_not_a_link));
            return true;
        }
        boolean isLink = isInvite || PairingLink.looksLikeLink(hostAddress);
        if (isLink && !isInvite && PairingLink.parse(hostAddress) == null) {
            hostInput.setError(getString(R.string.addpc_qr_invalid));
            return true;
        }
        if (!isLink && parseRawUserInputToUri(hostAddress) == null) {
            hostInput.setError(getString(R.string.add_pc_address_error));
            hostText.requestFocus();
            return true;
        }
        if (!managerServiceBound) {
            hostInput.setError(getString(R.string.add_pc_service_unavailable));
            return true;
        }

        hostInput.setError(null);
        setSubmitting(true);
        InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null) imm.hideSoftInputFromWindow(hostText.getWindowToken(), 0);
        computersToAdd.add(hostAddress);
        return true;
    }

    private void setSubmitting(boolean submitting) {
        this.submitting = submitting;
        if (!submitting) {
            spinnerTitle = null;
            spinnerMessage = null;
        }
        hostText.setEnabled(!submitting);
        TextView button = findViewById(R.id.addPcButton);
        button.setEnabled(!submitting);
        button.setText(submitting ? R.string.add_pc_connecting : R.string.addpc_button);
        // A link from outside waits for a request on its way, whichever way that ends.
        if (submitting) {
            LinkGate.hold(this);
        } else {
            LinkGate.release(this, this);
        }
    }
}
