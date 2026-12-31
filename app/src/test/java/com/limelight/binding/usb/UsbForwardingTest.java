package com.limelight.binding.usb;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Looper;

import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONException;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.AbstractExecutorService;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class)
public class UsbForwardingTest {
    private Context context;
    private UsbManager usbManager;
    private final PreferenceConfiguration prefs = new PreferenceConfiguration();
    private final FakeBridge bridge = new FakeBridge();
    private final Worker worker = new Worker();
    private final List<FakeConnection> connections = new ArrayList<>();
    private final List<String> messages = new ArrayList<>();
    private UsbForwarding forwarding;

    // The engine as far as Java sees it: usbAttach's result and the list it then reports.
    private static final class FakeBridge implements UsbForwarding.Bridge {
        int result = 7;
        String list = "[]";
        Runnable listener;
        final List<Integer> detached = Collections.synchronizedList(new ArrayList<>());
        final List<String> attached = new ArrayList<>();
        final List<String> resumed = new ArrayList<>();
        // How long a detach takes, as the engine waits for the device's transfers.
        volatile long detachMs;

        @Override public int attach(int fd, String path, String name) {
            attached.add(fd + " " + path + " " + name);
            return result;
        }
        @Override public int resume(int requestId, int fd, String path) {
            resumed.add(requestId + " " + fd + " " + path);
            return requestId;
        }
        @Override public boolean detach(int requestId) {
            if (detachMs > 0) {
                try {
                    Thread.sleep(detachMs);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            detached.add(requestId);
            return true;
        }
        @Override public String list() {
            return list;
        }
        @Override public void setListener(Runnable listener) {
            this.listener = listener;
        }

        void changed(String list) {
            this.list = list;
            listener.run();
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    private static final class FakeConnection implements UsbForwarding.Connection {
        final int fd;
        int closes;

        FakeConnection(int fd) {
            this.fd = fd;
        }
        @Override public int fd() {
            if (closes > 0) throw new AssertionError("fd of a closed connection");
            return fd;
        }
        @Override public void close() {
            closes++;
        }
    }

    // Runs attaches when the test says so, as the attach thread would.
    private static final class Worker extends AbstractExecutorService {
        final List<Runnable> queued = new ArrayList<>();
        boolean shutdown;

        void runAll() {
            for (Runnable task : new ArrayList<>(queued)) task.run();
            queued.clear();
            shadowOf(Looper.getMainLooper()).idle();
        }
        @Override public void execute(Runnable task) {
            if (shutdown) throw new java.util.concurrent.RejectedExecutionException();
            queued.add(task);
        }
        @Override public void shutdown() {
            shutdown = true;
        }
        @Override public List<Runnable> shutdownNow() {
            shutdown = true;
            return Collections.emptyList();
        }
        @Override public boolean isShutdown() {
            return shutdown;
        }
        @Override public boolean isTerminated() {
            return shutdown;
        }
        @Override public boolean awaitTermination(long timeout, TimeUnit unit) {
            return true;
        }
    }

    @Before
    public void setUp() {
        context = org.robolectric.RuntimeEnvironment.getApplication();
        usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        forwarding = new UsbForwarding(context, usbManager, prefs, bridge, device -> {
            FakeConnection connection = new FakeConnection(40 + connections.size());
            connections.add(connection);
            return connection;
        }, worker, text -> messages.add(text.toString()));
    }

    private ShadowUsbManager shadowUsb() {
        return shadowOf(usbManager);
    }

    private static UsbDevice device(String path, String product, int deviceClass, int vendorId, int productId,
                                    android.hardware.usb.UsbInterface... interfaces) {
        UsbDevice device = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(device, "mName", path);
        ReflectionHelpers.setField(device, "mProductName", product);
        ReflectionHelpers.setField(device, "mClass", deviceClass);
        ReflectionHelpers.setField(device, "mVendorId", vendorId);
        ReflectionHelpers.setField(device, "mProductId", productId);
        ReflectionHelpers.setField(device, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(device, "mInterfaces", interfaces);
        return device;
    }

    private static UsbDevice tablet() {
        return device("/dev/bus/usb/001/004", "Drawing Tablet", 0, 0x056A, 0x0374);
    }

    private static String entry(int requestId, String phase, String ended) {
        return "{\"requestId\":" + requestId + ",\"busid\":\"1-4\",\"name\":\"Drawing Tablet\",\"vid\":1366,\"pid\":884,"
                + "\"phase\":\"" + phase + "\"" + (ended == null ? "" : "," + ended) + "}";
    }

    private String text(int id, Object... args) {
        return context.getString(id, args);
    }

    // Picked with permission, attached, and the engine's list says it is on the PC.
    private UsbDevice attachTablet() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.choose(tablet);
        worker.runAll();
        bridge.changed("[" + entry(7, "attached", null) + "]");
        return tablet;
    }

    private static android.hardware.usb.UsbInterface face(int kind) {
        android.hardware.usb.UsbInterface face = Shadow.newInstanceOf(android.hardware.usb.UsbInterface.class);
        ReflectionHelpers.setField(face, "mClass", kind);
        return face;
    }

    /** Android sees nothing of what these do, so the stream asks (nightjar#526). */
    @Test
    public void whatAPersonPlaysWithCountsAsInputWhileItIsForwardedAndADriveDoesNot() {
        int[] taken = {0};
        forwarding.setOnInputTaken(() -> taken[0]++);
        UsbDevice drive = device("/dev/bus/usb/001/007", "Drive", 0, 0x0781, 0x5567, face(UsbConstants.USB_CLASS_MASS_STORAGE));
        UsbDevice pad = device("/dev/bus/usb/001/008", "Pad", 0, 0x054c, 0x0ce6, face(UsbConstants.USB_CLASS_AUDIO),
                face(UsbConstants.USB_CLASS_HID));
        shadowUsb().addOrUpdateUsbDevice(drive, true);
        shadowUsb().addOrUpdateUsbDevice(pad, true);
        forwarding.choose(drive);
        worker.runAll();
        assertFalse(forwarding.takesInput());
        assertEquals(0, taken[0]);
        forwarding.choose(pad);
        assertTrue("already while it is being attached", forwarding.takesInput());
        assertEquals("picked or plugged in", 1, taken[0]);
        worker.runAll();
        assertTrue(forwarding.takesInput());
        forwarding.stop();
        assertFalse(forwarding.takesInput());
    }

    @Test
    public void theListIsReadAsTheEngineWritesIt() throws Exception {
        List<UsbForwarding.Attachment> list = UsbForwarding.Attachment.parseList("[" + entry(3, "opening", null) + ","
                + entry(4, "ended", "\"state\":\"failed\",\"reason\":\"device_error\",\"error\":\"tunnel closed\"") + "]");
        assertEquals(2, list.size());
        assertEquals(3, list.get(0).requestId);
        assertFalse(list.get(0).ended());
        assertNull(list.get(0).state);
        assertTrue(list.get(1).ended());
        assertEquals("failed", list.get(1).state);
        assertEquals("device_error", list.get(1).reason);
        assertEquals("tunnel closed", list.get(1).error);
        try {
            UsbForwarding.Attachment.parseList("[{\"phase\":\"attached\"}]");
            fail("an entry without its request id");
        } catch (JSONException expected) {
        }
    }

    @Test
    public void thePickerLeavesOutHubsButIncludesControllersAndReleasesDriverBeforeOpening() {
        prefs.usbDualSense = true;
        UsbDevice hub = device("/dev/bus/usb/001/002", "Hub", UsbConstants.USB_CLASS_HUB, 0x05E3, 0x0610);
        UsbDevice pad = com.limelight.binding.input.driver.UsbPads.dualSense("/dev/bus/usb/001/003");
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(hub, true);
        shadowUsb().addOrUpdateUsbDevice(pad, true);
        shadowUsb().addOrUpdateUsbDevice(tablet, true);

        List<UsbDevice> candidates = forwarding.candidates();
        assertEquals(2, candidates.size());
        assertEquals("/dev/bus/usb/001/003", candidates.get(0).getDeviceName());
        assertEquals("Drawing Tablet", UsbForwarding.name(candidates.get(1)));

        List<String> order = new ArrayList<>();
        forwarding = new UsbForwarding(context, usbManager, prefs, bridge, d -> {
            order.add("open:" + d.getDeviceName());
            FakeConnection connection = new FakeConnection(40 + connections.size());
            connections.add(connection);
            return connection;
        }, worker, text -> messages.add(text.toString()));
        forwarding.setDeviceReleaser(d -> order.add("release:" + d.getDeviceName()));

        forwarding.choose(pad);
        assertEquals(Collections.singletonList("release:/dev/bus/usb/001/003"), order);
        worker.runAll();
        assertEquals(java.util.Arrays.asList("release:/dev/bus/usb/001/003", "open:/dev/bus/usb/001/003"), order);
        assertFalse(UsbForwarding.isAutoForwarded(context, pad));
        forwarding.setAuto(Collections.singletonList(pad), new boolean[] {true});
        assertTrue(UsbForwarding.isAutoForwarded(context, pad));
        // UsbDriverService must not claim an auto-forwarded device even before UsbForwarding.startAuto() runs at stream connect (nightjar#242).
        forwarding.stop();
        assertFalse(UsbForwarding.isForwardingDevice(pad));
        assertFalse(com.limelight.binding.input.driver.UsbDriverService.shouldClaimDevice(context, pad, prefs));
        prefs.usbAutoForwarding = false;
        assertTrue(com.limelight.binding.input.driver.UsbDriverService.shouldClaimDevice(context, pad, prefs));
        prefs.usbAutoForwarding = true;
        context.getSharedPreferences(UsbForwarding.AUTO_PREFS, Context.MODE_PRIVATE).edit().clear().commit();
        assertFalse(UsbForwarding.isAutoForwarded(context, pad));
        assertTrue(com.limelight.binding.input.driver.UsbDriverService.shouldClaimDevice(context, pad, prefs));
    }

    @Test
    public void aDeviceWithoutAProductNameIsCalledByItsIds() {
        assertEquals("USB 056a:0374", UsbForwarding.name(device("/dev/bus/usb/001/004", null, 0, 0x056A, 0x0374)));
    }

    @Test
    public void attachingSaysEachStepAndTheHostsRefusal() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.choose(tablet);
        assertEquals(Collections.singletonList(text(R.string.usb_forwarding_asking, "Drawing Tablet")), messages);
        assertTrue("attaching waits for the attach thread", bridge.attached.isEmpty());
        worker.runAll();
        assertEquals(Collections.singletonList("40 /dev/bus/usb/001/004 Drawing Tablet"), bridge.attached);
        bridge.changed("[" + entry(7, "opening", null) + "]");
        assertEquals(1, messages.size());
        bridge.changed("[" + entry(7, "attached", null) + "]");
        assertEquals(text(R.string.usb_forwarding_attached, "Drawing Tablet"), messages.get(1));
        assertTrue(forwarding.isForwarded(tablet));
        assertEquals(text(R.string.usb_forwarding_detach, "Drawing Tablet"), forwarding.label(tablet).toString());
        // The same list again says nothing new.
        bridge.changed(bridge.list);
        assertEquals(2, messages.size());
        bridge.changed("[" + entry(7, "ended", "\"state\":\"refused\",\"reason\":\"limit\"") + "]");
        assertEquals(text(R.string.usb_forwarding_refused, "Drawing Tablet", text(R.string.usb_forwarding_reason_limit)),
                messages.get(2));
        assertEquals(1, connections.get(0).closes);
        assertFalse(forwarding.isForwarded(tablet));
    }

    @Test
    public void aFailureHereSaysWhatFailed() {
        attachTablet();
        bridge.changed("[" + entry(7, "ended", "\"state\":\"failed\",\"reason\":\"none\",\"error\":\"the tunnel closed\"") + "]");
        assertEquals(text(R.string.usb_forwarding_failed, "Drawing Tablet", "the tunnel closed"), messages.get(messages.size() - 1));
        assertEquals(1, connections.get(0).closes);
    }

    @Test
    public void anAttachTheEngineRefusesSaysWhyAndCloses() {
        bridge.result = MoonBridge.USB_UNSUPPORTED;
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.choose(tablet);
        worker.runAll();
        assertEquals(text(R.string.usb_forwarding_failed, "Drawing Tablet", text(R.string.usb_forwarding_code_unsupported)),
                messages.get(1));
        assertEquals(1, connections.get(0).closes);
        assertFalse(forwarding.isForwarded(tablet));
    }

    @Test
    public void everyAttachCodeAndHostReasonHasItsOwnText() {
        int[] codes = {MoonBridge.USB_NO_STREAM, MoonBridge.USB_BUSY, MoonBridge.USB_UNSUPPORTED,
                MoonBridge.USB_DEVICE_FAILED, MoonBridge.USB_INVALID, MoonBridge.USB_HOST_FAILED};
        java.util.Set<Integer> texts = new java.util.HashSet<>();
        for (int code : codes) texts.add(UsbForwarding.codeReason(code));
        assertEquals(codes.length, texts.size());
        assertFalse(texts.contains(R.string.usb_forwarding_reason_unknown));
        String[] reasons = {"permission", "disabled", "limit", "driver", "tunnel_timeout", "device_error", "session_end",
                "locked", "network_adapter", "too_many", "restart"};
        texts.clear();
        for (String reason : reasons) texts.add(UsbForwarding.reasonString(reason));
        assertEquals(reasons.length, texts.size());
        assertFalse(texts.contains(R.string.usb_forwarding_reason_unknown));
        assertEquals(0, UsbForwarding.reasonString("none"));
        assertEquals(R.string.usb_forwarding_reason_unknown, UsbForwarding.reasonString("later"));
    }

    @Test
    public void choosingAnAttachedDeviceDetachesIt() {
        UsbDevice tablet = attachTablet();
        forwarding.choose(tablet);
        // The engine may wait for the device's transfers: never on the main thread.
        assertTrue(bridge.detached.isEmpty());
        worker.runAll();
        assertEquals(Collections.singletonList(7), bridge.detached);
        assertEquals("closed once the engine says it is detached", 0, connections.get(0).closes);
        bridge.changed("[" + entry(7, "ended", "\"state\":\"detached\",\"reason\":\"none\"") + "]");
        assertEquals(text(R.string.usb_forwarding_detached, "Drawing Tablet"), messages.get(messages.size() - 1));
        assertEquals(1, connections.get(0).closes);
    }

    @Test
    public void unpluggingDetachesItAndSaysSo() {
        UsbDevice tablet = attachTablet();
        context.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED).setPackage(context.getPackageName())
                .putExtra(UsbManager.EXTRA_DEVICE, tablet));
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue("detached off the main thread", bridge.detached.isEmpty());
        worker.runAll();
        assertEquals(Collections.singletonList(7), bridge.detached);
        assertEquals(1, connections.get(0).closes);
        assertEquals(text(R.string.usb_forwarding_unplugged, "Drawing Tablet"), messages.get(messages.size() - 1));
        // The engine's own detached entry afterwards is not said twice.
        int said = messages.size();
        bridge.changed("[" + entry(7, "ended", "\"state\":\"detached\",\"reason\":\"none\"") + "]");
        assertEquals(said, messages.size());
    }

