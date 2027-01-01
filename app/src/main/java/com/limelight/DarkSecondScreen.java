/**
 * Optional blackout overlay for an unused built-in second screen on dual-panel Android devices.
 * Uses {@link DualScreen#secondDisplay} so only a panel of the device itself is ever darkened
 * (never an attached TV or monitor, including handhelds whose lower panel carries
 * {@code FLAG_PRESENTATION}, nightjar#539). Off by default, never active during Dual screen mode,
 * dismissed at once on tap, display removal, backgrounding, or stream end.
 */
package com.limelight;

import android.app.Presentation;
import android.content.Context;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.Display;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;
import android.widget.FrameLayout;

import com.limelight.nvstream.http.NvApp;

final class DarkSecondScreen {
    interface DisplaySource {
        Display find(Context context, int mainDisplayId);
    }

    interface Blackout {
        void show();
        void dismiss();
        void setOnDismissListener(Runnable listener);
        int displayId();
    }

    interface BlackoutFactory {
        Blackout create(Context context, Display display, Runnable onTap);
    }

    private final Game game;
    private final DisplaySource displaySource;
    private final BlackoutFactory factory;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private DisplayManager displayManager;
    private boolean listenerRegistered;
    private Blackout active;
    private int activeDisplayId = Display.INVALID_DISPLAY;
    private boolean dismissedByTap;

    private final DisplayManager.DisplayListener displayListener = new DisplayManager.DisplayListener() {
        @Override
        public void onDisplayAdded(int displayId) {
        }

        @Override
        public void onDisplayRemoved(int displayId) {
            if (active != null && displayId == activeDisplayId) {
                LimeLog.info("Dark second screen: display " + displayId + " removed; dismissing");
                dismiss();
            }
        }

        @Override
        public void onDisplayChanged(int displayId) {
            if (active != null && displayId == activeDisplayId) {
                DisplayManager manager = displayManager;
                Display display = manager != null ? manager.getDisplay(displayId) : null;
                if (display == null || !display.isValid()) {
                    LimeLog.info("Dark second screen: display " + displayId + " is no longer valid; dismissing");
                    dismiss();
                }
            }
        }
    };

    DarkSecondScreen(Game game) {
        this(game, DualScreen::secondDisplay, BlackoutPresentation::new);
    }

    DarkSecondScreen(Game game, DisplaySource displaySource, BlackoutFactory factory) {
        this.game = game;
        this.displaySource = displaySource;
        this.factory = factory;
    }

