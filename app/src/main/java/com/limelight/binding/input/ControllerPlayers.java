package com.limelight.binding.input;

import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.content.Context;
import android.view.InputDevice;

import com.limelight.LimeLog;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

/**
 * Who is Player 1 in a stream: two controllers change their numbers while it runs, and one that drops out comes back
 * to its own. The order itself is nightjar-policy's {@code player_order}, the whole app's until it is closed.
 *
 * <p>The built-in and on-screen controls share the first number and stay there, whichever controller has it.
 */
final class ControllerPlayers implements PlayerSource {
    private final ControllerHandler handler;
    private final Map<Integer, String> usbNames = new HashMap<>();

    ControllerPlayers(ControllerHandler handler) {
        this.handler = handler;
    }

    /** {model, unit} of a controller, as the order knows it. */
    static String[] who(InputDevice device) {
        return new String[] {ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), device.getName()),
                device.getDescriptor()};
    }

    private static String[] who(ControllerHandler.GenericControllerContext pad) {
        if (pad instanceof ControllerHandler.InputDeviceContext) {
            InputDevice device = ((ControllerHandler.InputDeviceContext) pad).inputDevice;
            if (device != null) return who(device);
        }
        // One the USB driver runs says only its model here, while Android lists it with more before the stream.
        return new String[] {ControllerButtonMap.deviceKey(pad.vendorId, pad.productId, null), ""};
    }

    static int[] arrange(List<String[]> whos) {
        int[] places = NightjarInputJni.playersArrange(column(whos, 0), column(whos, 1));
        if (places != null && places.length == whos.size()) return places;
        int[] asTheyAre = new int[whos.size()];
        for (int i = 0; i < asTheyAre.length; i++) asTheyAre[i] = i;
        return asTheyAre;
    }

    static void choose(List<String[]> whos, int[] numbers) {
        NightjarInputJni.playersChoose(column(whos, 0), column(whos, 1), numbers);
    }

    private static String[] column(List<String[]> whos, int column) {
        String[] out = new String[whos.size()];
        for (int i = 0; i < out.length; i++) out[i] = whos.get(i)[column];
        return out;
    }

    /** The devices in the order the player chose; as they are until then. */
    static List<InputDevice> inChosenOrder(List<InputDevice> devices) {
        if (devices.size() < 2 || !NightjarInputJni.playersChosen()) return devices;
        List<String[]> whos = new ArrayList<>();
        for (InputDevice device : devices) whos.add(who(device));
        List<InputDevice> out = new ArrayList<>();
        for (int place : arrange(whos)) out.add(devices.get(place));
        return out;
    }

    /** Android's controllers that get a number of their own in this launch pass, in its order. */
    static List<InputDevice> padsOfPass(int pass) {
        List<InputDevice> out = new ArrayList<>();
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (!ControllerDeviceClassifier.isPlayerPad(device) || !ControllerHandler.padsOfThisProcess.test(id)
                    || ControllerDeviceClassifier.looksLikeRemote(device)) continue;
            boolean sticks = ControllerDeviceClassifier.hasJoystickAxes(device);
            if (NightjarInputJni.launchPassForInputDevice(ControllerDeviceClassifier.isExternal(device), sticks) != pass) continue;
            // The buttons of a pad whose sticks are a device of their own share its number.
            if (!sticks && (ControllerDeviceClassifier.isAssociatedJoystick(device, InputDevice.getDevice(id + 1))
                    || ControllerDeviceClassifier.isAssociatedJoystick(device, InputDevice.getDevice(id - 1)))) continue;
            out.add(device);
        }
        // Two Joy-Cons are one controller, as in ControllerDeviceClassifier's count.
        java.util.Map<Integer, JoyConPairing.Side> sides = new java.util.HashMap<>();
        for (InputDevice pad : out) {
            JoyConPairing.Side side = JoyConPairing.sideFor(pad.getVendorId(), pad.getProductId());
            if (side != null) sides.put(pad.getId(), side);
        }
        if (!sides.isEmpty()) {
            JoyConPairing pairing = new JoyConPairing();
            pairing.update(sides);
            out.removeIf(pad -> sides.get(pad.getId()) == JoyConPairing.Side.RIGHT && pairing.isPaired(pad.getId()));
        }
        return out;
    }

    /** At the start every pad gets its number as the player put them, without gaps. */
    void assignInOrder() {
        if (!handler.prefConfig.multiController) return;
        List<String[]> whos = new ArrayList<>();
        List<Runnable> assign = new ArrayList<>();
        // The passes of ControllerSlotRouter.prepareInputDevices; built-in sticks are a player only beside on-screen controls.
        for (int pass = 0; pass < (handler.onscreenOwnPlayerSession ? 4 : 3); pass++) {
            if (pass == 1) {
                for (ControllerHandler.UsbDeviceContext pad : handler.usbDeviceContexts.values()) {
                    whos.add(who(pad));
                    assign.add(() -> handler.assignControllerNumberIfNeeded(pad));
                }
                continue;
            }
            for (InputDevice device : padsOfPass(pass)) {
                whos.add(who(device));
                assign.add(() -> handler.slots.prepareInputDevice(device.getId()));
            }
        }
        for (int place : arrange(whos)) assign.get(place).run();
    }

    /** The number this pad had before it dropped out, if the player chose the order and it is free; else -1. */
    int seat(ControllerHandler.GenericControllerContext pad) {
        if (!handler.prefConfig.multiController || !NightjarInputJni.playersChosen()) return -1;
        String[] who = who(pad);
        return NightjarInputJni.playersSeat(who[0], who[1], handler.currentControllers & 0xFFFF);
    }

    /** The pad that holds each number, by number: of several on one, such as two Joy-Cons, the one it is reserved for. */
    private TreeMap<Short, ControllerHandler.GenericControllerContext> holders() {
        TreeMap<Short, ControllerHandler.GenericControllerContext> out = new TreeMap<>();
        if (handler.stopped || !handler.prefConfig.sendControllers || !handler.prefConfig.multiController) return out;
        for (ControllerHandler.InputDeviceContext pad : handler.inputDeviceContexts.valuesSnapshot()) {
            if (pad.assignedControllerNumber && pad.reservedControllerNumber) out.put(pad.controllerNumber, pad);
        }
        for (ControllerHandler.UsbDeviceContext pad : handler.usbDeviceContexts.valuesSnapshot()) {
            if (pad.assignedControllerNumber && pad.reservedControllerNumber) out.put(pad.controllerNumber, pad);
        }
        return out;
    }

    private static int id(ControllerHandler.GenericControllerContext pad) {
        return pad instanceof ControllerHandler.UsbDeviceContext ? ~pad.id : pad.id;
    }

    private String name(ControllerHandler.GenericControllerContext pad) {
        if (pad instanceof ControllerHandler.InputDeviceContext) return ((ControllerHandler.InputDeviceContext) pad).name;
        return usbNames.computeIfAbsent(pad.id, unused -> {
            UsbManager usb = (UsbManager) handler.activityContext.getSystemService(Context.USB_SERVICE);
            if (usb != null) {
                for (UsbDevice device : usb.getDeviceList().values()) {
                    if (device.getVendorId() == pad.vendorId && device.getProductId() == pad.productId) {
                        return UsbForwarding.name(device);
                    }
                }
            }
            return String.format(java.util.Locale.ROOT, "USB %04x:%04x", pad.vendorId & 0xFFFF, pad.productId & 0xFFFF);
        });
    }

    @Override
    public List<Row> rows() {
        TreeMap<Short, ControllerHandler.GenericControllerContext> holders = holders();
        if (holders.size() < 2) return Collections.emptyList();
        List<Row> rows = new ArrayList<>();
        for (Map.Entry<Short, ControllerHandler.GenericControllerContext> entry : holders.entrySet()) {
            int to = NightjarInputJni.playersChange(entry.getKey(), handler.deviceFallbackSlot);
            rows.add(new Row(id(entry.getValue()), entry.getKey(), name(entry.getValue()), to));
        }
        return rows;
    }

    private ControllerHandler.GenericControllerContext find(Iterable<ControllerHandler.GenericControllerContext> pads, int id) {
        for (ControllerHandler.GenericControllerContext pad : pads) if (id(pad) == id) return pad;
        return null;
    }

    // Everything that moves along with this number: not the built-in controls, which stay with Player 1.
    private List<ControllerHandler.GenericControllerContext> padsOn(int number) {
        List<ControllerHandler.GenericControllerContext> out = new ArrayList<>();
        for (ControllerHandler.InputDeviceContext pad : handler.inputDeviceContexts.valuesSnapshot()) {
            if (pad.assignedControllerNumber && pad.controllerNumber == number
                    && (pad.external || handler.onscreenOwnPlayerSession)) out.add(pad);
        }
        for (ControllerHandler.UsbDeviceContext pad : handler.usbDeviceContexts.valuesSnapshot()) {
            if (pad.assignedControllerNumber && pad.controllerNumber == number) out.add(pad);
        }
        return out;
    }

    @Override
    public void hello(int id) {
        ControllerHandler.GenericControllerContext pad = find(holders().values(), id);
        if (pad == null) return;
        int[] hello = NightjarInputJni.playersHello();
        handler.rumble.sayHello(padsOn(pad.controllerNumber), (short) hello[1], hello[2]);
    }

    /** What the PC makes of the pads on a number: {type, capabilities}, null without one that was announced. */
    private int[] kind(List<ControllerHandler.GenericControllerContext> pads, boolean moved) {
        for (ControllerHandler.GenericControllerContext pad : pads) {
            if (pad instanceof ControllerHandler.UsbDeviceContext) {
                ControllerHandler.UsbDeviceContext usb = (ControllerHandler.UsbDeviceContext) pad;
                return new int[] {usb.arrivalType(), usb.capabilities()};
            }
            ControllerHandler.InputDeviceContext context = (ControllerHandler.InputDeviceContext) pad;
            if (moved && context.inputDevice != null) return handler.lifecycle.describeInputDevice(context);
            return new int[] {context.reportedType, context.reportedCapabilities};
        }
        return null;
    }

    private static boolean sameKind(int[] a, int[] b) {
        int seen = MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_TOUCHPAD;
        return a != null && b != null && a[0] == b[0] && (a[1] & seen) == (b[1] & seen);
    }

    /**
     * On the main thread. The PC first hears that nothing is held on either number, then each number's new controller,
     * one after the other, so a game never sees both gone at once.
     */
    @Override
    public boolean change(int id) {
        synchronized (handler) {
            TreeMap<Short, ControllerHandler.GenericControllerContext> holders = holders();
            ControllerHandler.GenericControllerContext chosen = find(holders.values(), id);
            if (chosen == null || holders.size() < 2) return false;
            short from = chosen.controllerNumber;
            short to = (short) NightjarInputJni.playersChange(from, handler.deviceFallbackSlot);
            if (to < 0) return false;
            LimeLog.info("Controllers " + from + " and " + to + " change places");

            List<ControllerHandler.GenericControllerContext> ours = padsOn(from), theirs = padsOn(to);
            int[] oursKind = kind(ours, false), theirsKind = kind(theirs, false);
            boolean litFrom = handler.usb.lit(from), litTo = handler.usb.lit(to);
            short[][] levels = {handler.rumble.still(from), handler.rumble.still(to)};
            for (short number : new short[] {from, to}) handler.usb.still(number);
            for (List<ControllerHandler.GenericControllerContext> pads : java.util.Arrays.asList(ours, theirs)) {
                for (ControllerHandler.GenericControllerContext pad : pads) {
                    if (pad instanceof ControllerHandler.UsbDeviceContext usb) usb.changingPlayer = true;
                    handler.motion.letGo(pad);
                    handler.gamepad.letGo(pad);
                }
            }
            if (from == 0 || to == 0) handler.steamPadTouchX = Float.NaN;
            handler.slots.exchange(ours, from, theirs, to);

            handler.usb.exchangeCompanions(from, to);
            announce(from, theirs, sameKind(oursKind, kind(theirs, true)), levels[0]);
            announce(to, ours, sameKind(theirsKind, kind(ours, true)), levels[1]);
            handler.usb.giveBack(from, to, litFrom, litTo);
            remember();
            handler.notifySlotTopologyChanged();
            return true;
        }
    }

    /** The number's new controller goes to the PC, and takes over what the PC asked of the number. */
    private void announce(short number, List<ControllerHandler.GenericControllerContext> pads, boolean same, short[] levels) {
        boolean live = handler.connectionStarted && handler.conn.canSendControllerInput();
        short mask = handler.getActiveControllerMask();
        // A PC that keeps the controller it made for a number has to take it away first when the new one is another kind.
        if (live && (pads.isEmpty() || (!same && handler.conn.playersNeedUnplug()))) {
            handler.gamepad.sendNeutral(number, (short) (mask & ~(1 << number)));
        }
        if (!same) {
            handler.motion.forget(number);
            handler.usb.forget(number);
        }
        if (pads.isEmpty()) return;
        if (live) {
            for (ControllerHandler.GenericControllerContext pad : pads) pad.sendControllerArrival();
            handler.sendControllerInputPacket(pads.get(0));
        }
        for (ControllerHandler.GenericControllerContext pad : pads) {
            if (pad instanceof ControllerHandler.UsbDeviceContext usb) usb.changingPlayer = false;
        }
        handler.motion.askAgain(number);
        if (same) handler.rumble.play(number, levels);
    }

    private void remember() {
        TreeMap<Short, ControllerHandler.GenericControllerContext> holders = holders();
        List<String[]> whos = new ArrayList<>();
        int[] numbers = new int[holders.size()];
        for (Map.Entry<Short, ControllerHandler.GenericControllerContext> entry : holders.entrySet()) {
            numbers[whos.size()] = entry.getKey();
            whos.add(who(entry.getValue()));
        }
        choose(whos, numbers);
    }
}
