package com.limelight.binding.usb;

import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.os.Looper;

import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nativeapi.NativeApiException;
import com.limelight.nativeapi.HostEndpoint;

import org.robolectric.shadow.api.Shadow;
import org.robolectric.util.ReflectionHelpers;

import static org.robolectric.Shadows.shadowOf;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

/** USB devices as Android lists them, plugged in and out, and a PC that says where it stands with them. */
public final class UsbGear {
    private UsbGear() {
    }

    /** {@code parts}: class, subclass and protocol of each interface. */
    public static UsbDevice device(String path, String product, int vendor, int model, int[]... parts) {
        UsbInterface[] interfaces = new UsbInterface[parts.length];
        for (int i = 0; i < parts.length; i++) {
            interfaces[i] = ReflectionHelpers.callConstructor(UsbInterface.class, from(int.class, i), from(int.class, 0), from(String.class, null),
                    from(int.class, parts[i][0]), from(int.class, parts[i][1]), from(int.class, parts[i][2]));
        }
        UsbDevice device = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(device, "mName", path);
        ReflectionHelpers.setField(device, "mProductName", product);
        ReflectionHelpers.setField(device, "mVendorId", vendor);
        ReflectionHelpers.setField(device, "mProductId", model);
        ReflectionHelpers.setField(device, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(device, "mInterfaces", interfaces);
        return device;
    }

    public static UsbDevice wheel(String path) {
        return device(path, "G29 Driving Force Racing Wheel", 0x046d, 0xc24f, new int[] {3, 0, 0});
    }

    public static UsbDevice otherWheel(String path) {
        return device(path, "Thrustmaster T300RS Racing wheel", 0x044f, 0xb66e, new int[] {3, 0, 0});
    }

    public static UsbDevice stick(String path) {
        return device(path, "T.16000M", 0x044f, 0xb10a, new int[] {3, 0, 0});
    }

    public static UsbDevice drive(String path) {
        return device(path, "SanDisk Ultra", 0x0781, 0x5581, new int[] {8, 6, 80});
    }

    public static UsbDevice keyboard(String path) {
        return device(path, "USB Keyboard", 0x046a, 0x0011, new int[] {3, 1, 1});
    }

    public static UsbDevice network(String path) {
        return device(path, "USB 10/100/1000 LAN", 0x0bda, 0x8153, new int[] {2, 6, 0}, new int[] {10, 0, 0});
    }

    /** Devices can be plugged in here at all. */
    public static void takesUsb(Context context) {
        shadowOf(context.getPackageManager()).setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
    }

    public static UsbManager manager(Context context) {
        return (UsbManager) context.getSystemService(Context.USB_SERVICE);
    }

    /** {@code allowed}: Android lets the app use it already. */
    public static void plugIn(Context context, UsbDevice device, boolean allowed) {
        shadowOf(manager(context)).addOrUpdateUsbDevice(device, allowed);
        tell(context, new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED), device);
    }

    public static void unplug(Context context, UsbDevice device) {
        shadowOf(manager(context)).removeUsbDevice(device);
        tell(context, new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED), device);
    }

    /** Opening a device takes ten seconds from now on, and then it does not open. */
    public static void opensSlowly(UsbForwarding forwarding) {
        ReflectionHelpers.setField(forwarding, "opener", (UsbForwarding.Opener) device -> {
            try {
                Thread.sleep(10_000);
            } catch (InterruptedException stopped) {
                Thread.currentThread().interrupt();
            }
            return null;
        });
    }

    /** The answer to Android's dialog. */
    public static void answered(Context context, String action, UsbDevice device, boolean granted) {
        if (granted) shadowOf(manager(context)).addOrUpdateUsbDevice(device, true);
        tell(context, new Intent(action).putExtra(UsbManager.EXTRA_PERMISSION_GRANTED, granted), device);
    }

    private static void tell(Context context, Intent intent, UsbDevice device) {
        context.sendBroadcast(intent.setPackage(context.getPackageName()).putExtra(UsbManager.EXTRA_DEVICE, device));
        shadowOf(Looper.getMainLooper()).idle();
    }

    /** The PC {@code uuid} says that it stands so with USB devices; null for one that says nothing. */
    public static void pcSays(String uuid, String state) throws NativeApiException {
        pcSays(uuid, state, 2);
    }

    /** {@code version}: 3 and up take devices before a launch too. */
    public static void pcSays(String uuid, String state, int version) throws NativeApiException {
        pc(uuid, state, version, () -> { }).capabilities();
        shadowOf(Looper.getMainLooper()).idle();
    }

    /** The PC of {@link #pcSays}, which nobody asked yet; {@code asked} runs before each answer. */
    public static NativeApiClient pc(String uuid, String state, int version, Runnable asked) {
        return new NativeApiClient((host, op, argument) -> {
            asked.run();
            return "{\"ok\":{\"api_version\":1,\"host\":{\"name\":\"PC\",\"version\":\"8.3.2\",\"unique_id\":\"U\"},"
                + "\"features\":[\"usb\"],\"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false,\"usb\":true}"
                + (state == null ? "" : ",\"usb\":{\"version\":" + version + ",\"state\":\"" + state + "\"}") + "}}";
        }, new HostEndpoint(uuid, "192.0.2.1", 47989, 47984, "pem", "unique", new byte[1], new byte[1]));
    }
}
