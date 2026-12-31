package com.limelight.computers;

import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.UsbHostState;
import com.limelight.nvstream.jni.NightjarHostsJni;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.concurrent.Executor;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Set up USB devices on the PC via {@link NightjarHostsJni#hostFlowUsbSetupRun}: POST /usb/setup, then GET it until
 * the installation is through.
 */
final class UsbSetupFlow {
    interface Ui {
        /** The PC installs its driver. */
        void settingUp();

        /** It is through: ready, or after one restart. */
        void ended(UsbHostState state);

        void timedOut();

        /** The PC refused or its installation failed: its words as sent. */
        void refused(String message);

        /** The PC could not be asked or its answer was unreadable. */
        void failed(NativeApiException error);
    }

    private final SleepFlow.Client client;
    private final Ui ui;
    private final Executor worker;
    private final Executor main;
    private final HostUpdateFlow.Sleeper sleeper;
    private final AtomicBoolean cancelled = new AtomicBoolean();

    UsbSetupFlow(SleepFlow.Client client, Ui ui, Executor worker, Executor main, HostUpdateFlow.Sleeper sleeper) {
        this.client = client;
        this.ui = ui;
        this.worker = worker;
        this.main = main;
        this.sleeper = sleeper;
    }

    void start() {
        worker.execute(this::run);
    }

    private void run() {
        NativeApiClient api;
        try {
            api = client.open();
        } catch (NativeApiException e) {
            main.execute(() -> {
                if (cancelled.get()) return;
                if (PcPowerFlow.isRefusal(e)) ui.refused(e.getMessage());
                else ui.failed(e);
            });
            return;
        }
        NightjarHostsJni.hostFlowUsbSetupRun(api::requestRaw, this::sleep, this::step);
        if (cancelled.get()) return;
        try {
            // The PC's menu says where it stands now, not half a minute later.
            api.capabilities();
        } catch (NativeApiException ignored) {
            // The next poll reads them.
        }
    }

    private boolean sleep(long ms) {
        if (cancelled.get()) return false;
        try {
            sleeper.sleep(ms);
            return !cancelled.get();
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    private void step(String stepJson) {
        final JSONObject step;
        try {
            step = new JSONObject(stepJson);
        } catch (JSONException ignored) {
            return;
        }
        main.execute(() -> deliver(step));
    }

    private void deliver(JSONObject step) {
        if (cancelled.get()) return;
        switch (step.optString("outcome")) {
            case "setting_up":
                ui.settingUp();
                break;
            case "ended":
                ui.ended(UsbHostState.of(step.optString("state")));
                break;
            case "timed_out":
                ui.timedOut();
                break;
            case "failed_on_pc":
                ui.refused(step.optString("error"));
                break;
            case "refused":
                ui.refused(step.optString("message"));
                break;
            default:
                ui.failed(SleepFlow.exceptionFromJson(step.optJSONObject("error")));
                break;
        }
    }

    /** Stops the wait: nothing more is asked or reported. */
    void cancel() {
        cancelled.set(true);
    }
}
