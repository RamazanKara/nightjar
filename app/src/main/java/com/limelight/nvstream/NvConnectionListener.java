package com.limelight.nvstream;

import com.limelight.nvstream.http.LaunchConfirmation;

/**
 * Callback interface receiving stream startup stages, connection lifecycle events, network
 * roaming transitions, and host control notifications.
 */
public interface NvConnectionListener {
    void stageStarting(String stage);
    void stageComplete(String stage);
    void stageFailed(String stage, int portFlags, int errorCode);
    
    void connectionStarted();
    void connectionTerminated(int errorCode);
    void connectionStatusUpdate(int connectionStatus);
    
    void displayMessage(String message);
    void displayTransientMessage(String message);

    /** The stream starts without the 4:4:4 the player chose. */
    default void fullColorLost(String message) { displayTransientMessage(message); }

    /** The player requested a specific Dolby format and the connected stream is using Opus. */
    default void audioPassthroughFallback(String message) { displayTransientMessage(message); }

    /**
     * A resume found that the stream moved to {@code device}; empty when this device may not know its name. Comes
     * before the failed stage, on the connection's thread.
     */
    default void streamMoved(String device) {}

    /** The PC waits for the person playing to let this device in. On a thread of its own, before the next stage. */
    default void joinWaiting() {}

    /** Steam on the PC starts again with the account chosen for this device. As {@link #joinWaiting}. */
    default void steamAccountWaiting() {}

    /** The stream's network went away. On ConnectivityManager's thread. */
    default void streamNetworkLost() {}

    /**
     * A network is back after the stream's was lost. change: MoonBridge.NETWORK_ROAMED (the
     * stream moves onto it), NETWORK_CARRIES_ON or NETWORK_CANNOT_CONTINUE (the connection
     * would only time out); metered: the new network's. On ConnectivityManager's thread.
     */
    default void streamNetworkReturned(int change, boolean metered) {}

    /** An automatic start stopped short of closing another game: nothing failed, whatever follows says so. */
    default void automaticStartStopped() {}

    default void launchConfirmationRequired(LaunchConfirmation confirmation) { confirmation.cancel(); }
    default void launchConfirmationFinished() {}
    default void launchActionCompleted(String message) {}

    void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor);
    void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger);

    void setHdrMode(boolean enabled, byte[] hdrMetadata);

    void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz);

    void setControllerLED(short controllerNumber, byte r, byte g, byte b);

    default void controllerAudio(int kind, byte[] payload) {}
    default void controllerHaptics(short controllerNumber, int sequence, byte[] pcm) {}
    default void cursorShape(byte[] message) {}
    default void cursorPosition(boolean visible, int xNorm, int yNorm, int seq) {}
    /** Automatic mouse mode's host cursor state (MoonBridge.bridgeClCursorState), on the receive thread. */
    default void cursorState(int flags, int xNorm, int yNorm, int clipLeft, int clipTop, int clipRight, int clipBottom,
                             int seq) {}

    /**
     * The host's notice that it holds the video bitrate below the requested one because of the
     * network (state 1 limited, 2 floor), or is back at it (state 0). Bitrates in kbps.
     */
    default void linkNotice(int state, int ceilingKbps, int currentKbps) {}

    /** The host's answer to a 0x553C rate change (MoonBridge.sendRateChange). On the receive thread. */
    default void rateChange(RateChangeResult result) {}

    /**
     * How a screen change (0x555E, MoonBridge.sendScreenChange) ended: its sequence, the wire's reason
     * (0 applied) and the screen whose size the PC's display has now, MoonBridge.SCREEN_CHANGE_NO_PANEL
     * when unknown. On the receive thread.
     */
    default void screenChange(int sequence, int reason, int panel) {}

    /**
     * The host's Stream DVR state (0x554A), as an answer to MoonBridge.sendStreamDvr (same id)
     * or on its own (id 0): state 0 off, 1 armed, 2 recording, 3 saving, 4 unsupported, 5 error,
     * with the wire's reason. On the receive thread.
     */
    default void dvrState(int requestId, int state, int reason, int bufferedSecs, int capacitySecs,
                          int recordingSecs, long quotaUsedBytes, long quotaLimitBytes) {}

    /** The host's result for a saved clip or a stopped recording: outcome 0 saved, 1 refused, 2 failed. */
    default void dvrClip(int requestId, int outcome, int reason, int durationSecs, long fileBytes) {}

    /**
     * The host's Quick Suspend state (0x554B), answering the initial state query or pushed when
     * the PC console or another device pauses or resumes the game (id 0): state 0 unavailable,
     * 1 ready, 2 suspended, 3 resuming, 4 refused, with the wire's reason. On the receive thread.
     */
    default void quickSuspend(int requestId, int state, int reason, int suspendedCount,
                              long suspendedSinceUnixMs) {}

    /**
     * The host's text field notice (0x553B): kind 0 lower, 1 raise, 2 update; inputType in wire
     * order (text, number, decimal, phone, email, url, password, search, multiline); flags 1
     * sensitive, 2 no autocorrect, 4 no autocapitalize, 8 enter action; element the focused
     * element's id (unsigned), the same while it lives, or 0 when the host sent none (a lower, a
     * host before TextInputVersion 2). On the receive thread.
     */
    default void textInput(int kind, int inputType, int flags, int element) {}

    /**
     * The host's text field notice (0x553B) with optional normalized bounding rectangle on the
     * streamed monitor ({@code 0..=65535}, or {@code -1} when absent on lowers, older hosts, or
     * non-monitor captures). Defaults to {@link #textInput(int, int, int, int)}.
     */
    default void textInput(int kind, int inputType, int flags, int element,
                           int left, int top, int right, int bottom) {
        textInput(kind, inputType, flags, element);
    }

    /**
     * Clipboard sync (0x5508): text the host copied, for this device's clipboard. On the receive
     * thread.
     */
    default void clipboardSync(String text) {}

    /** Clipboard sync (0x5508): inline PNG image (and optional companion text) from the host. */
    default void clipboardSyncImage(byte[] png, String companionText) {}

    /** Clipboard sync (0x5508): out-of-band blob reference (KIND_REF = 3) from the host. */
    default void clipboardSyncBlobRef(String id, String mime, long size, String companionText) {}

    /** A host copy clipboard sync refused: MoonBridge.CLIPBOARD_REFUSED_*. On the receive thread. */
    default void clipboardSyncRefused(int reason) {}

    /** The launch curtain changed ({@code CurtainBridge.state()}). On any thread. */
    default void launchCurtainChanged() {}
    default void accessNotice(int seconds) {}
    default void guestsChanged() {}

    /** Couch Party Audio StateSync frame (0x554C). On the control receive thread. */
    default void partyAudio(byte[] payload) {}

    default void setAdaptiveTriggers(short controllerNumber, byte eventFlags, byte typeLeft,
                                     byte typeRight, byte[] left, byte[] right) {}

    /**
     * A Steam Controller haptic output report (id first, 1 to 12 bytes) for the real controller's
     * pads. No driver owns a Steam Controller yet, so nothing advertises the capability.
     */
    default void steamHaptic(short controllerNumber, byte[] report) {}

    /**
     * A Steam Controller settings write: command 0x87 with (register, lo, hi) triples back to
     * back, or 0x8E (load defaults) with none. Unused, like {@link #steamHaptic}.
     */
    default void steamSettings(short controllerNumber, byte command, byte[] triples) {}
}
