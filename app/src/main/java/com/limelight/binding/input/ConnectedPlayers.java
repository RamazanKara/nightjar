package com.limelight.binding.input;

import android.content.Context;
import android.os.Build;
import android.view.InputDevice;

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

    // From Player 1 on.
    private static List<InputDevice> pads(boolean builtIn) {
        List<InputDevice> pads = new ArrayList<>();
        for (int pass = 0; pass < (builtIn ? 4 : 3); pass++) {
            if (pass != 1) pads.addAll(ControllerPlayers.padsOfPass(pass));
        }
        // Two Joy-Cons are one controller, as in ControllerDeviceClassifier's count.
        java.util.Map<Integer, JoyConPairing.Side> sides = new java.util.HashMap<>();
        for (InputDevice pad : pads) {
            JoyConPairing.Side side = JoyConPairing.sideFor(pad.getVendorId(), pad.getProductId());
            if (side != null) sides.put(pad.getId(), side);
        }
        if (!sides.isEmpty()) {
            JoyConPairing pairing = new JoyConPairing();
            pairing.update(sides);
            pads.removeIf(pad -> sides.get(pad.getId()) == JoyConPairing.Side.RIGHT && pairing.isPaired(pad.getId()));
        }
        return ControllerPlayers.inChosenOrder(pads);
    }

    @Override
    public List<Row> rows() {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        if (!prefs.sendControllers || !prefs.multiController) return Collections.emptyList();
        boolean onscreenFirst = ControllerHandler.onscreenOwnsPlayerOne(prefs);
        List<InputDevice> pads = pads(onscreenFirst);
        int first = onscreenFirst ? 1 : 0;
        int count = Math.min(pads.size(), ControllerHandler.MAX_GAMEPADS - first);
        if (count < 2) return Collections.emptyList();
        int taken = ((1 << count) - 1) << first;
        List<Row> rows = new ArrayList<>();
        for (int i = 0; i < count; i++) {
            InputDevice pad = pads.get(i);
            rows.add(new Row(pad.getId(), first + i, pad.getName(), NightjarInputJni.playersChange(taken, first + i, first)));
        }
        return rows;
    }

    @Override
    public void change(int id) {
        List<Row> rows = rows();
        List<String[]> whos = new ArrayList<>();
        int[] numbers = new int[rows.size()];
        Row chosen = null;
        for (Row row : rows) if (row.id == id) chosen = row;
        if (chosen == null) return;
        for (Row row : rows) {
            InputDevice pad = InputDevice.getDevice(row.id);
            if (pad == null) return;
            numbers[whos.size()] = row == chosen ? chosen.to : row.player == chosen.to ? chosen.player : row.player;
            whos.add(ControllerPlayers.who(pad));
        }
        ControllerPlayers.choose(whos, numbers);
    }

    @Override
    public void hello(int id) {
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(context);
        InputDevice pad = InputDevice.getDevice(id);
        if (pad == null || !RumblePolicy.allows(prefs.disableRumble)) return;
        RumblePolicy.Feel feel = RumblePolicy.Feel.fromKey(prefs.rumbleFeel);
        int duration = NightjarInputJni.playersHello()[2];
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            RumbleTest.play(pad.getVibratorManager(), null, duration, feel);
        } else {
            RumbleTest.play(pad.getVibrator(), duration, feel);
        }
    }
}
