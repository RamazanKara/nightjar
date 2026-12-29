package com.limelight;

import android.content.ComponentName;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.ActivityNotFoundException;
import android.net.Uri;
import android.os.Bundle;
import android.os.IBinder;
import android.os.SystemClock;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;
import com.limelight.ui.NightjarActivity;
import com.limelight.binding.PlatformBinding;
import com.limelight.computers.Away;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.InternetPlay;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NetworkPathInfo;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.AddComputerManually;
import com.limelight.utils.ConnectionTestStats;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.UiHelper;
import java.io.IOException;
import org.xmlpull.v1.XmlPullParserException;

/**
 * Explicit setup and bounded authenticated reachability checks. Never configures a router or VPN. Says first whether
 * the PC can be reached from other networks already (Play over the internet) and then skips the VPN step.
 */
public class RemoteSetupActivity extends NightjarActivity {
    public static final String EXTRA_PC_UUID = "remote_setup_pc_uuid";
    private int step, generation;
    private boolean bound, foreground, running;
    private ComputerManagerService.ComputerManagerBinder manager;
    private CheckRun activeRun;
    /** Away.readinessText of the PC, 0 until it is known. */
    private int readiness;
    private int networkHint;
    /** Play over the internet reaches the PC: no VPN is needed. */
    private boolean ready;
    private static final class CheckRun {
        volatile boolean cancelled;
        volatile NvHTTP request;
        Thread worker;
        void cancel() {
            cancelled = true;
            if (worker != null) worker.interrupt();
            NvHTTP http = request;
            if (http != null) http.cancelPendingRequests();
        }
    }
    private TextView heading, description, result;
    /** The last check's words, kept across a rotation (the run itself is cancelled by onPause). */
    private String resultText = "";
    private Button previous, next, test, link, address;
    private final ServiceConnection service = new ServiceConnection() {
        @Override public void onServiceConnected(ComponentName name, IBinder binder) {
            if (!(binder instanceof ComputerManagerService.ComputerManagerBinder)) return;
            manager = (ComputerManagerService.ComputerManagerBinder) binder;
            readReadiness();
            showStep();
        }
        @Override public void onServiceDisconnected(ComponentName name) { manager = null; cancelTest(); showStep(); }
    };

    @Override protected void onCreate(Bundle state) {
        UiHelper.setLocale(this);
        super.onCreate(state);
        step = state == null ? 0 : Math.max(0, Math.min(2, state.getInt("step")));
        FrameLayout content = com.limelight.preferences.SubPage.inFrame(this, R.string.remote_setup_title, this::finish);
        View guide = getLayoutInflater().inflate(R.layout.remote_setup, content, false);
        content.addView(guide);
        heading = guide.findViewById(R.id.remote_heading);
        description = guide.findViewById(R.id.remote_description);
        result = guide.findViewById(R.id.remote_result);
        previous = guide.findViewById(R.id.remote_previous);
        next = guide.findViewById(R.id.remote_next);
        test = guide.findViewById(R.id.remote_test);
        link = guide.findViewById(R.id.remote_link);
        address = guide.findViewById(R.id.remote_address);
        previous.setOnClickListener(v -> { cancelTest(); step = skipsVpn() ? 0 : Math.max(0, step - 1); showStep(); });
        next.setOnClickListener(v -> { cancelTest(); step = skipsVpn() ? 2 : Math.min(2, step + 1); showStep(); });
        link.setOnClickListener(v -> openGuide());
        address.setOnClickListener(v -> startActivity(new Intent(this, AddComputerManually.class)));
        test.setOnClickListener(v -> { if (running) { cancelTest(); showResult(R.string.remote_cancelled); } else startTest(); });
        // The result starts empty: until a check writes to it, a remote must not land on it.
        showResult("");
        if (state != null && state.containsKey("result")) {
            showResult(state.getString("result", ""));
        }
        bound = bindService(new Intent(this, ComputerManagerService.class), service, BIND_AUTO_CREATE);
        showStep();
        UiHelper.notifyNewRootView(this);
        // A remote or keyboard starts on the step's action (Next), not on the toolbar or an empty line.
        guide.post(() -> {
            if (isFinishing() || isDestroyed() || !com.limelight.ui.SubPageFocus.directional(this, guide)) return;
            View current = focus();
            if (current != null && current != result && within(guide, current)) return;
            // A TV window can still be in touch mode at the start: leave it, as the other sub-pages do.
            View action = primaryAction();
            if (!action.requestFocus()) action.requestFocusFromTouch();
        });
    }

