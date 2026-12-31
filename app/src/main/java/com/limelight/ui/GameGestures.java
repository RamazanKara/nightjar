package com.limelight.ui;

/**
 * Callback interface for stream gesture actions such as toggling the soft keyboard, and for controller mouse moves.
 */
public interface GameGestures {
    void toggleKeyboard();
    /** UI thread: the controller mouse sent a relative move. */
    void onControllerMouseMove(int dx, int dy);
    /**
     * UI thread: the lines of the picture the controller mouse crosses, which its speed follows; 0 unless the PC's
     * cursor is known to go along with it, as the stick may turn a game's view then.
     */
    int controllerMouseLines();
    /** Any thread: the player used a controller Nightjar reads itself, unseen by Android. Never for its gyro. */
    default void onControllerInput() { }
}
