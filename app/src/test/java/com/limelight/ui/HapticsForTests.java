package com.limelight.ui;

/** What a view is asked to perform for an interface event on this API level, for tests outside this package. */
public final class HapticsForTests {
    private HapticsForTests() { }

    public static int toggle() {
        return Haptics.constant(Haptics.hapticOf(Haptics.Event.TOGGLE), android.os.Build.VERSION.SDK_INT);
    }
}
