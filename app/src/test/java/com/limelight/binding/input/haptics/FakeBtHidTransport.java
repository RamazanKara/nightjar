/**
 * Deterministic fake {@link BluetoothHidRumbleCompanion.HidHostTransport} for JVM unit tests
 * covering late proxy binds, late device discovery, pacing, failures, disconnects and clean stops.
 */
package com.limelight.binding.input.haptics;

import android.bluetooth.BluetoothDevice;
import android.content.Context;

import com.limelight.binding.input.ControllerHandler;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.function.BooleanSupplier;

public final class FakeBtHidTransport implements BluetoothHidRumbleCompanion.HidHostTransport {
    private final List<String> sentHex = new ArrayList<>();
    private final List<Long> sentAtNs = new ArrayList<>();
    private final List<BluetoothDevice> devices = new ArrayList<>();
    private Listener listener;
    private boolean connected;
    private boolean closed;
    private boolean held;
    private boolean sending;
    public volatile boolean refuseSends;
    public volatile boolean failOnOpen;

    public FakeBtHidTransport(boolean initiallyConnected, BluetoothDevice... initialDevices) {
        this.connected = initiallyConnected;
        this.devices.addAll(Arrays.asList(initialDevices));
    }

    public static BluetoothHidRumbleCompanion createCompanion(
            Context context,
            ControllerHandler handler,
            FakeBtHidTransport transport) {
        return new BluetoothHidRumbleCompanion(context, handler, transport, false, 20L);
    }

    public static BluetoothHidRumbleCompanion createCompanion(
            Context context,
            ControllerHandler handler,
            FakeBtHidTransport transport,
            long connectTimeoutMs) {
        return new BluetoothHidRumbleCompanion(context, handler, transport, false, 20L, connectTimeoutMs);
    }

    public static android.os.Looper workerLooper(BluetoothHidRumbleCompanion companion) {
        return companion == null ? null : companion.workerLooperForTest();
    }

    @Override
    public void open(Listener listener) {
        boolean notify;
        boolean fail;
        synchronized (this) {
            this.listener = listener;
            fail = failOnOpen;
            notify = !fail && connected && !closed;
        }
        if (listener != null) {
            if (fail) listener.onDisconnected();
            else if (notify) listener.onConnected();
        }
    }

    public void setConnected(boolean now) {
        Listener cb;
        synchronized (this) {
            connected = now;
            cb = listener;
        }
        if (cb != null) {
            if (now) cb.onConnected();
            else cb.onDisconnected();
        }
    }

    public synchronized void setDevices(BluetoothDevice... next) {
        devices.clear();
        devices.addAll(Arrays.asList(next));
    }

    public synchronized void hold(boolean hold) {
        held = hold;
        notifyAll();
    }

    public synchronized boolean sending() {
        return sending;
    }

    public synchronized boolean isClosed() {
        return closed;
    }

    public synchronized List<String> sentHex() {
        return new ArrayList<>(sentHex);
    }

    public synchronized List<Long> sentAtNs() {
        return new ArrayList<>(sentAtNs);
    }

    public synchronized String lastHex() {
        return sentHex.isEmpty() ? null : sentHex.get(sentHex.size() - 1);
    }

    public synchronized void clearSent() {
        sentHex.clear();
        sentAtNs.clear();
    }

    @Override
    public synchronized boolean isConnected() {
        return connected && !closed;
    }

    @Override
    public synchronized List<BluetoothDevice> connectedDevices() {
        if (!connected || closed) {
            return Collections.emptyList();
        }
        return new ArrayList<>(devices);
    }

    @Override
    public synchronized boolean send(BluetoothDevice device, byte[] report) {
        if (closed || !connected) {
            return false;
        }
        sentHex.add(BluetoothHidRumbleReports.toHex(report));
        sentAtNs.add(System.nanoTime());
        sending = true;
        try {
            while (held) {
                wait();
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        } finally {
            sending = false;
        }
        return !refuseSends;
    }

    @Override
    public synchronized void close() {
        closed = true;
        connected = false;
        held = false;
        notifyAll();
    }

    public static void await(String what, BooleanSupplier done) {
        long end = System.nanoTime() + 5_000_000_000L;
        while (!done.getAsBoolean()) {
            if (System.nanoTime() > end) {
                throw new AssertionError("still waiting: " + what);
            }
            try {
                Thread.sleep(2);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new AssertionError(e);
            }
        }
    }
}