    @Test
    public void stoppingDetachesEverythingAndStopsListening() {
        attachTablet();
        forwarding.stop();
        // Queued before the attach thread was shut down, so it still runs there.
        assertTrue(bridge.detached.isEmpty());
        worker.runAll();
        assertEquals(Collections.singletonList(7), bridge.detached);
        assertEquals(1, connections.get(0).closes);
        assertNull(bridge.listener);
        assertTrue(worker.shutdown);
    }

    @Test
    public void theStreamsStopWaitsForTheDetachesBoundedly() throws Exception {
        java.util.concurrent.ExecutorService thread = java.util.concurrent.Executors.newSingleThreadExecutor();
        forwarding = new UsbForwarding(context, usbManager, prefs, bridge, device -> {
            FakeConnection connection = new FakeConnection(40 + connections.size());
            connections.add(connection);
            return connection;
        }, thread, text -> messages.add(text.toString()));
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.choose(tablet);
        thread.submit(() -> {}).get(5, TimeUnit.SECONDS);
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals(1, bridge.attached.size());

        // The detach takes a while on its thread; the stream's stop (off the main thread) waits for it.
        bridge.detachMs = 100;
        forwarding.stop();
        // 500 ms: GameConnection.USB_DETACH_WAIT_MS.
        assertTrue("the detach ran before the wait ended", forwarding.awaitDetaches(500));
        assertEquals(Collections.singletonList(7), bridge.detached);

        // A detach that takes longer holds the stop only for the bound.
        java.util.concurrent.ExecutorService slowThread = java.util.concurrent.Executors.newSingleThreadExecutor();
        UsbForwarding slow = new UsbForwarding(context, usbManager, prefs, bridge, device -> new FakeConnection(60),
                slowThread, text -> {});
        bridge.detachMs = 300;
        slowThread.execute(() -> bridge.detach(8));
        slow.stop();
        long started = System.nanoTime();
        assertFalse(slow.awaitDetaches(20));
        assertTrue(System.nanoTime() - started < TimeUnit.MILLISECONDS.toNanos(250));
        assertTrue(slow.awaitDetaches(2000));
    }