    private void showResult(int text) {
        showResult(getString(text));
    }

    /**
     * Shows a check's outcome. The text stays selectable so its measurements can be copied, and takes focus only while
     * it has something to read.
     */
    private void showResult(CharSequence text) {
        resultText = text.toString();
        result.setText(text);
        boolean readable = text.length() > 0;
        result.setFocusable(readable);
        result.setFocusableInTouchMode(readable);
    }

    /** The action this step leads with: Next, then on the last step the check (or the address while it can't run). */
    private View primaryAction() {
        if (step < 2) return next;
        return test.isEnabled() ? test : address;
    }

    /** The PC needs no VPN and the VPN step is not on the screen: the guide is the first step and the test. */
    private boolean skipsVpn() {
        return ready && step != 1;
    }

    /** Asks what is known of the PC, off the main thread: again on every return, as from Nightjar's settings. */
    private void readReadiness() {
        final ComputerManagerService.ComputerManagerBinder binder = manager;
        final String uuid = getIntent().getStringExtra(EXTRA_PC_UUID);
        if (binder == null || uuid == null || uuid.isEmpty()) return;
        new Thread(() -> {
            ComputerDetails pc = binder.getComputer(uuid);
            int text = Away.readinessText(this, pc);
            boolean reached = Away.isReady(this, pc);
            String hint = pc == null ? null : pc.privateNetworkHint;
            int network = "pending".equals(hint) ? R.string.private_networks_pending
                    : "shared".equals(hint) ? R.string.private_networks_shared : 0;
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed() || (readiness == text && ready == reached
                        && networkHint == network)) return;
                networkHint = network;
                readiness = text;
                ready = reached;
                showStep();
            });
        }, "Remote setup readiness").start();
    }

    /** The focused view, read from the view tree: the window reports it later, after the focus change is posted. */
    private View focus() {
        return getWindow().getDecorView().findFocus();
    }

    private static boolean within(View ancestor, View view) {
        for (View v = view; v != null; v = v.getParent() instanceof View ? (View) v.getParent() : null) {
            if (v == ancestor) return true;
        }
        return false;
    }

    private void showStep() {
        if (heading == null) return;
        View focused = focus();
        boolean brief = skipsVpn();
        heading.setText(getString(R.string.remote_step, brief && step == 2 ? 2 : step + 1, brief ? 2 : 3));
        String words = getString(new int[]{R.string.remote_prepare, R.string.remote_vpn,
                brief ? R.string.remote_verify_ready : R.string.remote_verify}[step]);
        // What is left to do for this PC comes before what holds for every PC.
        if (step == 0 && networkHint != 0) words = getString(networkHint) + "\n\n" + words;
        description.setText(step == 0 && readiness != 0 ? getString(readiness) + "\n\n" + words : words);
        previous.setEnabled(step > 0 && !running);
        next.setVisibility(step == 2 ? View.GONE : View.VISIBLE);
        next.setEnabled(!running);
        link.setVisibility(step == 1 ? View.VISIBLE : View.GONE);
        address.setVisibility(step == 2 ? View.VISIBLE : View.GONE);
        test.setVisibility(step == 2 ? View.VISIBLE : View.GONE);
        test.setEnabled(manager != null);
        test.setText(running ? android.R.string.cancel : R.string.remote_test);
        // Next hides on the last step and Previous disables on the first: focus moves on to the step's action
        // instead of being dropped.
        if (focused != null && (!focused.isShown() || !focused.isEnabled())) primaryAction().requestFocus();
    }

    private void openGuide() {
        try { startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse("https://tailscale.com/download"))); }
        catch (ActivityNotFoundException | SecurityException e) { Toast.makeText(this, R.string.host_administration_no_browser, Toast.LENGTH_LONG).show(); }
    }

    private void startTest() {
        final ComputerManagerService.ComputerManagerBinder boundManager = manager;
        if (boundManager == null || !foreground || running) return;
        final String uuid = getIntent().getStringExtra(EXTRA_PC_UUID);
        if (uuid == null || uuid.isEmpty()) {
            showResult(R.string.remote_pair_first);
            return;
        }
        running = true;
        final int current = ++generation;
        final CheckRun run = new CheckRun();
        activeRun = run;
        showResult(R.string.remote_running);
        showStep();
        run.worker = new Thread(() -> {
            int message = R.string.remote_failed;
            ConnectionTestStats stats = new ConnectionTestStats();
            NetworkPathInfo.Kind route = NetworkPathInfo.Kind.UNKNOWN;
            String internet = null;
            try {
                ComputerDetails saved = boundManager.getComputer(uuid);
                if (run.cancelled || Thread.currentThread().isInterrupted()) return;
                if (saved == null || saved.serverCert == null || saved.httpsPort <= 0) {
                    runOnUiThread(() -> {
                        if (run.cancelled || !foreground || current != generation || isFinishing() || isDestroyed()) return;
                        activeRun = null;
                        running = false;
                        showResult(R.string.remote_pair_first);
                        showStep();
                    });
                    return;
                }
                ComputerDetails computer = new ComputerDetails(saved);
                String uniqueId = boundManager.getUniqueId();
                if (run.cancelled || Thread.currentThread().isInterrupted()) return;
                ComputerDetails reached = reach(boundManager, computer.uuid, run);
                if (run.cancelled || Thread.currentThread().isInterrupted()) return;
                if (reached != null) {
                    // The one advice left out leads to this guide.
                    if (reached.awayAdvice != Away.SET_UP_AT_HOME) message = Away.adviceText(reached, message);
                    if (reached.state == ComputerDetails.State.ONLINE) computer = reached;
                }
                // Without an answer the saved manual VPN/public address over an old LAN discovery address.
                ComputerDetails.AddressTuple endpoint = computer == reached && computer.activeAddress != null
                        ? Away.checkedAddress(this, computer) : computer.manualAddress != null ? computer.manualAddress :
                        ServerHelper.getCurrentAddressFromComputer(computer);
                internet = computer == reached && endpoint.equals(reached.activeAddress)
                        ? InternetPlay.pathLabel(this, reached.internetPath) : null;
                NvHTTP http = new NvHTTP(endpoint, computer.httpsPort, uniqueId, computer.serverCert,
                        PlatformBinding.getCryptoProvider(getApplicationContext()));
                run.request = http;
                if (run.cancelled || Thread.currentThread().isInterrupted()) { http.cancelPendingRequests(); return; }
                ComputerDetails verified = null;
                for (int n = 0; n < 5; n++) {
                    if (run.cancelled) return;
                    long at = SystemClock.elapsedRealtimeNanos();
                    try {
                        ComputerDetails candidate = http.probePairedComputer();
                        int problem = verificationProblem(computer, candidate);
                        if (problem != 0) {
                            message = problem;
                            verified = null;
                            stats.add(Double.NaN);
                            break;
                        }
                        verified = candidate;
                        stats.add((SystemClock.elapsedRealtimeNanos() - at) / 1_000_000.0);
                    } catch (IOException | XmlPullParserException e) { stats.add(Double.NaN); }
                    Thread.sleep(150);
                }
                if (verified != null) {
                    message = R.string.remote_verified;
                    if (verified.caps.has(HostCapabilities.Feature.NETWORK_PATH)) {
                        try { route = http.getNetworkPath().kind; } catch (IOException ignored) { /* Keep route explicitly unknown. */ }
                    }
                }
            } catch (InterruptedException e) { Thread.currentThread().interrupt(); return; }
            catch (IOException | RuntimeException e) { /* Actionable local text, no raw addresses/errors. */ }
            finally { NvHTTP http = run.request; if (http != null) http.cancelPendingRequests(); }
            final int outcome = message;
            final NetworkPathInfo.Kind path = route;
            final String internetPath = internet;
            runOnUiThread(() -> {
                if (run.cancelled || !foreground || current != generation || isFinishing() || isDestroyed()) return;
                activeRun = null;
                running = false;
                int routeText = path == NetworkPathInfo.Kind.DIRECT ? R.string.remote_direct : path == NetworkPathInfo.Kind.RELAY ?
                        R.string.remote_relay : path == NetworkPathInfo.Kind.PEER_RELAY ? R.string.remote_peer_relay : R.string.remote_unknown;
                String summary = getString(outcome);
                // The route the PC reports is Tailscale's: over the internet without it, the path in use is named.
                String over = internetPath != null ? getString(R.string.internet_path_label, internetPath) : getString(routeText);
                if (outcome == R.string.remote_verified) summary += "\n\n" + over + "\n\n" +
                        getString(R.string.remote_measurements, stats.latencyMs(), stats.lossPercent());
                showResult(summary);
                showStep();
            });
        }, "Remote setup verification");
        run.worker.start();
    }

    /** Polls of a PC that does not answer: it reads as offline after a few, and the next tries the internet path. */
    private static final int REACH_POLLS = 6;

    /**
     * Looks for the PC from the network this device is on now, as the PC list does: the address it had at home may be
     * the last one known. Blocks for as long as a path over the internet may take. Null without an answer to go by.
     */
    private static ComputerDetails reach(ComputerManagerService.ComputerManagerBinder binder, String uuid, CheckRun run) {
        binder.invalidateStateForComputer(uuid);
        ComputerDetails last = null;
        for (int n = 0; n < REACH_POLLS && !run.cancelled; n++) {
            boolean wasOffline = last != null && last.state == ComputerDetails.State.OFFLINE;
            last = binder.pollComputerNow(uuid);
            if (last == null || last.state == ComputerDetails.State.ONLINE || wasOffline) break;
        }
        return last;
    }

    static int verificationProblem(ComputerDetails expected, ComputerDetails candidate) {
        String serverId = expected.serverId();
        if (serverId == null || serverId.isEmpty() || !serverId.equals(candidate.uuid)) return R.string.remote_failed;
        if (candidate.pairState != PairingManager.PairState.PAIRED) return R.string.remote_pair_revoked;
        if (!candidate.hasPermission(ComputerDetails.PERMISSION_VIEW | ComputerDetails.PERMISSION_LAUNCH)) {
            return R.string.remote_permission_denied;
        }
        return 0;
    }

    private void cancelTest() {
        generation++;
        if (activeRun != null) activeRun.cancel();
        activeRun = null;
        if (running && result != null) showResult(R.string.remote_cancelled);
        running = false;
        showStep();
    }
    @Override protected void onResume() { super.onResume(); foreground = true; readReadiness(); }
    @Override protected void onPause() { foreground = false; cancelTest(); super.onPause(); }
    @Override protected void onSaveInstanceState(Bundle state) {
        state.putInt("step", step);
        state.putString("result", resultText);
        super.onSaveInstanceState(state);
    }
    @Override protected void onDestroy() { cancelTest(); if (bound) { bound = false; unbindService(service); } super.onDestroy(); }
}
