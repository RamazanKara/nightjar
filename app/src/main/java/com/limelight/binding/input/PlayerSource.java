package com.limelight.binding.input;

import java.util.List;

/** The connected controllers as players, and what the list of them can do: a stream's, or before one. */
public interface PlayerSource {
    /** A controller in the list, Player 1 on top. */
    final class Row {
        /** The same while the controller is connected, whatever its number. */
        public final int id;
        /** From 0. */
        public final int player;
        public final String name;
        /** The number a press gives it, from 0, and the controller there takes its own; -1 for Player 1, who is only named. */
        public final int to;

        public Row(int id, int player, String name, int to) {
            this.id = id;
            this.player = player;
            this.name = name;
            this.to = to;
        }
    }

    /** Empty while there is nobody to change with. */
    List<Row> rows();

    /** True only when this controller changed places as its row says. */
    boolean change(int id);

    /** This controller vibrates for a moment, and no other. */
    void hello(int id);
}
