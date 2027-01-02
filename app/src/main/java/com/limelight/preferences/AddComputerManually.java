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
import java.util.HashMap;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.FutureTask;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.function.Predicate;

import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.HostActions;
import com.limelight.console.HomeSettings;
import com.limelight.AppView;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.computers.InternetPlay;
import com.limelight.computers.Invites;
import com.limelight.nvstream.http.InviteLink;
import com.limelight.nvstream.http.PairingLink;
import com.limelight.nvstream.jni.Json;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.utils.Dialog;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.SpinnerDialog;
import com.limelight.utils.UiHelper;
import com.limelight.ui.TopAppBar;

import com.limelight.PcView;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.ShellBar;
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
import androidx.lifecycle.ViewModel;
import androidx.lifecycle.ViewModelProvider;

/**
 * Activity for manually adding a host by IP/hostname or pairing via a scanned QR code or deep
 * link.
 */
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
    private SpinnerDialog spinner;
    private String spinnerTitle;
    private String spinnerMessage;
    private boolean managerServiceBound;
    private boolean started;
    private boolean foreground;
    /** A PC that answered while this screen was in the background, to go on with once it is back. */
    private ComputerDetails addedInBackground;
    /** What was last asked for: an address, a pairing link or an invite. */
    private String requested;
    private long request;
    /** This screen came back to an answer: a link that is gone needs no word any more. */
    private boolean answered;
    /** A link holds a PIN or a secret: only memory takes it to the screen Android puts in this one's place. */
    public static final class KeptLink extends ViewModel {
        String text;
        /** The PC of an accepted invite, until its message is answered. */
        String accepted;
        /** Whose games follow that message. */
        String acceptedUuid;
        /** Why adding a PC failed, until that message is answered. */
        String failedTitle;
        String failed;
        /** The request that failed, and the last one any screen made: a link opens a screen of its own over this one. */
        long failedRequest;
        private static long lastRequest;

        /** Numbered by the clock, so a message kept while Android closed the app still tells which came later. */
        static long nextRequest() {
            return lastRequest = Math.max(lastRequest + 1, System.currentTimeMillis());
        }
        /** The tries at invites nobody was told the end of, for the whole app: leaving a screen does not stop one. */
        private static final Map<String, Redeem> REDEEMS = new HashMap<>();
        private Redeem redeem;

        private static final class Redeem extends FutureTask<ComputerDetails> {
            /** Who tells the player; null once the player left. */
            KeptLink waiting;
            volatile boolean failed;
            volatile ComputerDetails added;

            Redeem(Callable<ComputerDetails> ask) {
                super(ask);
            }

            @Override
            protected void set(ComputerDetails pc) {
                added = pc;
                super.set(pc);
            }

            @Override
            protected void setException(Throwable t) {
                failed = true;
                super.setException(t);
            }
        }

        /**
         * An invite works once and a try at it cannot be stopped: whoever asks meanwhile waits for the same answer.
         * Only a try the player left is made again, once it failed or its PC is no longer {@code listed}.
         */
        FutureTask<ComputerDetails> redeem(String invite, Predicate<ComputerDetails> listed, Callable<ComputerDetails> ask) {
            Redeem old;
            synchronized (REDEEMS) {
                old = REDEEMS.get(invite);
            }
            // Outside the lock, which the screen takes too: the PC service may take a while to answer.
            boolean over = old != null && (old.failed || (old.added != null && !listed.test(old.added)));
            synchronized (REDEEMS) {
                Redeem running = REDEEMS.get(invite);
                if (running == null || (over && running == old && running.waiting == null)) {
                    running = new Redeem(ask);
                    REDEEMS.put(invite, running);
                    new Thread(running, "Invite").start();
                }
                running.waiting = this;
                redeem = running;
                return running;
            }
        }

        /** The player was told: opening the invite again is a new try. */
        void told() {
            synchronized (REDEEMS) {
                REDEEMS.values().remove(redeem);
                redeem = null;
            }
        }

        /** The player does not wait for the answer any more. */
        void leave() {
            synchronized (REDEEMS) {
                // Another screen may be waiting for the same try by now.
                if (redeem != null && redeem.waiting == this) redeem.waiting = null;
                redeem = null;
            }
        }

        @Override
        protected void onCleared() {
            leave();
        }
    }
    private KeptLink kept;
    // Opened to pair a link the user confirmed in PairLinkActivity: the link stays in memory, and this mark in the
    // intent also tells a screen back from Recents that it leaves to the PC list.
    static final String EXTRA_FROM_LINK = "com.limelight.preferences.FROM_LINK";
    /** Opens the camera at once: the + on the PCs page offers it. */
    public static final String EXTRA_SCAN = "com.limelight.preferences.SCAN_PAIRING_CODE";
    private boolean openedFromLink;
    // Pairs the PC that was just added, from a typed address or a QR pairing link.
    private final HostActions hostActions = new HostActions(this, new HostActions.Callbacks() {
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return managerBinder; }
        @Override public boolean isForeground() { return foreground; }
        @Override public void onPaired(ComputerDetails computer) { openGames(computer); }
        // The PC is added already: its card offers Pair again.
        @Override public void onPairingCancelled() { finish(); }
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
        // URI treats an empty port as if no port were supplied. Keep a
        // trailing colon on a raw IPv6 address, where it belongs to the host.
        if (rawUserInput.endsWith(":") && portSeparator(rawUserInput) >= 0) {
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

    private static int portSeparator(String address) {
        int colon = address.lastIndexOf(':');
        if (colon <= 0) return -1;
        if (address.startsWith("[")) return address.indexOf(']') == colon - 1 ? colon : -1;
        return address.indexOf(':') == colon ? colon : -1;
    }

    /**
     * Cleans a pasted web console URL (such as {@code https://192.168.1.20:47990} or
     * {@code homepc:47990/}) through the shared {@code nightjar-policy} rule before passing it
     * to the strict {@link #parseHostInput(String)} parser.
     */
    static String cleanManualAddress(String rawUserInput) {
        if (rawUserInput == null) {
            return "";
        }
        String raw = NightjarJni.uriCall(Json.obj()
                .put("op", "clean_manual_address")
                .put("text", rawUserInput)
                .toString());
        return Json.parseObject(raw).optString("ok", rawUserInput.trim());
    }

    /** Cleans pasted web console URLs with the shared policy rule, then parses strictly. */
    static HostPort parseEnteredAddress(String rawUserInput) {
        return parseHostInput(cleanManualAddress(rawUserInput));
    }

    /** Give a targeted correction only when removing the port leaves a usable address. */
    static int addressError(String address) {
        int colon = portSeparator(address);
        if (colon > 0 && parseHostInput(address.substring(0, colon)) != null
                && parsePortSuffix("", address.substring(colon + 1)) == null) {
            return R.string.add_pc_port_error;
        }
        return R.string.add_pc_address_error;
    }

    /**
     * Opens an invite to play over the internet: the PC is looked for through the link's rendezvous (up to about a
     * minute), this device pairs as a guest with the link's secret, and the PC is kept with its internet details.
     */
    private void redeemInvite(String text, ComputerManagerService.ComputerManagerBinder binder) throws InterruptedException {
        InviteLink invite = InviteLink.parse(text);
        String name = Invites.shownName(this, invite);
        final Thread attempt = Thread.currentThread();
        beginConnecting(attempt, getString(R.string.invite_waiting_title, name), getString(R.string.invite_connecting_hint));
        ComputerDetails added = null;
        String failure = null;
        Context app = getApplicationContext();
        try {
            if (invite == null) {
                failure = getString(InviteLink.fromNewer(text) ? R.string.invite_newer : R.string.invite_not_a_link);
            } else if (invite.expired(System.currentTimeMillis() / 1000)) {
                failure = getString(R.string.invite_expired);
            } else {
                added = kept.redeem(invite.text, pc -> binder.getComputer(pc.uuid) != null,
                        () -> redeem(app, invite.text, binder, code -> updateConnectingMessage(
                                attempt, getString(R.string.invite_waiting_code, code)))).get();
            }
        } catch (ExecutionException e) {
            if (!(e.getCause() instanceof InternetPlay.Unreachable)) throw new IllegalStateException(e.getCause());
            failure = Invites.errorText(this, e.getCause().getMessage());
        }
        if (Thread.currentThread().isInterrupted() || isFinishing() || isDestroyed()) {
            throw new InterruptedException();
        }
        if (added != null) {
            String shown = added.name == null || added.name.isEmpty() ? name : added.name;
            String uuid = added.uuid;
            forAttempt(attempt, () -> inviteAccepted(shown, uuid));
        } else {
            String words = failure;
            forAttempt(attempt, () -> {
                kept.told();
                addFailed(getString(R.string.invite_failed_title), words);
            });
        }
    }

    /** Its OK opens the PC's games. Until then the message comes back with the screen: an empty form would say nothing. */
    @androidx.annotation.VisibleForTesting
    void inviteAccepted(String name, String uuid) {
        kept.told();
        kept.accepted = name;
        kept.acceptedUuid = uuid;
        if (started) showAccepted();
    }

    /** Left without its OK, this message comes back too: after a link the form alone has nothing to go by. */
    @androidx.annotation.VisibleForTesting
    void addFailed(String title, String words) {
        kept.failedTitle = title;
        kept.failed = words;
        kept.failedRequest = request;
        if (started) showFailed();
    }

    private void showFailed() {
        Dialog.displayDialog(this, kept.failedTitle, kept.failed, () -> kept.failed = null);
    }

    private void showAccepted() {
        Dialog.displayInformation(this, getString(R.string.invite_accepted_title),
                getString(R.string.invite_accepted, kept.accepted), this::openInvited);
    }

    /** The games the invite was for. {@link #finish} opens them where a link opened this screen on its own. */
    private void openInvited() {
        if (kept.acceptedUuid != null && !(openedFromLink && isTaskRoot())) {
            startActivity(new Intent(this, AppView.class)
                    .putExtra(AppView.NAME_EXTRA, kept.accepted)
                    .putExtra(AppView.UUID_EXTRA, kept.acceptedUuid));
        }
        finish();
    }

    /** The screen that asked may be gone by the answer. Without the service the PC of a spent invite could not be kept. */
    @androidx.annotation.VisibleForTesting
    static ComputerDetails redeem(Context app, String invite, ComputerManagerService.ComputerManagerBinder binder)
            throws InternetPlay.Unreachable {
        return redeem(app, invite, binder, null);
    }

    static ComputerDetails redeem(Context app, String invite, ComputerManagerService.ComputerManagerBinder binder,
                                  com.limelight.nvstream.jni.NightjarHostsJni.InviteCodeListener onCode)
            throws InternetPlay.Unreachable {
        ServiceConnection hold = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder service) { }
            @Override public void onServiceDisconnected(ComponentName name) { }
        };
        boolean bound = app.bindService(new Intent(app, ComputerManagerService.class), hold, Service.BIND_AUTO_CREATE);
        try {
            return Invites.redeem(app, invite, binder, onCode);
        } finally {
            if (bound) app.unbindService(hold);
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
        boolean anotherAnswers = false;
        PairingLink link = PairingLink.parse(rawUserInput);
        boolean invalidLink = link == null && PairingLink.looksLikeLink(rawUserInput);
        ComputerDetails details = new ComputerDetails();
        boolean success;
        int portTestResult;

        // Back on the spinner stops this attempt and keeps the screen with the address, to be corrected.
        final Thread attempt = Thread.currentThread();
        beginConnecting(attempt, getString(R.string.title_add_pc), getString(R.string.msg_add_pc));

        try {
            // Check if we parsed a host address successfully
            HostPort parsed = link != null || invalidLink ? null : parseEnteredAddress(rawUserInput);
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
                details.typedWithoutPort = parsed.port == -1;
                ComputerManagerService.LinkAdd added = binder.addTypedComputer(details);
                anotherAnswers = added == ComputerManagerService.LinkAdd.CERTIFICATE_MISMATCH;
                success = added == ComputerManagerService.LinkAdd.ADDED;
                if (added == ComputerManagerService.LinkAdd.UNREACHABLE) {
                    wrongSiteLocal = isWrongSubnetSiteLocalAddress(host);
                }
            } else {
                // Invalid user input
                success = false;
                invalidInput = true;
            }
        } catch (IllegalArgumentException e) {
            // This can be thrown from OkHttp if the host fails to canonicalize to a valid name.
            // https://github.com/square/okhttp/blob/okhttp_27/okhttp/src/main/java/com/squareup/okhttp/HttpUrl.java#L705
            e.printStackTrace();
            success = false;
            invalidInput = true;
        }

        if (Thread.currentThread().isInterrupted()) {
            throw new InterruptedException();
        }

        // Keep the SpinnerDialog open while testing connectivity
        if (!success && !wrongSiteLocal && !invalidInput && !pinnedElsewhere && !anotherAnswers) {
            // Run the test before dismissing the spinner because it can take a few seconds.
            portTestResult = MoonBridge.testClientConnectivity(ServerHelper.CONNECTION_TEST_SERVER, 443,
                    MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989);
        } else {
            // Don't bother with the test if we succeeded or the IP address was bogus
            portTestResult = MoonBridge.ML_TEST_RESULT_INCONCLUSIVE;
        }

        if (Thread.currentThread().isInterrupted() || isFinishing() || isDestroyed()) {
            throw new InterruptedException();
        }

        if (invalidLink) {
            forAttempt(attempt, () -> addFailed(getString(R.string.conn_error_title), getString(R.string.addpc_qr_invalid)));
        }
        else if (pinnedElsewhere) {
            forAttempt(attempt, () -> addFailed(getString(R.string.pair_pairing_title), getString(R.string.pair_qr_cert_mismatch)));
        }
        else if (anotherAnswers) {
            forAttempt(attempt, () -> addFailed(getString(R.string.conn_error_title), getString(R.string.pc_another_answers)));
        }
        else if (invalidInput) {
            forAttempt(attempt, () -> addFailed(getString(R.string.conn_error_title), getString(R.string.addpc_unknown_host)));
        }
        else if (wrongSiteLocal) {
            forAttempt(attempt, () -> addFailed(getString(R.string.conn_error_title), getString(R.string.addpc_wrong_sitelocal)));
        }
        else if (!success) {
            String dialogText;
            // A blocked test is one more thing to check: on a home network it says nothing about the PC.
            boolean blocked = portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0;
            // A scanned code has the PC's own address in it: nothing to check there.
            dialogText = getResources().getString(link != null ? R.string.pair_connection_fix : R.string.addpc_fail)
                    + (blocked ? "\n\n" + getResources().getString(R.string.nettest_text_blocked) : "");
            forAttempt(attempt, () -> addFailed(getString(R.string.conn_error_title), dialogText));
        }
        else if (link != null) {
            // Added: pair now with the link's one-time PIN, refused if the PC's certificate is not the link's.
            final PairingLink pairingLink = link;
            ComputerDetails stored = binder.getComputer(details.uuid);
            final ComputerDetails computer = stored != null ? stored : details;
            forAttempt(attempt, () -> hostActions.pairWithLink(computer, pairingLink));
        }
        else {
            ComputerDetails stored = binder.getComputer(details.uuid);
            forAttempt(attempt, () -> addedByAddress(stored != null ? stored : details));
        }

    }

    /** A PC added by its address is paired right away; one that is paired already only closes the form. */
    @androidx.annotation.VisibleForTesting
    void addedByAddress(ComputerDetails computer) {
        if (!foreground) {
            // The PC would ask for a PIN nobody sees.
            addedInBackground = computer;
            return;
        }
        if (computer.pairState == com.limelight.nvstream.http.PairingManager.PairState.PAIRED) {
            Toast.makeText(this, R.string.addpc_success, Toast.LENGTH_LONG).show();
            finish();
            return;
        }
        hostActions.pair(computer);
    }

    /**
     * The PC just paired opens on its games, as it does from the list of PCs. A screen a link opened on its own leaves to
     * that list, which first has to look at this device's graphics once.
     */
    private void openGames(ComputerDetails computer) {
        if (!isTaskRoot()) {
            if (HomeSettings.landsOnHome(this, computer)) {
                ShellBar.open(this, ShellBar.Destination.PCS, ShellBar.Destination.HOME);
            } else {
                startActivity(new Intent(this, AppView.class)
                        .putExtra(AppView.NAME_EXTRA, computer.displayName())
                        .putExtra(AppView.UUID_EXTRA, computer.uuid)
                        .putExtra(AppView.NEW_PAIR_EXTRA, true));
            }
        }
        finish();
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

    private void beginConnecting(Thread attempt, String title, String message) {
        runOnUiThread(() -> {
            if (addThread != attempt || isFinishing() || isDestroyed()) return;
            spinnerTitle = title;
            spinnerMessage = message;
            showConnecting();
        });
    }

    private void updateConnectingMessage(Thread attempt, String message) {
        runOnUiThread(() -> {
            if (addThread != attempt || isFinishing() || isDestroyed()) return;
            spinnerMessage = message;
            if (spinner != null) {
                spinner.setMessage(message);
            }
        });
    }

    private void endConnecting() {
        if (spinner != null) spinner.dismiss();
        spinner = null;
        spinnerTitle = null;
        spinnerMessage = null;
    }

    private void showConnecting() {
        Thread attempt = addThread;
        if (foreground && submitting && spinner == null && spinnerTitle != null && attempt != null) {
            spinner = SpinnerDialog.displayDialog(this, spinnerTitle, spinnerMessage, () -> cancelAdd(attempt));
        }
    }

    /** Back on the spinner: the attempt stops, a new thread takes the next address, and the form keeps its text. */
    private void cancelAdd(Thread attempt) {
        if (addThread != attempt) return;
        attempt.interrupt();
        kept.leave();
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
            if (addThread != attempt || isFinishing() || isDestroyed()) return;
            endConnecting();
            action.run();
        });
    }

    private void joinAddThread() {
        if (addThread != null) {
            addThread.interrupt();

            addThread = null;
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        started = true;
        if (kept.accepted != null) showAccepted();
        // The player went on to another request meanwhile: this message would read as the answer to that one.
        if (kept.failedRequest < KeptLink.lastRequest) kept.failed = null;
        if (kept.failed != null) showFailed();
    }

    @Override
    protected void onResume() {
        super.onResume();
        foreground = true;
        showConnecting();
        hostActions.deliverPendingResult();
        ComputerDetails added = addedInBackground;
        addedInBackground = null;
        // A link confirmed meanwhile goes first: this PC is on the list already, and its PIN or the end of this
        // screen would swallow the link.
        if (added != null && !(openedFromLink && LinkGate.hasConfirmed())) addedByAddress(added);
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
        started = false;

        Dialog.closeDialogs(AddComputerManually.this);
        SpinnerDialog.closeDialogs(this);
        spinner = null;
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

        kept = new ViewModelProvider(this).get(KeptLink.class);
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
        com.limelight.ui.FieldLook.apply(hostInput);
        // At the largest text size the example took two lines and ran into the field's name.
        TextView example = hostInput.findViewById(com.google.android.material.R.id.textinput_placeholder);
        example.setSingleLine();
        example.setEllipsize(android.text.TextUtils.TruncateAt.END);
        // This field also accepts pairing and invite links. Only restore the address saved below.
        hostText.setSaveEnabled(false);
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
        if (QrScanActivity.hasCamera(this)) {
            scan.setVisibility(View.VISIBLE);
            content.findViewById(R.id.scanQrHint).setVisibility(View.VISIBLE);
            scan.setOnClickListener(view -> scanQr());
        }

        // Bind to the ComputerManager service
        managerServiceBound = bindService(new Intent(AddComputerManually.this,
                    ComputerManagerService.class), serviceConnection, Service.BIND_AUTO_CREATE);

        openedFromLink = getIntent().getBooleanExtra(EXTRA_FROM_LINK, false);
        if (savedInstanceState != null) goOn(savedInstanceState);
        // Once: coming back from the camera, the address field is the way on.
        if (savedInstanceState == null && getIntent().getBooleanExtra(EXTRA_SCAN, false)
                && QrScanActivity.hasCamera(this)) {
            scanQr();
        }
    }

    /**
     * A screen opened for a link has nothing under it when the app was closed: the PC list comes next, and over it the
     * games of a PC whose invite was accepted.
     */
    @Override
    public void finish() {
        if (openedFromLink && isTaskRoot()) {
            startActivity(new Intent(this, PcView.class)
                    .putExtra(PcView.EXTRA_GAMES_UUID, kept.acceptedUuid)
                    .putExtra(PcView.EXTRA_GAMES_NAME, kept.accepted));
        }
        super.finish();
    }

    @Override
    protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        String entered = hostText.getText().toString();
        boolean address = parseEnteredAddress(entered.trim()) != null;
        if (address) state.putString("address", entered);
        // The PIN or the search on screen ends with this screen; the one in its place asks again.
        boolean open = requested != null && (submitting || addedInBackground != null || hostActions.hasPairingPanel());
        state.putString("accepted", kept.accepted);
        state.putString("acceptedUuid", kept.acceptedUuid);
        state.putString("failedTitle", kept.failedTitle);
        state.putString("failed", kept.failed);
        state.putLong("failedRequest", kept.failedRequest);
        state.putLong("lastRequest", KeptLink.lastRequest);
        state.putBoolean("adding", open && address && requested.equals(entered.trim()));
        // Only that there was a link: its PIN or secret stays out of the saved state.
        state.putBoolean("link", open && parseEnteredAddress(requested) == null);
        // A link's PIN is used up by the time its pairing begins, so the link goes on only while its PC is looked for.
        kept.text = submitting && parseEnteredAddress(requested) == null ? requested : null;
    }

    /** The link did not come along, or its pairing had begun: an empty form alone would not say so. */
    @Override
    protected void onPostCreate(Bundle state) {
        super.onPostCreate(state);
        // Not in onCreate: the field restores its own error after that.
        if (state != null && state.getBoolean("link") && !submitting && !answered) {
            hostInput.setError(getString(R.string.addpc_link_ended));
        }
    }

    /** Recreated, as when the dark theme comes on, or back after Android closed the app: what was running starts again. */
    private void goOn(Bundle state) {
        // Closed with the app, the screen on top comes back first and tells the ones under it how far things got.
        KeptLink.lastRequest = Math.max(KeptLink.lastRequest, state.getLong("lastRequest"));
        if (kept.accepted == null) {
            kept.accepted = state.getString("accepted");
            kept.acceptedUuid = state.getString("acceptedUuid");
        }
        if (kept.failed == null) {
            kept.failedTitle = state.getString("failedTitle");
            kept.failed = state.getString("failed");
            kept.failedRequest = state.getLong("failedRequest");
        }
        answered = kept.accepted != null || kept.failed != null;
        String link = kept.text;
        kept.text = null;
        // The link just confirmed brought this screen back: onResume takes it, and one request runs at a time.
        if (openedFromLink && LinkGate.hasConfirmed()) return;
        if (link != null) {
            submit(link);
        } else if (kept.failed == null && state.getBoolean("adding")) {
            submit(hostText.getText().toString());
        }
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
            hostInput.setError(getString(InviteLink.fromNewer(hostAddress) ? R.string.invite_newer : R.string.invite_not_a_link));
            return true;
        }
        boolean isLink = isInvite || PairingLink.looksLikeLink(hostAddress);
        if (isLink && !isInvite && PairingLink.parse(hostAddress) == null) {
            hostInput.setError(getString(R.string.addpc_qr_invalid));
            return true;
        }
        if (!isLink && parseEnteredAddress(hostAddress) == null) {
            hostInput.setError(getString(addressError(hostAddress)));
            hostText.requestFocus();
            return true;
        }
        if (!managerServiceBound) {
            hostInput.setError(getString(R.string.add_pc_service_unavailable));
            return true;
        }

        hostInput.setError(null);
        // A link confirmed over a failed pairing: that failure would come out again under this request's own.
        hostActions.closeError();
        if (kept.accepted != null || kept.failed != null) {
            // Another link came while the message was up: its OK must not end this request.
            kept.accepted = null;
            kept.acceptedUuid = null;
            kept.failed = null;
            Dialog.closeDialogs(this);
        }
        requested = hostAddress;
        request = KeptLink.nextRequest();
        setSubmitting(true);
        InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null) imm.hideSoftInputFromWindow(hostText.getWindowToken(), 0);
        computersToAdd.add(hostAddress);
        return true;
    }

    private void setSubmitting(boolean submitting) {
        this.submitting = submitting;
        if (!submitting) {
            // Answered, perhaps in the background: Android makes the screen again from the state it saved before that.
            kept.text = null;
            endConnecting();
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
