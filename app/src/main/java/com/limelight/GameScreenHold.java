package com.limelight;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.Window;
import android.view.WindowManager;

import com.limelight.binding.input.ControllerActivity;

/**
 * Keeps the screen on while a stream runs, always or until the player has given no input for the chosen time
 * (nightjar#526). After that the device's own screen timeout or screensaver takes over, and any input holds the screen
 * again: a key, a mouse, a touch, a remote, a controller, but never a gyro. Input may be noted from any thread and costs
 * two field accesses; nothing runs while the screen always stays on.
 */
final class GameScreenHold {
    private final Game game;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final ControllerActivity sticks = new ControllerActivity();
    private final Runnable check = this::check;
    private boolean streaming;
    private volatile long timeoutMs;
    private volatile long lastInputMs;
    private volatile boolean released;

    GameScreenHold(Game game) {
        this.game = game;
    }

    /** The stream shows its picture. */
    void start() {
        streaming = true;
        timeoutMs = game.prefConfig.screenTimeoutMinutes * 60_000L;
        lastInputMs = SystemClock.uptimeMillis();
        hold();
    }

    /** The stream ended: the screen is the device's own again. */
    void stop() {
        streaming = false;
        timeoutMs = 0;
        released = false;
        handler.removeCallbacks(check);
        setHeld(game.getWindow(), false);
        // The window on another display holds the screen by itself for as long as it shows, also through a reconnect.
        if (game.externalPresentation != null) setHeld(game.externalPresentation.getWindow(), true);
    }

    /** Any thread: the player did something. */
    void noteInput() {
        if (timeoutMs == 0) return;
        lastInputMs = SystemClock.uptimeMillis();
        if (released) handler.post(this::holdAgain);
    }

    /** Sticks and triggers count from a clear move: many report small changes while nobody touches them. */
    void noteInput(MotionEvent event) {
        if (timeoutMs == 0) return;
        if (event.isFromSource(InputDevice.SOURCE_JOYSTICK) && !sticks.moved(event)) return;
        noteInput();
    }

    private void hold() {
        released = false;
        setHeld(true);
        handler.removeCallbacks(check);
        if (timeoutMs != 0) handler.postDelayed(check, Math.max(0, lastInputMs + timeoutMs - SystemClock.uptimeMillis()));
    }

    private void holdAgain() {
        if (!streaming || !released) return;
        LimeLog.info("Input again: the stream keeps the screen on");
        hold();
    }

    private void check() {
        // Set before the time is read, so input on another thread meanwhile is seen by one side or the other.
        released = true;
        if (inUseUnseen()) lastInputMs = SystemClock.uptimeMillis();
        if (SystemClock.uptimeMillis() - lastInputMs < timeoutMs) {
            hold();
            return;
        }
        LimeLog.info("No input for " + timeoutMs / 60_000 + " minutes: the device's own screen timeout applies");
        setHeld(false);
    }

    /** Input that sends no event: a stick held at its end, and a device that goes to the PC over USB. */
    private boolean inUseUnseen() {
        return (game.usbForwarding != null && game.usbForwarding.takesInput())
                || (game.controllerHandler != null && game.controllerHandler.holdsInput());
    }

    private void setHeld(boolean held) {
        setHeld(game.getWindow(), held);
        if (game.externalPresentation != null) setHeld(game.externalPresentation.getWindow(), held);
    }

    private static void setHeld(Window window, boolean held) {
        if (window == null) return;
        if (held) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
    }
}