    /** Shows or dismisses the blackout overlay to match the current stream and lifecycle state. */
    void update() {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post(this::update);
            return;
        }
        if (!shouldShow()) {
            dismiss();
            return;
        }
        int mainDisplayId = mainDisplayId();
        Display second = displaySource.find(game, mainDisplayId);
        if (second == null || second.getDisplayId() == mainDisplayId || !second.isValid()) {
            dismiss();
            return;
        }
        int targetId = second.getDisplayId();
        if (active != null && activeDisplayId == targetId) {
            return;
        }
        dismiss();
        Blackout presentation = factory.create(game, second, this::onTapped);
        active = presentation;
        activeDisplayId = targetId;
        presentation.setOnDismissListener(() -> {
            if (active == presentation) {
                active = null;
                activeDisplayId = Display.INVALID_DISPLAY;
                unregisterDisplayListener();
            }
        });
        registerDisplayListener();
        try {
            presentation.show();
            LimeLog.info("Dark second screen: darkening display " + targetId);
        } catch (WindowManager.InvalidDisplayException | SecurityException | IllegalArgumentException e) {
            LimeLog.warning("Dark second screen: could not darken display " + targetId + ": " + e);
            if (active == presentation) {
                presentation.setOnDismissListener(null);
                active = null;
                activeDisplayId = Display.INVALID_DISPLAY;
                unregisterDisplayListener();
            }
        }
    }

    /** Dismisses the blackout overlay immediately if showing. */
    void dismiss() {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post(this::dismiss);
            return;
        }
        unregisterDisplayListener();
        Blackout current = active;
        active = null;
        activeDisplayId = Display.INVALID_DISPLAY;
        if (current != null) {
            current.setOnDismissListener(null);
            try {
                current.dismiss();
            } catch (RuntimeException ignored) {
                // Display or window may already be gone during teardown.
            }
        }
    }

    /** Tears down the overlay and any pending main-thread callbacks when the activity is destroyed. */
    void release() {
        mainHandler.removeCallbacksAndMessages(null);
        dismiss();
    }

    boolean isShowing() {
        return active != null;
    }

    boolean isDismissedByTap() {
        return dismissedByTap;
    }

    int activeDisplayId() {
        return activeDisplayId;
    }

    private void onTapped() {
        LimeLog.info("Dark second screen: tapped to restore display " + activeDisplayId);
        dismissedByTap = true;
        dismiss();
    }

    private boolean shouldShow() {
        if (dismissedByTap || game.prefConfig == null || !game.prefConfig.darkenSecondScreen) {
            return false;
        }
        if (game.prefConfig.dualScreen || game.dualScreenStarted || DualScreen.isSecond(game.getIntent())) {
            return false;
        }
        if (game instanceof GameSplitSide || SplitScreen.isSide(game.getIntent())) {
            return false;
        }
        if (game.externalPresentation != null) {
            return false;
        }
        if (game.app == null || game.app.getRole() == NvApp.Role.INPUT_ONLY || game.app.isControlAction()) {
            return false;
        }
        if (!game.connected || !game.foreground || game.isFinishing() || game.isDestroyed()) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && game.isInPictureInPictureMode()) {
            return false;
        }
        return true;
    }

    private int mainDisplayId() {
        if (game.videoOutput != null) {
            Display display = game.videoOutput.getVideoDisplay();
            if (display != null) {
                return display.getDisplayId();
            }
        }
        Display fallback = game.getWindowManager() != null ? game.getWindowManager().getDefaultDisplay() : null;
        return fallback != null ? fallback.getDisplayId() : Display.DEFAULT_DISPLAY;
    }

    private void registerDisplayListener() {
        if (listenerRegistered) {
            return;
        }
        if (displayManager == null) {
            displayManager = (DisplayManager) game.getSystemService(Context.DISPLAY_SERVICE);
        }
        if (displayManager != null) {
            displayManager.registerDisplayListener(displayListener, mainHandler);
            listenerRegistered = true;
        }
    }

    private void unregisterDisplayListener() {
        if (!listenerRegistered) {
            return;
        }
        listenerRegistered = false;
        if (displayManager != null) {
            try {
                displayManager.unregisterDisplayListener(displayListener);
            } catch (RuntimeException ignored) {
                // Already unregistered or system shutting down.
            }
        }
    }

    /** Full-screen black, non-focusable presentation that dismisses on tap. */
    static final class BlackoutPresentation extends Presentation implements Blackout {
        private final FrameLayout root;

        BlackoutPresentation(Context context, Display display, Runnable onTap) {
            super(context, display);
            setCanceledOnTouchOutside(false);
            root = new FrameLayout(getContext());
            root.setBackgroundColor(Color.BLACK);
            root.setClickable(true);
            root.setContentDescription(context.getString(R.string.dark_second_screen_restore));
            root.setOnClickListener(v -> onTap.run());
        }

        View rootView() {
            return root;
        }

        @Override
        protected void onCreate(Bundle savedInstanceState) {
            super.onCreate(savedInstanceState);
            Window window = getWindow();
            if (window != null) {
                window.setBackgroundDrawable(new ColorDrawable(Color.BLACK));
                window.setStatusBarColor(Color.BLACK);
                window.setNavigationBarColor(Color.BLACK);
                window.addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN
                        | WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    WindowManager.LayoutParams params = window.getAttributes();
                    params.layoutInDisplayCutoutMode =
                            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
                    window.setAttributes(params);
                }
                window.getDecorView().setSystemUiVisibility(
                        View.SYSTEM_UI_FLAG_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
            }
            setContentView(root);
        }

        @Override
        public void setOnDismissListener(Runnable listener) {
            setOnDismissListener(listener == null ? null : ignored -> listener.run());
        }

        @Override
        public int displayId() {
            return getDisplay().getDisplayId();
        }
    }
}
