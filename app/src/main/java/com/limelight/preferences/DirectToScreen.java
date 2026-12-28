/** The values of "Direct to screen": how a finished picture reaches the display. */
package com.limelight.preferences;

public enum DirectToScreen {
    /** PyroWave hands each picture to the screen itself; where that does not work, Android's queue does it. */
    ON("on"),
    /** Low latency and Ultra low latency draw into the picture on screen, which can tear; the others act like {@link #ON}. */
    FASTEST("fastest"),
    /** Every picture goes through Android's queue. */
    OFF("off");

    /** The stored value. */
    public final String value;

    DirectToScreen(String value) {
        this.value = value;
    }

    /** A stored value; anything unknown is On. */
    public static DirectToScreen fromPreference(String stored) {
        for (DirectToScreen choice : values()) {
            if (choice.value.equals(stored)) return choice;
        }
        return ON;
    }
}
