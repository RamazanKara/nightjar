package com.limelight.computers;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.VisibleForTesting;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.content.ContextCompat;
import androidx.lifecycle.DefaultLifecycleObserver;
import androidx.lifecycle.LifecycleOwner;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.binding.usb.UsbTable;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.ui.UsbQuestionCard.Stage;
import com.limelight.ui.UsbQuestionSheet;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.Executor;

/**
 * The question about a wheel, pedals, a stick or a drawing tablet that is plugged in while a page of the launcher is in front, and
 * everything after "Use on PC": the PC's one step, then Android's permission. The page "USB devices" starts at the second part,
 * since there the press is the yes. One per page, whose life cycle it follows; main thread.
 */
public final class UsbQuestions implements DefaultLifecycleObserver {
    public interface Page {
        ComputerManagerService.ComputerManagerBinder binder();

        /** The PC the page is about, or the one it names; null for none. */
        String pc();
    }

    // Neither the input drivers' action nor the stream's: their receivers would open the device.
    private static final String ACTION_PERMISSION = "com.limelight.USB_QUESTION_PERMISSION";
    /** Something else is in front of the page. */
    private static final long AGAIN_MS = 1000;

    /** By usbfs path and model, which one plug-in keeps: since when it has been there, and what was asked about already. */
    private static final Map<String, Long> seen = new HashMap<>();
    private static final Set<String> asked = new HashSet<>();

    private final Activity activity;
    private final Page page;
    /** Asks by itself; the page "USB devices" does not. */
    private final boolean asks;
    private final Runnable changed, closed;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable look = this::look;
    private final KnownCapabilities.Listener told = uuid -> main.post(this::heardFromPc);
    private Executor worker = task -> new Thread(task, "USB question").start();
    private boolean resumed, listening;

    private UsbQuestionSheet sheet;
    private UsbTable.Row row;
    private ComputerDetails pc;
    private UsbSetupFlow setUp;
    /** Android's dialog about {@link #row} is up. */
    private boolean permission;
    /** The yes is "Bring it along by itself", which needs nothing of the PC. */
    private boolean always;

