package com.limelight.binding.usb;

import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbInterface;
import android.view.InputDevice;

import com.limelight.LimeLog;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.jni.NightjarInputJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.function.Function;

/**
 * What the USB devices plugged in here are, who asks to use one on the PC and how its row in the list reads: nightjar-policy's
 * {@code usb_devices} decides, for desktop Nightjar too. This class carries what Android knows there and the answers back.
 */
public final class UsbTable {
    // The model's own times.
    /** A question that has just come up, or whose window has just changed its shape, takes no press before this. */
    public static final long CARD_STILL_MS = 500;
    /** How long it stays over a stream before it closes with nothing decided. */
    public static final long CARD_IN_STREAM_MS = 15_000;
    /** How long a device has to stay plugged in before it is asked about: some wheels come back as another model. */
    public static final long SETTLED_MS = 1_500;

    public enum Kind {
        WHEEL, PEDALS, STICK, THROTTLE, TABLET, SECURITY_KEY, DRIVE, CAMERA, SOUND, CONTROLLER, KEYBOARD, MOUSE, RECEIVER, NETWORK, HUB,
        OTHER
    }

    /** How a device gets to the PC: asked about, by hand, through the stream already, behind "…" only, or never. */
    public enum Way { ASK, LIST, STREAM, BEHIND, STAYS }

    /** Where a device stands with the PC now. */
    public enum Stand { HERE, ON_ITS_WAY, ON_PC, WAITING, FAILED }

    public enum State { COMES_ALONG, COMES_ONCE, STAYS_HERE, IN_STREAM, ON_ITS_WAY, ON_PC, WAITING, FAILED }

    /** How a state line reads: what runs on the PC in full ink, what stays here muted, what needs a look warm. */
    public enum Weight { QUIET, FULL, WARN }

    /** What a row's one button does. {@code USE} also tries again. */
    public enum Act { USE, GIVE_BACK, KEEP }

    /** One device plugged in here, as the list shows it. */
    public static final class Row {
        public final UsbDevice device;
        public final Kind kind;
        public final Way way;
        /** Not translated. */
        public final String name;
        /** Its model, by which the answers are kept. */
        public final String key;
        public final State state;
        public final Weight weight;
        /** Null where the row itself offers nothing. */
        public final Act act;
        /** "Use on PC" keeps for this model from then on. */
        public final boolean remembers;
        /** "…" offers to bring it along by itself. */
        public final boolean mayComeAlong;
        /** This device loses what it is used with while the PC has it. */
        public final boolean stopsHere;
        /** Gets the question when it is plugged in. */
        public final boolean asks;

        private Row(UsbDevice device, JSONObject told) throws JSONException {
            this.device = device;
            kind = Kind.valueOf(word(told, "kind"));
            way = Way.valueOf(word(told, "way"));
            name = told.getString("name");
            key = told.getString("key");
            state = State.valueOf(word(told, "state"));
            weight = Weight.valueOf(word(told, "weight"));
            act = told.isNull("act") ? null : Act.valueOf(word(told, "act"));
            remembers = told.getBoolean("remembers");
            mayComeAlong = told.getBoolean("may_come_along");
            stopsHere = told.getBoolean("stops_here");
            asks = told.getBoolean("asks");
        }

        private static String word(JSONObject told, String key) throws JSONException {
            return told.getString(key).toUpperCase(Locale.ROOT);
        }
    }

    private UsbTable() {
    }

    /**
     * The rows of {@code devices}, in order. {@code ask} is "Ask about USB devices", {@code pc} the PC's state as it names it or
     * null, {@code playing} whether this is a stream's list. Empty where the engine is missing or its answer cannot be read.
     */
    public static List<Row> rows(List<UsbDevice> devices, UsbAnswers answers, Function<UsbDevice, Stand> stand, boolean ask, String pc,
                                 boolean playing) {
        List<Row> rows = new ArrayList<>();
        if (devices.isEmpty()) return rows;
        try {
            JSONArray asked = new JSONArray();
            for (UsbDevice device : devices) {
                String key = UsbForwarding.autoKey(device);
                asked.put(facts(device).put("stand", stand.apply(device).name().toLowerCase(Locale.ROOT))
                        .put("answers", new JSONObject().put("along", answers.along(key)).put("once", answers.once(key))
                                .put("keep", answers.keep(key))));
            }
            JSONObject request = new JSONObject().put("devices", asked).put("ask", ask).put("playing", playing);
            if (pc != null) request.put("pc", pc);
            JSONArray told = new JSONArray(NightjarInputJni.usbDevicesCall(request.toString()));
            for (int i = 0; i < told.length(); i++) {
                JSONObject row = told.getJSONObject(i);
                if (row.getBoolean("listed")) rows.add(new Row(devices.get(i), row));
            }
        } catch (JSONException | IllegalArgumentException | LinkageError e) {
            LimeLog.severe("USB: the devices' kinds could not be read: " + e);
            rows.clear();
        }
        return rows;
    }

    /** What Android tells of a device without opening it. */
    static JSONObject facts(UsbDevice device) throws JSONException {
        JSONArray interfaces = new JSONArray();
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            UsbInterface part = device.getInterface(i);
            interfaces.put(new JSONArray().put(part.getInterfaceClass()).put(part.getInterfaceSubclass()).put(part.getInterfaceProtocol()));
        }
        boolean gamepad = UsbDriverService.drives(device), pen = false;
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice input = InputDevice.getDevice(id);
            if (input == null || input.getVendorId() != device.getVendorId() || input.getProductId() != device.getProductId()) continue;
            gamepad |= input.supportsSource(InputDevice.SOURCE_GAMEPAD) || input.supportsSource(InputDevice.SOURCE_JOYSTICK);
            pen |= input.supportsSource(InputDevice.SOURCE_STYLUS);
        }
        String product = device.getProductName();
        boolean named = product != null && !product.trim().isEmpty();
        return new JSONObject().put("vid", device.getVendorId()).put("pid", device.getProductId())
                .put("name", named ? UsbForwarding.displayName(device) : "").put("device_class", device.getDeviceClass())
                .put("interfaces", interfaces).put("gamepad", gamepad).put("pen", pen);
    }
}