    @Test
    public void aDeviceStoppedWhileAttachingDoesNotOpenOrLeak() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.choose(tablet);
        forwarding.stop();
        // Stopping before the attach worker runs skips opening and attaching completely.
        worker.runAll();
        assertTrue(connections.isEmpty());
        assertTrue(bridge.attached.isEmpty());
        assertTrue(bridge.detached.isEmpty());
    }

    @Test
    public void pausedAutomaticListKeepsManualAccessAndTheSavedModel() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        context.getSharedPreferences(UsbForwarding.AUTO_PREFS, Context.MODE_PRIVATE).edit()
                .putStringSet(UsbForwarding.AUTO_KEY, Collections.singleton(UsbForwarding.autoKey(tablet))).commit();
        prefs.usbAutoForwarding = false;
        forwarding = new UsbForwarding(context, usbManager, prefs, bridge, device -> new FakeConnection(40),
                worker, text -> messages.add(text.toString()));
        forwarding.startAuto();
        plugIn(tablet);
        worker.runAll();
        assertTrue(bridge.attached.isEmpty());
        assertFalse(UsbForwarding.isForwardingDevice(tablet));
        forwarding.choose(tablet);
        worker.runAll();
        assertEquals(1, bridge.attached.size());
        forwarding.stop();
        assertTrue(UsbForwarding.isAutoForwarded(context, tablet));
    }

    @Test
    public void aDeniedPermissionSaysSo() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, false);
        forwarding.choose(tablet);
        context.sendBroadcast(new Intent(UsbForwarding.ACTION_PERMISSION).setPackage(context.getPackageName())
                .putExtra(UsbManager.EXTRA_DEVICE, tablet).putExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false));
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals(Collections.singletonList(text(R.string.usb_forwarding_permission_denied, "Drawing Tablet")), messages);
        assertTrue(connections.isEmpty());
    }

    private void plugIn(UsbDevice device) {
        shadowUsb().addOrUpdateUsbDevice(device, true);
        context.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED).setPackage(context.getPackageName())
                .putExtra(UsbManager.EXTRA_DEVICE, device));
        shadowOf(Looper.getMainLooper()).idle();
    }

    @Test
    public void modelPickerSeparatesIdenticalNamesAndKeepsOneChoicePerModel() {
        UsbDevice tablet = tablet();
        ReflectionHelpers.setField(tablet, "mManufacturerName", "Wacom");
        UsbDevice twin = device("/dev/bus/usb/001/005", "Drawing Tablet", 0, 0x056A, 0x0374);
        UsbDevice other = device("/dev/bus/usb/001/006", "Drawing Tablet", 0, 0x056A, 0x0375);
        UsbDevice hub = device("/dev/bus/usb/001/007", "Hub", UsbConstants.USB_CLASS_HUB, 0x056A, 0x0374);
        for (UsbDevice device : java.util.Arrays.asList(tablet, twin, other, hub)) {
            shadowUsb().addOrUpdateUsbDevice(device, true);
        }
        List<UsbDevice> models = forwarding.models(forwarding.candidates());
        assertEquals(java.util.Arrays.asList(tablet, other), models);
        assertEquals("Wacom Drawing Tablet · 056a:0374", forwarding.modelLabel(tablet));
        assertEquals("Drawing Tablet · 056a:0375", forwarding.modelLabel(other));
        forwarding.setAuto(models, new boolean[] {true, false});
        assertTrue(forwarding.isForwarded(tablet));
        assertTrue(forwarding.isForwarded(twin));
        assertFalse(forwarding.isForwarded(other));
        assertFalse(forwarding.isForwarded(hub));
        assertTrue(forwarding.isAuto(twin));
        assertFalse(forwarding.isAuto(other));
        assertTrue(forwarding.label(twin).toString().contains(text(R.string.usb_forwarding_auto_button)));
    }

    @Test
    public void tickedDevicesAreForwardedOnceThePcTakesThemAndWhenPluggedInAgain() {
        UsbDevice tablet = tablet();
        UsbDevice other = device("/dev/bus/usb/001/005", "Security Key", 0, 0x1050, 0x0407);
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        shadowUsb().addOrUpdateUsbDevice(other, true);
        assertEquals("056a:0374", UsbForwarding.autoKey(tablet));
        // Ticking one attaches it now and remembers it for the next streams.
        forwarding.setAuto(java.util.Arrays.asList(tablet, other), new boolean[] {true, false});
        worker.runAll();
        assertEquals(Collections.singletonList("40 /dev/bus/usb/001/004 Drawing Tablet"), bridge.attached);
        forwarding.stop();

        // The next stream: nothing before the PC is known to take USB devices, then the ticked one only.
        forwarding = new UsbForwarding(context, usbManager, prefs, bridge, device -> {
            FakeConnection connection = new FakeConnection(40 + connections.size());
            connections.add(connection);
            return connection;
        }, new Worker(), text -> messages.add(text.toString()));
        bridge.attached.clear();
        bridge.detached.clear();
        assertTrue(forwarding.isAuto(tablet));
        assertFalse(forwarding.isAuto(other));
        plugIn(other);
        assertTrue(bridge.attached.isEmpty());
        forwarding.startAuto();
        assertTrue(forwarding.isForwarded(tablet));
        assertFalse(forwarding.isForwarded(other));
        // Starting again doesn't detach it, as choosing it would.
        forwarding.startAuto();
        assertTrue(forwarding.isForwarded(tablet));
        assertTrue(bridge.detached.isEmpty());

        // Unplugged and plugged in again, on another port: attached again.
        context.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED).setPackage(context.getPackageName())
                .putExtra(UsbManager.EXTRA_DEVICE, tablet));
        shadowOf(Looper.getMainLooper()).idle();
        assertFalse(forwarding.isForwarded(tablet));
        UsbDevice moved = device("/dev/bus/usb/002/003", "Drawing Tablet", 0, 0x056A, 0x0374);
        plugIn(moved);
        assertTrue(forwarding.isForwarded(moved));
        plugIn(other);
        assertFalse(forwarding.isForwarded(other));

        // Unticking keeps it attached for now but not next time.
        forwarding.setAuto(Collections.singletonList(moved), new boolean[] {false});
        assertTrue(forwarding.isForwarded(moved));
        assertFalse(forwarding.isAuto(moved));
    }

    @Test
    public void nothingIsForwardedAutomaticallyWithoutTickedDevices() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.startAuto();
        plugIn(tablet);
        assertFalse(forwarding.isForwarded(tablet));
        assertNull("not even listening", bridge.listener);
    }

    private boolean filterEnabled() {
        return context.getPackageManager().getComponentEnabledSetting(
                new android.content.ComponentName(context, UsbAttachedActivity.Forwarding.class))
                == android.content.pm.PackageManager.COMPONENT_ENABLED_STATE_ENABLED;
    }

    @Test
    public void controllerFiltersFollowDriverSettingsAcrossStreams() {
        android.content.SharedPreferences settings = android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        android.content.pm.PackageManager pm = context.getPackageManager();
        android.content.ComponentName xbox = new android.content.ComponentName(context, UsbAttachedActivity.class);
        android.content.ComponentName switchPro = new android.content.ComponentName(context, UsbAttachedActivity.Switch.class);
        android.content.ComponentName independent = new android.content.ComponentName(context, UsbAttachedActivity.Independent.class);
        settings.edit().putBoolean("checkbox_usb_driver", false).putBoolean("checkbox_usb_switch_pro", true).commit();
        UsbForwarding.syncPersistentPermission(context);
        assertEquals(android.content.pm.PackageManager.COMPONENT_ENABLED_STATE_DISABLED, pm.getComponentEnabledSetting(xbox));
        assertEquals(android.content.pm.PackageManager.COMPONENT_ENABLED_STATE_ENABLED, pm.getComponentEnabledSetting(switchPro));
        assertEquals(android.content.pm.PackageManager.COMPONENT_ENABLED_STATE_DEFAULT, pm.getComponentEnabledSetting(independent));
        settings.edit().putBoolean("checkbox_usb_driver", true).putBoolean("checkbox_usb_switch_pro", false).commit();
        UsbForwarding.syncPersistentPermission(context);
        new UsbForwarding(context, usbManager, prefs, bridge, null, worker, text -> { }).stop();
        assertEquals(android.content.pm.PackageManager.COMPONENT_ENABLED_STATE_ENABLED, pm.getComponentEnabledSetting(xbox));
        assertEquals(android.content.pm.PackageManager.COMPONENT_ENABLED_STATE_DISABLED, pm.getComponentEnabledSetting(switchPro));
        assertFalse(filterEnabled());
    }

    /**
     * nightjar#7: Android offered no "Always allow" and asked again after every restart, since no activity was declared
     * for the device. The catch-all declaration is off until a device was handed over by hand; turning Automatic USB
     * forwarding off ends the questions again.
     */
    @Test
    public void theAlwaysAllowFilterStaysOnOnceADeviceWasHandedOver() {
        assertFalse("off for somebody who never hands one over", filterEnabled());
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, false);
        forwarding.choose(tablet);
        new UsbForwarding(context, usbManager, prefs, bridge, null, worker, text -> { });
        assertTrue("on in the next stream too", filterEnabled());
        UsbForwarding.syncPersistentPermission(context);
        assertTrue("and between streams", filterEnabled());
        android.preference.PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putBoolean("checkbox_usb_auto_forwarding", false).commit();
        UsbForwarding.syncPersistentPermission(context);
        assertFalse("Automatic off and nothing marked: no more questions", filterEnabled());
    }

    /** The switch before 8.3.1, as an update finds it: the PC's Set up decides now. */
    @Test
    public void theOldSwitchKeepsWhatItSaidAboutTheMarkedDevices() {
        android.content.SharedPreferences settings =
                android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        android.content.SharedPreferences marked =
                context.getSharedPreferences(UsbForwarding.AUTO_PREFS, Context.MODE_PRIVATE);

        settings.edit().putBoolean(UsbForwarding.OLD_SWITCH, false).commit();
        UsbForwarding.foldOldSwitch(context, settings);
        assertFalse(settings.contains(UsbForwarding.OLD_SWITCH));
        assertFalse("only the old default", settings.contains("checkbox_usb_auto_forwarding"));

        settings.edit().putBoolean(UsbForwarding.OLD_SWITCH, true).commit();
        UsbForwarding.foldOldSwitch(context, settings);
        assertFalse(settings.contains("checkbox_usb_auto_forwarding"));
        assertTrue("Android goes on remembering its answers", UsbForwarding.remembersAnswers(context, true));

        marked.edit().putStringSet(UsbForwarding.AUTO_KEY, Collections.singleton("056a:0374")).commit();
        settings.edit().putBoolean(UsbForwarding.OLD_SWITCH, false).commit();
        assertFalse("what was marked and then turned off stays here",
                PreferenceConfiguration.readPreferences(context).usbAutoForwarding);
        assertFalse(settings.contains(UsbForwarding.OLD_SWITCH));
    }

    /** Asked a locked PC for {@code device}, which takes it once somebody signed in there. */
    private void waitsForTheSignIn(UsbDevice device) {
        shadowUsb().addOrUpdateUsbDevice(device, true);
        forwarding.choose(device);
        worker.runAll();
        bridge.changed("[" + entry(7, "waiting", "\"reason\":\"locked\"") + "]");
        assertEquals(text(R.string.usb_forwarding_waiting, UsbForwarding.name(device)), messages.get(messages.size() - 1));
    }

    @Test
    public void aDeviceWorksHereWhileThePcIsLockedAndThePcTakesItAfterTheSignIn() {
        prefs.usbDualSense = true;
        UsbDevice pad = com.limelight.binding.input.driver.UsbPads.dualSense("/dev/bus/usb/001/003");
        forwarding.setAuto(Collections.singletonList(pad), new boolean[] {true});
        List<String> order = new ArrayList<>();
        forwarding.setHeldInputReleaser(() -> order.add("keys up"));
        forwarding.setDeviceReleaser(d -> order.add("released, " + connections.size() + " opened"));
        waitsForTheSignIn(pad);
        order.clear();
        assertFalse("Android sees what is done with it (nightjar#526)", forwarding.takesInput());
        int[] taken = {0};
        forwarding.setOnInputTaken(() -> taken[0]++);
        assertEquals("Android and our drivers may have it", 1, connections.get(0).closes);
        assertFalse(UsbForwarding.isForwardingDevice(pad));
        assertTrue(com.limelight.binding.input.driver.UsbDriverService.shouldClaimDevice(context, pad, prefs));
        assertTrue("choosing it again takes it back", forwarding.isForwarded(pad));

        // Signed in: what is held on it goes up before anything takes it away here.
        bridge.changed("[" + entry(7, "ready", null) + "]");
        assertEquals(java.util.Arrays.asList("keys up", "released, 1 opened"), order);
        assertTrue(UsbForwarding.isForwardingDevice(pad));
        assertTrue(forwarding.takesInput());
        assertEquals("somebody is there", 1, taken[0]);
        assertFalse(com.limelight.binding.input.driver.UsbDriverService.shouldClaimDevice(context, pad, prefs));
        worker.runAll();
        assertEquals(Collections.singletonList("7 41 /dev/bus/usb/001/003"), bridge.resumed);
        assertEquals("asked once", 1, bridge.attached.size());
        bridge.changed("[" + entry(7, "attached", null) + "]");
        assertEquals(text(R.string.usb_forwarding_attached, UsbForwarding.name(pad)), messages.get(messages.size() - 1));
        assertEquals(0, connections.get(1).closes);
        assertTrue(bridge.detached.isEmpty());
    }

    @Test
    public void aDeviceThatDoesNotOpenAgainSaysSoAndThePcWaitsForNothing() {
        boolean[] opens = {true};
        forwarding = new UsbForwarding(context, usbManager, prefs, bridge,
                device -> opens[0] ? new FakeConnection(40) : null, worker, text -> messages.add(text.toString()));
        UsbDevice tablet = tablet();
        waitsForTheSignIn(tablet);
        opens[0] = false;
        bridge.changed("[" + entry(7, "ready", null) + "]");
        worker.runAll();
        assertEquals(text(R.string.usb_forwarding_failed, "Drawing Tablet", text(R.string.usb_forwarding_code_device)),
                messages.get(messages.size() - 1));
        // The worker then tells the PC, too.
        worker.runAll();
        assertEquals(Collections.singletonList(7), bridge.detached);
        assertFalse(forwarding.isForwarded(tablet));
        assertTrue(bridge.resumed.isEmpty());
    }

    @Test
    public void aDeviceUnpluggedWhileThePcIsLockedIsForgotten() {
        UsbDevice tablet = tablet();
        waitsForTheSignIn(tablet);
        context.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED).setPackage(context.getPackageName())
                .putExtra(UsbManager.EXTRA_DEVICE, tablet));
        shadowOf(Looper.getMainLooper()).idle();
        worker.runAll();
        assertEquals(Collections.singletonList(7), bridge.detached);
        assertFalse(forwarding.isForwarded(tablet));
        bridge.changed("[" + entry(7, "ready", null) + "]");
        worker.runAll();
        assertTrue(bridge.resumed.isEmpty());
    }

    @Test
    public void choosingADeviceToAskForDeclaresItFirst() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, false);
        forwarding.choose(tablet);
        assertTrue(filterEnabled());
    }

    @Test
    public void anAutomaticListTurnsTheFilterOn() {
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(tablet, true);
        forwarding.setAuto(Collections.singletonList(tablet), new boolean[]{true});
        assertTrue(filterEnabled());
        forwarding.setAuto(Collections.singletonList(tablet), new boolean[]{false});
        assertFalse(filterEnabled());
    }

    @Test
    public void driverReleaseWaitDefaultsToFourSecondsAndTimeoutFailsVisiblyWithoutAttaching() throws Exception {
        assertEquals(4000L, forwarding.releaseWaitMs);
        forwarding.releaseWaitMs = 20L;

        UsbDevice busy = device("/dev/bus/usb/001/070", "Busy Pad", 0, 0x054c, 0x0ce6);
        shadowUsb().addOrUpdateUsbDevice(busy, true);
        java.util.concurrent.CountDownLatch gate = new java.util.concurrent.CountDownLatch(1);
        com.limelight.binding.input.driver.AbstractController blocker =
                new com.limelight.binding.input.driver.AbstractController(
                        99, null, 0x054c, 0x0ce6, busy.getDeviceName()) {
                    @Override public boolean start() { return true; }
                    @Override public void stop() {
                        runOnUsbWorker(() -> {
                            try { gate.await(5, TimeUnit.SECONDS); } catch (InterruptedException ignored) { }
                        });
                    }
                    @Override public void rumble(short lowFreqMotor, short highFreqMotor) { }
                    @Override public void rumbleTriggers(short leftTrigger, short rightTrigger) { }
                };
        blocker.stop();
        try {
            forwarding.choose(busy);
            worker.runAll();
            assertTrue("attach must not run when driver release timed out", bridge.attached.isEmpty());
            assertFalse(forwarding.isForwarded(busy));
            assertTrue("usbfs device must not be opened before driver release finishes", connections.isEmpty());
            assertEquals(text(R.string.usb_forwarding_failed, "Busy Pad",
                    context.getString(R.string.usb_forwarding_code_busy)), messages.get(messages.size() - 1));
        } finally {
            gate.countDown();
        }
    }

    /**
     * nightjar#369: On Android TV / Leanback, enabling the catch-all USB_DEVICE_ATTACHED
     * component makes Android pop up a USB permission dialog for built-in TV devices (e.g. USB
     * webcams) on every cold boot, even once a device was handed over. Keep it disabled on TV.
     */
    @Test
    public void leanbackNeverEnablesTheCatchAllUsbAttachedFilter() {
        shadowOf(context.getPackageManager()).setSystemFeature(
                android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        UsbForwarding.syncPersistentPermission(context, true);
        assertFalse("Leanback must keep UsbAttachedActivity.Forwarding disabled", filterEnabled());

        new UsbForwarding(context, usbManager, prefs, bridge, null, worker, text -> { });
        assertFalse("a stream on TV must not re-enable the catch-all filter", filterEnabled());

        UsbDevice webcam = device("/dev/bus/usb/001/010", "Built-in Camera", 0, 0x046d, 0x0825);
        shadowUsb().addOrUpdateUsbDevice(webcam, false);
        forwarding.choose(webcam);
        assertFalse("choosing a device on TV must not re-enable the catch-all filter", filterEnabled());
    }

    /**
     * nightjar#369: Users can hide unwanted USB models from forwarding. Hiding a device removes it
     * from candidates and auto-forwarding, detaches it if currently forwarded, ignores hotplug/manual
     * attaches, and can be reversed through allCandidates().
     */
    @Test
    public void ignoredDevicesAreHiddenDetachedAndExcludedFromAutoAndAttach() {
        UsbDevice webcam = device("/dev/bus/usb/001/010", "Built-in Camera", 0, 0x046d, 0x0825);
        UsbDevice tablet = tablet();
        shadowUsb().addOrUpdateUsbDevice(webcam, true);
        shadowUsb().addOrUpdateUsbDevice(tablet, true);

        // Attach webcam and mark it automatic first.
        forwarding.setAuto(Collections.singletonList(webcam), new boolean[] {true});
        assertTrue(UsbForwarding.isAutoForwarded(context, webcam));
        forwarding.choose(webcam);
        worker.runAll();
        bridge.changed("[" + entry(7, "attached", null) + "]");
        assertTrue(forwarding.isForwarded(webcam));

        // Hide the webcam: removed from candidates & auto, detached from PC, kept in allCandidates.
        forwarding.setIgnored(Collections.singletonList(webcam), new boolean[] {true});
        worker.runAll();
        assertTrue(forwarding.isIgnored(webcam));
        assertFalse("hiding clears automatic forwarding", UsbForwarding.isAutoForwarded(context, webcam));
        assertEquals(Collections.singletonList(7), bridge.detached);
        assertEquals(1, forwarding.candidates().size());
        assertEquals(tablet.getDeviceName(), forwarding.candidates().get(0).getDeviceName());
        assertEquals(2, forwarding.allCandidates().size());

        // Choosing or hotplugging an ignored device does nothing.
        bridge.attached.clear();
        forwarding.choose(webcam);
        worker.runAll();
        assertTrue("ignored device must not attach manually", bridge.attached.isEmpty());

        // Unhiding restores the device to candidates without re-enabling auto.
        forwarding.setIgnored(Collections.singletonList(webcam), new boolean[] {false});
        assertFalse(forwarding.isIgnored(webcam));
        assertFalse(UsbForwarding.isAutoForwarded(context, webcam));
        assertEquals(2, forwarding.candidates().size());
    }

    @Test
    public void concurrentAutoAndIgnoredUpdatesKeepConsistentState() throws Exception {
        List<UsbDevice> devices = new ArrayList<>();
        for (int i = 0; i < 6; i++) {
            UsbDevice d = device("/dev/bus/usb/001/1" + i, "Pad-" + i, 0, 0x054c, 0x0ce6 + i);
            shadowUsb().addOrUpdateUsbDevice(d, true);
            devices.add(d);
        }
        java.util.concurrent.CountDownLatch start = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch done = new java.util.concurrent.CountDownLatch(2);
        List<Throwable> errors = Collections.synchronizedList(new ArrayList<>());
        Thread writer = new Thread(() -> {
            try {
                start.await();
                for (int r = 0; r < 100; r++) {
                    boolean[] flags = new boolean[devices.size()];
                    for (int i = 0; i < flags.length; i++) flags[i] = ((r + i) & 1) == 0;
                    forwarding.setAuto(devices, flags);
                    forwarding.setIgnored(Collections.singletonList(devices.get(r % devices.size())),
                            new boolean[] {(r & 1) == 0});
                }
            } catch (Throwable t) {
                errors.add(t);
            } finally {
                done.countDown();
            }
        });
        Thread reader = new Thread(() -> {
            try {
                start.await();
                for (int r = 0; r < 200; r++) {
                    forwarding.candidates();
                    forwarding.allCandidates();
                    forwarding.isAuto(devices.get(r % devices.size()));
                    forwarding.isIgnored(devices.get(r % devices.size()));
                }
            } catch (Throwable t) {
                errors.add(t);
            } finally {
                done.countDown();
            }
        });
        writer.start();
        reader.start();
        start.countDown();
        assertTrue(done.await(10, TimeUnit.SECONDS));
        assertTrue("Unexpected concurrent exception: " + errors, errors.isEmpty());
    }
}
