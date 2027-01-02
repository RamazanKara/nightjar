/**
 * Watches USB attach/detach on launcher pages and during streams for a wired DualSense or Switch
 * Pro plugged in for the first time while its direct driver switch is off. Mirrors the timing and
 * unplug behavior of the USB wheel/flight-stick question, uses Nightjar's existing dialog card
 * (remote, controller, touch, and foldable-safe), and preserves open state across rotation.
 * Main thread only.
 */
package com.limelight.ui;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.widget.Button;

import androidx.annotation.Nullable;
import androidx.annotation.VisibleForTesting;
import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.binding.input.driver.UsbControllerPrompts;
import com.limelight.binding.input.driver.UsbControllerPrompts.Kind;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.binding.usb.UsbTable;

import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.function.BiConsumer;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

public final class UsbControllerPromptHost {
    private static final long AGAIN_MS = 1000;
    private static final String STATE_DEVICE_NAME = "usb_ctrl_prompt_device";
    private static final String STATE_KIND = "usb_ctrl_prompt_kind";

    private final Activity activity;
    private final boolean overStream;
    private final BooleanSupplier readyToShow;
    private final Consumer<Kind> onTurnedOn;
    @Nullable
    private final BiConsumer<AlertDialog, Runnable> streamPresenter;
    @Nullable
    private final Runnable onClosed;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable look = this::look;
    private final Map<String, Long> seen = new HashMap<>();
    private final Set<String> dismissedForPlug = new HashSet<>();

    private boolean listening;
    private boolean resumed;
    private AlertDialog dialog;
    private String openDeviceName;
    private Kind openKind;
    private boolean quietDismiss;
    private boolean userAnswered;
    private String restoreDeviceName;
    private Kind restoreKind;
    private long acceptsFromMs;