    private final BroadcastReceiver plugs = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) {
            UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
            if (device == null) return;
            if (ACTION_PERMISSION.equals(intent.getAction())) {
                if (permission && row != null && row.device.getDeviceName().equals(device.getDeviceName())) {
                    permission = false;
                    allowed(intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false));
                }
                return;
            }
            if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(intent.getAction())) {
                seen.remove(plug(device));
                asked.remove(plug(device));
                // Nothing is left to answer.
                if (row != null && row.device.getDeviceName().equals(device.getDeviceName())) drop();
            }
            changed.run();
            look();
        }
    };

    /** Asks on {@code activity} about what is plugged in while it is in front; {@code closed} runs whenever a question has gone. */
    public static UsbQuestions on(AppCompatActivity activity, Page page, Runnable closed) {
        return new UsbQuestions(activity, true, page, () -> { }, closed);
    }

    /** For the page "USB devices": {@code changed} hears that something was plugged in or out, or was answered. */
    public static UsbQuestions under(AppCompatActivity activity, Page page, Runnable changed) {
        return new UsbQuestions(activity, false, page, changed, () -> { });
    }

    private UsbQuestions(AppCompatActivity activity, boolean asks, Page page, Runnable changed, Runnable closed) {
        this.activity = activity;
        this.asks = asks;
        this.page = page;
        this.changed = changed;
        this.closed = closed;
        activity.getLifecycle().addObserver(this);
    }

    private static String plug(UsbDevice device) {
        return device.getDeviceName() + "|" + device.getVendorId() + ":" + device.getProductId();
    }

    private UsbAnswers answers(ComputerDetails pc) {
        return UsbAnswers.before(activity, pc.uuid);
    }

    private UsbManager manager() {
        return (UsbManager) activity.getSystemService(Context.USB_SERVICE);
    }

    public static boolean hasUsb(Context context) {
        return context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_USB_HOST);
    }

    @Override
    public void onResume(@NonNull LifecycleOwner owner) {
        resumed = true;
        if (!listening && hasUsb(activity)) {
            listening = true;
            // Android's dialog pauses the page, so this hears on until the page is gone.
            IntentFilter filter = new IntentFilter(UsbManager.ACTION_USB_DEVICE_ATTACHED);
            filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
            filter.addAction(ACTION_PERMISSION);
            ContextCompat.registerReceiver(activity, plugs, filter, ContextCompat.RECEIVER_NOT_EXPORTED);
            KnownCapabilities.observe(told);
        }
        look();
    }

    @Override
    public void onPause(@NonNull LifecycleOwner owner) {
        resumed = false;
        main.removeCallbacks(look);
    }

    @Override
    public void onDestroy(@NonNull LifecycleOwner owner) {
        main.removeCallbacksAndMessages(null);
        if (listening) {
            activity.unregisterReceiver(plugs);
            KnownCapabilities.removeObserver(told);
        }
        listening = false;
        // A page that is made anew asks again what was still open.
        if (sheet != null && sheet.stage() == Stage.ASK) asked.remove(plug(row.device));
        drop();
    }

    /** Whether the question is up; the page stays as it is meanwhile. */
    public boolean isOpen() {
        return sheet != null;
    }

    private void heardFromPc() {
        if (activity.isDestroyed()) return;
        changed.run();
        look();
    }

    // Who is asked about

    private void look() {
        main.removeCallbacks(look);
        if (!asks || !resumed || sheet != null || permission || activity.isFinishing() || !UsbAnswers.asks(activity)) return;
        List<UsbDevice> open = new ArrayList<>();
        long now = SystemClock.uptimeMillis();
        for (UsbDevice device : UsbForwarding.plugged(manager())) {
            seen.putIfAbsent(plug(device), now);
            if (!asked.contains(plug(device))) open.add(device);
        }
        if (open.isEmpty()) return;
        ComputerDetails taker = taker();
        if (taker == null) return;
        UsbHostState state = UsbHostState.known(taker.uuid);
        for (UsbTable.Row due : UsbTable.rows(open, answers(taker), device -> UsbTable.Stand.HERE, true, state.id(), false)) {
            if (!due.asks) continue;
            long there = now - seen.get(plug(due.device));
            if (there < UsbTable.SETTLED_MS) main.postDelayed(look, UsbTable.SETTLED_MS - there);
            else if (!activity.hasWindowFocus()) main.postDelayed(look, AGAIN_MS);
            else ask(due, taker);
            return;
        }
    }

    /** The PC the question is about: the page's, or else the first one that takes USB devices. Null for none. */
    private ComputerDetails taker() {
        ComputerManagerService.ComputerManagerBinder binder = page.binder();
        if (binder == null) return null;
        List<String> known = new ArrayList<>();
        if (page.pc() != null) known.add(page.pc());
        known.addAll(KnownCapabilities.hosts());
        for (String uuid : known) {
            UsbHostState state = UsbHostState.known(uuid);
            if (state == null || !state.takes()) continue;
            ComputerDetails details = binder.getComputer(uuid);
            if (details != null && details.state == ComputerDetails.State.ONLINE
                    && details.pairState == PairingManager.PairState.PAIRED) return details;
        }
        return null;
    }

    private void ask(UsbTable.Row row, ComputerDetails pc) {
        asked.add(plug(row.device));
        this.row = row;
        this.pc = pc;
        open(Stage.ASK);
    }

    private void open(Stage stage) {
        // Where nothing comes along by itself the question is about the next stream alone.
        String once = answers(pc).automatic() ? null : activity.getString(R.string.usb_will_come_once, row.name);
        UsbQuestionSheet opened = new UsbQuestionSheet(activity, row.name, pc.displayName(), stage, once, this::answer);
        sheet = opened;
        opened.setOnClosed(() -> {
            if (sheet == opened) end();
        });
        opened.open();
    }

    private void show(Stage stage, String why) {
        if (sheet == null) open(stage);
        sheet.show(stage, why);
    }

    // The answers

    private void answer(boolean yes) {
        if (row == null) return;
        if (!yes) {
            answers(pc).answer(row.key, row.remembers, false);
            drop();
            changed.run();
        } else if (sheet.stage() == Stage.SET_UP) {
            startSetUp();
        } else if (sheet.stage() == Stage.ASK) {
            step(UsbHostState.known(pc.uuid));
        } else {
            // Try again: the PC may have been restarted or set up meanwhile.
            if (always) permit();
            else readAgain();
        }
    }

    /**
     * "Use on PC" in the list: the press is the yes. The card opens only when the PC needs a step first, or Android refuses.
     */
    public void use(UsbTable.Row row, ComputerDetails pc) {
        if (sheet != null || permission) return;
        this.row = row;
        this.pc = pc;
        step(UsbHostState.known(pc.uuid));
    }

    /** "Bring it along by itself", switched on: it counts once Android lets the app have the device. */
    public void bringAlong(UsbTable.Row row, ComputerDetails pc) {
        if (sheet != null || permission) return;
        if (manager().hasPermission(row.device)) {
            answers(pc).bringAlong(row.key, row.remembers, true);
            return;
        }
        this.row = row;
        this.pc = pc;
        always = true;
        permit();
    }

    /** What the device still needs before it can come along, in this order: the PC's step, then this one's. */
    private void step(UsbHostState state) {
        if (state == UsbHostState.NEEDS_SETUP) {
            show(Stage.SET_UP, null);
        } else if (state == UsbHostState.SETTING_UP) {
            startSetUp();
        } else if (state == UsbHostState.NEEDS_RESTART) {
            show(Stage.RESTART, null);
        } else if (state == UsbHostState.NEEDS_ADMINISTRATOR) {
            show(Stage.ADMINISTRATOR, null);
        } else if (state == UsbHostState.OFF || state == UsbHostState.NOT_ALLOWED) {
            show(Stage.FAILED, activity.getString(state.missing));
        } else {
            permit();
        }
    }

    private void permit() {
        if (manager().hasPermission(row.device)) {
            done();
        } else {
            if (sheet != null) sheet.show(Stage.WORKING, null);
            permission = true;
            if (!UsbForwarding.requestPermission(activity, manager(), row.device, ACTION_PERMISSION)) {
                permission = false;
                show(Stage.FAILED, activity.getString(R.string.error_usb_prohibited));
            }
        }
    }

    private void allowed(boolean granted) {
        if (granted) done();
        else show(Stage.FAILED, activity.getString(R.string.usb_android_refused));
    }

    /** Nothing is missing any more: from here on the yes counts. */
    private void done() {
        UsbAnswers answers = answers(pc);
        if (always) answers.bringAlong(row.key, row.remembers, true);
        else answers.answer(row.key, row.remembers, true);
        String text = activity.getString(answers.along(row.key) ? R.string.usb_will_come : R.string.usb_will_come_once, row.name);
        drop();
        Toast.makeText(activity, text, Toast.LENGTH_LONG).show();
        changed.run();
    }

    // The PC's step

    private void startSetUp() {
        ComputerManagerService.ComputerManagerBinder binder = page.binder();
        if (binder == null) {
            show(Stage.FAILED, activity.getString(R.string.error_manager_not_running));
            return;
        }
        show(Stage.SETTING_UP, null);
        setUp = new UsbSetupFlow(HostActions.nativeClient(activity.getApplicationContext(), pc, binder), new UsbSetupFlow.Ui() {
            @Override public void settingUp() { }

            @Override public void ended(UsbHostState state) {
                setUp = null;
                // What the PC says about itself in general follows a moment later.
                step(state == UsbHostState.NEEDS_SETUP || state == UsbHostState.SETTING_UP ? UsbHostState.READY : state);
            }

            @Override public void timedOut() {
                failed(activity.getString(R.string.usb_setup_timeout));
            }

            @Override public void refused(String message) {
                failed(message);
            }

            @Override public void failed(NativeApiException error) {
                failed(HostFlowRoutes.sleepFailedText(activity, error));
            }

            private void failed(String why) {
                setUp = null;
                show(Stage.FAILED, why);
            }
        }, worker, main::post, Thread::sleep);
        setUp.start();
    }

    private void readAgain() {
        ComputerManagerService.ComputerManagerBinder binder = page.binder();
        if (binder == null) return;
        SleepFlow.Client client = HostActions.nativeClient(activity.getApplicationContext(), pc, binder);
        UsbTable.Row about = row;
        worker.execute(() -> {
            try {
                client.open().capabilities();
            } catch (NativeApiException e) {
                LimeLog.warning("USB: the PC was not asked again: " + e.getMessage());
            }
            main.post(() -> {
                if (sheet != null && row == about) step(UsbHostState.known(pc.uuid));
            });
        });
    }

    // The end

    private void drop() {
        UsbQuestionSheet open = sheet;
        end();
        if (open != null) open.dismiss();
    }

    private void end() {
        boolean was = sheet != null;
        sheet = null;
        row = null;
        pc = null;
        permission = always = false;
        if (setUp != null) setUp.cancel();
        setUp = null;
        if (!was) return;
        closed.run();
        // The next one, if two were plugged in.
        main.postDelayed(look, AGAIN_MS);
    }

    /** For tests: the PC is asked in place. */
    @VisibleForTesting
    void useWorker(Executor worker) {
        this.worker = worker;
    }

    @VisibleForTesting
    UsbQuestionSheet sheet() {
        return sheet;
    }

    @VisibleForTesting
    static void forget() {
        seen.clear();
        asked.clear();
    }
}
