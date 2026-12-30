/** Orders snapshots for one player without holding a monitor across a connection call. */
package com.limelight.binding.input;

import com.limelight.nvstream.NvConnection;

import java.util.ArrayDeque;

final class ControllerDispatch {
    private record Report(short mask, int buttons, byte lt, byte rt, short lx, short ly, short rx, short ry) {}

    // A stalled connection must not accumulate unbounded HID history. Keep recent
    // transitions and always admit the latest full state, including a final release.
    private static final int MAX_PENDING = 16;

    private long admitted;
    private boolean sending;
    private ArrayDeque<Report> pending;

    // The sequence comes from the fusion lock. A caller overtaken before admission must drop
    // its snapshot. Once admitted, only the current sender can write to the connection.
    void send(NvConnection connection, long sequence, short slot, short mask, int buttons,
              byte lt, byte rt, short lx, short ly, short rx, short ry) {
        synchronized (this) {
            if (sequence <= admitted) return;
            admitted = sequence;
            if (sending) {
                // Allocate only on contention. Preserve short button presses and releases.
                if (pending == null) pending = new ArrayDeque<>();
                if (pending.size() == MAX_PENDING) pending.removeFirst();
                pending.addLast(new Report(mask, buttons, lt, rt, lx, ly, rx, ry));
                return;
            }
            sending = true;
        }

        try {
            connection.sendControllerInput(slot, mask, buttons, lt, rt, lx, ly, rx, ry);
            while (true) {
                Report next;
                synchronized (this) {
                    next = pending == null ? null : pending.pollFirst();
                    if (next == null) {
                        sending = false;
                        return;
                    }
                }
                connection.sendControllerInput(slot, next.mask, next.buttons, next.lt, next.rt,
                        next.lx, next.ly, next.rx, next.ry);
            }
        } catch (RuntimeException | Error failure) {
            synchronized (this) {
                sending = false;
                pending = null;
            }
            throw failure;
        }
    }
}