    private final BroadcastReceiver receiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
            if (device == null) return;
            String action = intent.getAction();
            if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(action)) {
                seen.put(device.getDeviceName(), SystemClock.uptimeMillis());
                dismissedForPlug.remove(device.getDeviceName());
                scheduleLook(UsbTable.SETTLED_MS);
            } else if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(action)) {
                String name = device.getDeviceName();
                seen.remove(name);
                dismissedForPlug.remove(name);
                if (name != null && name.equals(openDeviceName)) {
                    dismissQuietly();
                    scheduleLook(AGAIN_MS);
                }
            }
        }
    };

    public UsbControllerPromptHost(Activity activity, boolean overStream,
                                   BooleanSupplier readyToShow, @Nullable Consumer<Kind> onTurnedOn) {
        this(activity, overStream, readyToShow, onTurnedOn, null, null);
    }

    public UsbControllerPromptHost(Activity activity, boolean overStream,
                                   BooleanSupplier readyToShow, @Nullable Consumer<Kind> onTurnedOn,
                                   @Nullable BiConsumer<AlertDialog, Runnable> streamPresenter,
                                   @Nullable Runnable onClosed) {
        this.activity = activity;
        this.overStream = overStream;
        this.readyToShow = readyToShow;
        this.onTurnedOn = onTurnedOn;
        this.streamPresenter = streamPresenter;
        this.onClosed = onClosed;
    }

    public void restore(@Nullable Bundle savedInstanceState) {
        if (savedInstanceState == null) return;
        restoreDeviceName = savedInstanceState.getString(STATE_DEVICE_NAME);
        String kindName = savedInstanceState.getString(STATE_KIND);
        if (kindName != null) {
            try {
                restoreKind = Kind.valueOf(kindName);
            } catch (IllegalArgumentException ignored) {
                restoreKind = null;
            }
        }
    }

    public void save(Bundle outState) {
        if (dialog != null && dialog.isShowing() && openDeviceName != null && openKind != null) {
            outState.putString(STATE_DEVICE_NAME, openDeviceName);
            outState.putString(STATE_KIND, openKind.name());
        } else if (restoreDeviceName != null && restoreKind != null) {
            outState.putString(STATE_DEVICE_NAME, restoreDeviceName);
            outState.putString(STATE_KIND, restoreKind.name());
        }
    }

    public void resume() {
        resumed = true;
        if (!listening && hasUsbHost()) {
            IntentFilter filter = new IntentFilter(UsbManager.ACTION_USB_DEVICE_ATTACHED);
            filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
            ContextCompat.registerReceiver(activity, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED);
            listening = true;
        }
        look();
    }

    public void pause() {
        resumed = false;
        handler.removeCallbacks(look);
    }

    public void destroy() {
        pause();
        if (listening) {
            try {
                activity.unregisterReceiver(receiver);
            } catch (IllegalArgumentException ignored) {
            }
            listening = false;
        }
        dismissQuietly();
    }

    public boolean isShowing() {
        return dialog != null && dialog.isShowing();
    }

    @VisibleForTesting
    public AlertDialog dialog() {
        return dialog;
    }

    @VisibleForTesting
    public Kind openKind() {
        return openKind;
    }

    private boolean hasUsbHost() {
        return activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_USB_HOST);
    }

    private UsbManager usbManager() {
        return (UsbManager) activity.getSystemService(Context.USB_SERVICE);
    }

    private void scheduleLook(long delayMs) {
        handler.removeCallbacks(look);
        if (resumed && !activity.isFinishing() && !activity.isDestroyed()) {
            handler.postDelayed(look, Math.max(0L, delayMs));
        }
    }

    public void look() {
        handler.removeCallbacks(look);
        if (!resumed || activity.isFinishing() || activity.isDestroyed() || !hasUsbHost()) {
            return;
        }
        UsbManager manager = usbManager();
        if (manager == null) {
            return;
        }
        if (dialog != null && dialog.isShowing()) {
            if (openDeviceName != null && !isAttached(manager, openDeviceName)) {
                dismissQuietly();
            }
            return;
        }
        if (restoreDeviceName != null && restoreKind != null) {
            String targetName = restoreDeviceName;
            Kind targetKind = restoreKind;
            restoreDeviceName = null;
            restoreKind = null;
            UsbDevice restored = findAttached(manager, targetName);
            if (restored != null && UsbControllerPrompts.shouldAsk(activity, restored)
                    && UsbControllerPrompts.kindOf(restored) == targetKind) {
                if (!readyToShow.getAsBoolean()) {
                    restoreDeviceName = targetName;
                    restoreKind = targetKind;
                    scheduleLook(AGAIN_MS);
                    return;
                }
                openDialog(restored, targetKind);
                return;
            }
        }
        long now = SystemClock.uptimeMillis();
        UsbDevice candidate = null;
        Kind candidateKind = null;
        for (UsbDevice device : UsbForwarding.plugged(manager)) {
            String name = device.getDeviceName();
            if (name == null || dismissedForPlug.contains(name)) continue;
            Kind kind = UsbControllerPrompts.kindOf(device);
            if (kind == null || !UsbControllerPrompts.shouldAsk(activity, device)) continue;
            seen.putIfAbsent(name, now);
            candidate = device;
            candidateKind = kind;
            break;
        }
        if (candidate == null) {
            return;
        }
        long there = now - seen.getOrDefault(candidate.getDeviceName(), now);
        if (there < UsbTable.SETTLED_MS) {
            scheduleLook(UsbTable.SETTLED_MS - there);
            return;
        }
        if (!readyToShow.getAsBoolean()) {
            scheduleLook(AGAIN_MS);
            return;
        }
        openDialog(candidate, candidateKind);
    }

    private void openDialog(UsbDevice device, Kind kind) {
        if (activity.isFinishing() || activity.isDestroyed()) return;
        openDeviceName = device.getDeviceName();
        openKind = kind;
        quietDismiss = false;
        userAnswered = false;
        acceptsFromMs = overStream ? SystemClock.uptimeMillis() + UsbTable.CARD_STILL_MS : 0L;
        NavigationDialogBuilder builder = new NavigationDialogBuilder(activity);
        if (overStream) {
            builder.startOnCancel();
        }
        dialog = builder
                .setTitle(kind.titleRes)
                .setMessage(kind.bodyRes)
                .setPositiveButton(R.string.usb_prompt_turn_on, null)
                .setNegativeButton(R.string.usb_prompt_not_now, null)
                .create();
        dialog.setCanceledOnTouchOutside(false);
        Button positive = dialog.getButton(DialogInterface.BUTTON_POSITIVE);
        Button negative = dialog.getButton(DialogInterface.BUTTON_NEGATIVE);
        if (positive != null) {
            positive.setOnClickListener(v -> {
                if (SystemClock.uptimeMillis() < acceptsFromMs) return;
                userAnswered = true;
                Kind chosen = openKind;
                UsbControllerPrompts.turnOn(activity, chosen);
                dismissAndClear();
                if (onTurnedOn != null) {
                    onTurnedOn.accept(chosen);
                }
                scheduleLook(AGAIN_MS);
            });
        }
        if (negative != null) {
            negative.setOnClickListener(v -> {
                if (SystemClock.uptimeMillis() < acceptsFromMs) return;
                userAnswered = true;
                UsbControllerPrompts.notNow(activity, openKind);
                dismissAndClear();
                scheduleLook(AGAIN_MS);
            });
        }
        Runnable onDismiss = () -> {
            String closedName = openDeviceName;
            dialog = null;
            openDeviceName = null;
            openKind = null;
            if (!quietDismiss && !userAnswered && closedName != null) {
                dismissedForPlug.add(closedName);
            }
            if (onClosed != null) {
                handler.post(onClosed);
            }
        };
        if (streamPresenter != null) {
            streamPresenter.accept(dialog, onDismiss);
        } else {
            dialog.setOnDismissListener(d -> onDismiss.run());
            if (overStream && StreamGlass.overStream(activity)) {
                ActionSheet.keepSystemBarsHidden(dialog, activity);
                StreamGlass.show(dialog);
            } else {
                dialog.show();
            }
        }
    }

    private void dismissAndClear() {
        AlertDialog open = dialog;
        if (open != null && open.isShowing()) {
            open.dismiss();
        }
        dialog = null;
        openDeviceName = null;
        openKind = null;
    }

    /** Dismisses without marking answered or dismissed-for-plug (unplug or rotation). */
    public void dismissQuietly() {
        quietDismiss = true;
        dismissAndClear();
    }

    private static boolean isAttached(UsbManager manager, String deviceName) {
        return findAttached(manager, deviceName) != null;
    }

    @Nullable
    private static UsbDevice findAttached(UsbManager manager, String deviceName) {
        if (deviceName == null) return null;
        for (UsbDevice device : UsbForwarding.plugged(manager)) {
            if (deviceName.equals(device.getDeviceName())) {
                return device;
            }
        }
        return null;
    }
}
