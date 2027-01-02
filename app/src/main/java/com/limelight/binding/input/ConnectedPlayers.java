package com.limelight.binding.input;

import android.content.Context;
import android.hardware.usb.UsbDevice;
import android.os.Build;
import android.view.InputDevice;

import com.limelight.binding.input.driver.SteamController2026Driver;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** Who is Player 1 before a stream: the controllers Android lists now, in the order the next stream numbers them. */
public final class ConnectedPlayers implements PlayerSource {
    private final Context context;

    public ConnectedPlayers(Context context) {
        this.context = context;
    }

    private record Pad(int id, String name, String[] who) {}

    /** The same passes as ControllerPlayers.assignInOrder, including driver-only pads in pass 1. */
    private List<Pad> pads(PreferenceConfiguration prefs, int first) {
        List<Pad> pads = new ArrayList<>();
        java.util.Map<Long, Integer> counted = new java.util.HashMap<>();
        for (int pass = 0; pass < (first == 1 ? 4 : 3); pass++) {
            if (pass == 1) {
                for (UsbDevice usb : ControllerDeviceClassifier.driverPads(context, prefs, counted)) {
                    int vendor = usb.getVendorId(), product = usb.getProductId();
                    // A receiver alone isn't a player. Only the driver knows when a pad is linked.
                    if (SteamController2026Driver.isPuckDevice(vendor, product)
                            && !UsbDriverService.drivesSteamController(vendor, product)) continue;
                    pads.add(new Pad(~usb.getDeviceId(), UsbForwarding.name(usb),
                            new String[] {ControllerButtonMap.deviceKey(vendor, product, null), ""}));
                }
                continue;
            }
            for (InputDevice device : ControllerPlayers.padsOfPass(pass)) {
                if (pass == 0) counted.merge(((long) device.getVendorId() << 16)
                        | (device.getProductId() & 0xFFFFL), 1, Integer::sum);
                pads.add(new Pad(device.getId(), device.getName(), ControllerPlayers.who(device)));
            }
        }
        if (pads.size() < 2) return Collections.emptyList();
        List<String[]> whos = new ArrayList<>();
        for (Pad pad : pads) whos.add(pad.who);
        List<Pad> ordered = new ArrayList<>();
        for (int place : ControllerPlayers.arrange(whos)) {
            if (ordered.size() == ControllerHandler.MAX_GAMEPADS - first) break;
            ordered.add(pads.get(place));
        }
        return ordered;
    }

    /** The first number the physical controllers can take, from zero. */
    public static int first(PreferenceConfiguration prefs) {
        return ControllerHandler.onscreenOwnsPlayerOne(prefs) ? 1 : 0;
    }

    @Override
    public List<Row> rows() {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        if (!prefs.sendControllers || !prefs.multiController) return Collections.emptyList();
        int first = first(prefs);
        List<Row> rows = new ArrayList<>();
        for (Pad pad : pads(prefs, first)) {
            int number = first + rows.size();
            rows.add(new Row(pad.id, number, pad.name, NightjarInputJni.playersChange(number, first)));
        }
        return rows;
    }

    @Override
    public boolean change(int id) {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        if (!prefs.sendControllers || !prefs.multiController) return false;
        int first = first(prefs);
        List<Pad> pads = pads(prefs, first);
        List<String[]> whos = new ArrayList<>();
        int[] numbers = new int[pads.size()];
        int chosen = -1;
        for (Pad pad : pads) {
            if (pad.id == id) chosen = whos.size();
            numbers[whos.size()] = first + whos.size();
            whos.add(pad.who);
        }
        if (chosen < 0) return false;
        int to = NightjarInputJni.playersChange(first + chosen, first);
        if (to < 0) return false;
        numbers[to - first] = first + chosen;
        numbers[chosen] = to;
        ControllerPlayers.choose(whos, numbers);
        return true;
    }

    @Override
    public void hello(int id) {
        if (id < 0) return; // A USB driver-only controller has no Android vibrator before the stream.
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        InputDevice pad = InputDevice.getDevice(id);
        if (pad == null || !RumblePolicy.allows(prefs.disableRumble)
                || PadRumbleRoute.of(context, pad) == PadRumbleRoute.Way.BLUETOOTH) return;
        RumblePolicy.Feel feel = RumblePolicy.Feel.fromKey(prefs.rumbleFeel);
        int duration = NightjarInputJni.playersHello()[2];
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            RumbleTest.play(pad.getVibratorManager(), null, duration, feel);
        } else {
            RumbleTest.play(pad.getVibrator(), duration, feel);
        }
    }
}
