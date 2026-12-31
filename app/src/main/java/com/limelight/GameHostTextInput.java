package com.limelight;

import android.content.Context;
import android.content.res.Configuration;
import android.os.Build;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowInsets;
import android.view.inputmethod.InputMethodManager;
import android.view.inputmethod.InputMethodSubtype;
import android.widget.Toast;

import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.binding.input.KeyboardLayoutTag;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.HostKeyboard;
import com.limelight.ui.HostTextField;

/**
 * Host text-field notices (0x553B), keyboard layout reporting (0x553E), and the soft keyboard's
 * visibility, insets and stream pan for {@link GameKeyboardInput}.
 */
final class GameHostTextInput {
    // Longer than any keyboard takes to slide in.
    static final long KEYBOARD_REFUSED_AFTER_MS = 1000;

    private final Game game;
    private final HostKeyboard hostKeyboard;
    private final GameKeyboardInput owner;
    private final Runnable keyboardRefused = this::explainRefusedKeyboard;
    // How much of the window's bottom the soft keyboard covers, from the last inset dispatch.
    private int keyboardInsetBottom;
    // Tracks whether the IME was reported visible so hiding it revokes StreamView's InputConnection.
    private boolean imeWasVisible;
    // A single press that may still become a tap on the focused field, where it began on the screen.
    private boolean mayTap;
    private float pressX, pressY;
    // That press is still down, and its finger has left it further than a tap goes.
    private boolean pressed, dragged;
    // Where that press is on the PC's picture (NaN when it moves the PC's pointer instead), and that a
    // field was told of under it which opens its keyboard only if the finger lifts without a drag.
    private float pressPictureX, pressPictureY;
    private boolean fieldWaits;
    // The field tapped last while its keyboard was closed (HostKeyboard.tapped), or 0.
    private long tappedField;
    // What the focused field types, also while the stream menu or another keyboard is open, or null.
    private HostTextField focusedField;
    private final Runnable openTapped = this::openTappedField;
    // The layout last reported to the host this connection, or null.
    private String reportedKeyboardLayout;

    GameHostTextInput(Game game, HostKeyboard hostKeyboard, GameKeyboardInput owner) {
        this.game = game;
        this.hostKeyboard = hostKeyboard;
        this.owner = owner;
    }

    // Asks a host that announces text field notices (0x553B) to say when a text field gains or loses
    // focus, so the soft keyboard follows it (setting "Keyboard follows text fields"), and reports
    // the keyboard layout to a host that takes it (0x553E).
    void requestTextInput() {
        reportedKeyboardLayout = null;
        imeWasVisible = false;
        hostKeyboard.reset();
        focusedField = null;
        forgetTap();
        updateKeyboardPan();
        game.streamView.setTextInputEnabled(false);
        game.streamView.setHostTextField(null);
        reportKeyboardLayout();
        if (game.conn == null || !game.conn.canSendInput() || !game.prefConfig.keyboardFollowsTextFields ||
                !MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_TEXT_INPUT)) {
            return;
        }
        if (!MoonBridge.sendTextInputRequest(true)) {
            LimeLog.warning("Could not ask the host for text field notices");
        }
    }

    void reportKeyboardLayout() {
        if (!game.connected || game.conn == null ||
                !MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_KEYBOARD_LAYOUT)) {
            return;
        }
        String tag = currentKeyboardLayout();
        if (tag == null || tag.equals(reportedKeyboardLayout)) return;
        if (MoonBridge.sendKeyboardLayout(tag)) {
            reportedKeyboardLayout = tag;
            LimeLog.info("Reported keyboard layout " + tag);
        } else {
            LimeLog.warning("Could not report keyboard layout " + tag);
        }
    }

    // Apps cannot read a hardware keyboard's layout; the IME's subtype says which layout it uses
    // for physical keyboards (Android 14+), else which language it types.
    private String currentKeyboardLayout() {
        InputMethodManager inputManager = (InputMethodManager) game.getSystemService(Context.INPUT_METHOD_SERVICE);
        InputMethodSubtype subtype = inputManager != null ? inputManager.getCurrentInputMethodSubtype() : null;
        if (subtype == null) return null;
        String hint = null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            android.icu.util.ULocale locale = subtype.getPhysicalKeyboardHintLanguageTag();
            if (locale != null) hint = locale.toLanguageTag();
        }
        String language = subtype.getLanguageTag();
        return KeyboardLayoutTag.pick(hint, language, subtype.getLocale());
    }

    // An attached hardware keyboard types itself; the soft keyboard must not take its place.
    boolean hasHardwareKeyboard() {
        Configuration config = game.getResources().getConfiguration();
        return config.keyboard == Configuration.KEYBOARD_QWERTY &&
                config.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO;
    }

    boolean isSystemKeyboardVisible() {
        if (game.streamView == null) return false;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsets insets = game.streamView.getRootWindowInsets();
            return insets != null && insets.isVisible(WindowInsets.Type.ime());
        }
        if (game.legacyKeyboard != null) return game.legacyKeyboard.visible();
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(game.streamView);
        return insets != null && insets.isVisible(WindowInsetsCompat.Type.ime());
    }

    // The host's text field notice, on the UI thread: a raise or an update (the focus moved to
    // another field) types the keyboard for the field, and opens it right after the user's own
    // tap, click or key on the stream unless they closed it for this field (the host's element id,
    // 0 from a host that sends none); a field that only moved needs a tap on it. A lower hides only
    // a keyboard the host opened. The keyboard the user opened stays open.
    void onHostTextField(int kind, int inputType, int flags, int element,
                         int left, int top, int right, int bottom) {
        if (game.isFinishing() || game.streamView == null) return;
        if (kind == HostTextField.KIND_LOWER) {
            LimeLog.info("Host text field lost focus");
            focusedField = null;
            fieldWaits = false;
            game.streamView.setHostTextField(null);
            if (hostKeyboard.onLower()) hideSystemKeyboard();
            return;
        }
        if (kind != HostTextField.KIND_RAISE && kind != HostTextField.KIND_UPDATE) return;
        LimeLog.info("Host text field focused: type " + inputType + ", flags " + flags +
                ", element " + Integer.toHexString(element));
        float fieldTop = HostKeyboard.fieldTopFraction(left, top, right, bottom);
        float fieldBottom = HostKeyboard.fieldBottomFraction(left, top, right, bottom);
        if (!Float.isNaN(fieldBottom) && game.desktopGestures != null &&
                game.desktopGestures.viewport().isTransformed()) {
            int streamHeight = game.streamView.getHeight();
            if (streamHeight > 0) {
                com.limelight.ui.DesktopViewport vp = game.desktopGestures.viewport();
                if (!Float.isNaN(fieldTop)) {
                    fieldTop = (vp.y() + fieldTop * streamHeight * vp.scale()) / streamHeight;
                }
                fieldBottom = (vp.y() + fieldBottom * streamHeight * vp.scale()) / streamHeight;
            }
        }
        hostKeyboard.onFocus(element, fieldTop, fieldBottom, SystemClock.uptimeMillis());
        hostKeyboard.onFieldRect(left, top, right, bottom);
        focusedField = new HostTextField(inputType, flags);
        boolean waited = fieldWaits;
        fieldWaits = false;
        reportKeyboardLayout();
        if (!mayShowKeyboard()) return;
        boolean visible = hostKeyboard.visible() || isSystemKeyboardVisible();
        game.streamView.setHostTextField(focusedField);
        if (visible) {
            updateKeyboardPan();
            return;
        }
        // The PC is quicker than a slow finger: this may still become a drag of the field's window.
        if (pressed && !dragged && hostKeyboard.waitsForLift(pressPictureX, pressPictureY, waited)) {
            LimeLog.info("Keyboard waits for the finger beside the field");
            fieldWaits = true;
            return;
        }
        if (hostKeyboard.onlyMoved(SystemClock.uptimeMillis())) {
            LimeLog.info("Keyboard stays closed: the field only moved");
            return;
        }
        openForField();
    }

    private boolean mayShowKeyboard() {
        return HostTextField.mayShowKeyboard(game.foreground, game.connected, game.streamMenu != null,
                game.conn != null && game.conn.canSendInput(), owner.isPcKeyboardVisible(), hasHardwareKeyboard());
    }

    private void openForField() {
        if (!hostKeyboard.mayOpen(SystemClock.uptimeMillis())) {
            LimeLog.info(hostKeyboard.dismissedHere() ? "Keyboard stays closed: closed for this field" :
                    "Keyboard stays closed: no tap, click or key on the stream in the last " +
                            HostKeyboard.INPUT_WINDOW_MS + " ms");
            return;
        }
        owner.hideKeyboardOverlay();
        game.touchInput.setInputGrabState(true);
        game.streamView.setTextInputEnabled(true);
        game.streamView.requestFocus();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            game.getWindow().getInsetsController().show(WindowInsets.Type.ime());
        } else {
            InputMethodManager inputManager = (InputMethodManager) game.getSystemService(Context.INPUT_METHOD_SERVICE);
            inputManager.showSoftInput(game.streamView, 0);
        }
        hostKeyboard.onOpened();
    }

    // The user's own tap or click on the stream (key presses note themselves in handleKeyDown): a
    // host text field raised right after it may open the keyboard, and the point it pressed stays
    // above the keyboard. A trackpad finger or a captured mouse moves the PC's pointer instead.
    // A right or middle click opens the PC's own menu or scrolls: it asks for no keyboard.
    void noteStreamPress(View view, MotionEvent event) {
        // A stick's place is its axis, not a point: beside a finger that rests it would look like a drag.
        if ((event.getSource() & InputDevice.SOURCE_CLASS_JOYSTICK) != 0) return;
        game.streamView.onStreamPress(event);
        int action = event.getActionMasked();
        if ((event.getButtonState() & ~MotionEvent.BUTTON_PRIMARY) != 0) {
            forgetTap();
            return;
        }
        if (action == MotionEvent.ACTION_UP) {
            noteStreamDrag(view, event);
            pressed = false;
            noteStreamTap(view, event);
        } else if (action == MotionEvent.ACTION_DOWN) {
            forgetTap();
            mayTap = true;
            pressed = true;
            dragged = false;
            pressX = event.getX();
            pressY = event.getY();
            boolean points = pointsAtPicture(event);
            pressPictureX = points ? pictureX(view, pressX) : Float.NaN;
            pressPictureY = points ? pictureY(view, pressY) : Float.NaN;
        } else if (action == MotionEvent.ACTION_MOVE) {
            noteStreamDrag(view, event);
        } else if (action == MotionEvent.ACTION_POINTER_DOWN) {
            forgetTap();
        } else if (action == MotionEvent.ACTION_CANCEL ||
                action == MotionEvent.ACTION_POINTER_UP && event.getActionIndex() == 0) {
            // From here on the first pointer is another finger, or none.
            pressed = false;
            if (action == MotionEvent.ACTION_CANCEL) forgetTap();
        }
        if (action != MotionEvent.ACTION_DOWN && action != MotionEvent.ACTION_POINTER_DOWN &&
                action != MotionEvent.ACTION_BUTTON_PRESS) {
            return;
        }
        float y = Float.NaN;
        int streamHeight = game.streamView.getHeight();
        if (pointsAtPicture(event) && streamHeight > 0) {
            float streamY = event.getY(event.getActionIndex()) + game.touchInput.getStreamViewOffsetY(view);
            float minY = 0, maxY = streamHeight;
            if (game.desktopGestures != null && game.desktopGestures.viewport().isTransformed()) {
                com.limelight.ui.DesktopViewport vp = game.desktopGestures.viewport();
                minY = vp.y();
                maxY = vp.y() + streamHeight * vp.scale();
            }
            if (streamY >= minY && streamY <= maxY) {
                y = streamY / streamHeight;
            }
        }
        hostKeyboard.onPress(y, SystemClock.uptimeMillis());
    }

    // A finger that has left its press drags something on the PC, as a window by its title bar: a
    // field told of then may open no keyboard (HostKeyboard.onlyMoved).
    private void noteStreamDrag(View view, MotionEvent event) {
        if (!pressed) return;
        dragged |= Math.hypot(event.getX() - pressX, event.getY() - pressY) >
                ViewConfiguration.get(game).getScaledTouchSlop();
        if (!dragged) return;
        if (fieldWaits) {
            fieldWaits = false;
            LimeLog.info("Keyboard stays closed: the field only moved");
        }
        if (!pointsAtPicture(event)) {
            hostKeyboard.onDrag(Float.NaN, Float.NaN, Float.NaN, Float.NaN);
            return;
        }
        hostKeyboard.onDrag(pictureX(view, pressX), pictureY(view, pressY),
                pictureX(view, event.getX()), pictureY(view, event.getY()));
    }

    // The finger lifted. If that was a tap, the field told of meanwhile opens its keyboard now; after
    // a long press (the PC's right click) or a gesture of two fingers it stays closed.
    private void openWaitingField(boolean tap) {
        if (!fieldWaits) return;
        fieldWaits = false;
        if (!tap) {
            LimeLog.info("Keyboard stays closed: no tap beside the field");
        } else if (!game.isFinishing() && game.streamView != null && focusedField != null &&
                !hostKeyboard.visible() && !isSystemKeyboardVisible() && mayShowKeyboard()) {
            openForField();
        }
    }

    // Where a point of view is on the PC's picture, as a fraction of its width or height.
    private float pictureX(View view, float x) {
        x += GameNativeTouchSender.getStreamViewOffsetX(game, view);
        if (game.desktopGestures != null && game.desktopGestures.viewport().isTransformed()) {
            com.limelight.ui.DesktopViewport vp = game.desktopGestures.viewport();
            x = (x - vp.x()) / vp.scale();
        }
        return x / game.streamView.getWidth();
    }

    private float pictureY(View view, float y) {
        y += GameNativeTouchSender.getStreamViewOffsetY(game, view);
        if (game.desktopGestures != null && game.desktopGestures.viewport().isTransformed()) {
            com.limelight.ui.DesktopViewport vp = game.desktopGestures.viewport();
            y = (y - vp.y()) / vp.scale();
        }
        return y / game.streamView.getHeight();
    }

    private boolean pointsAtPicture(MotionEvent event) {
        boolean finger = event.isFromSource(InputDevice.SOURCE_TOUCHSCREEN) ||
                event.isFromSource(InputDevice.SOURCE_STYLUS);
        return finger ? !TouchMode.isRelative(game.touchInput.touchMode()) :
                event.isFromSource(InputDevice.SOURCE_MOUSE) && !event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE);
    }

    // A tap or click on the field that has the focus already, whose keyboard never opened: the host
    // says nothing new, so the tap itself opens it once the field has kept the focus for a moment.
    private void noteStreamTap(View view, MotionEvent event) {
        boolean tap = mayTap && event.getEventTime() - event.getDownTime() <= HostKeyboard.TAP_MAX_MS &&
                Math.hypot(event.getX() - pressX, event.getY() - pressY) <=
                        ViewConfiguration.get(game).getScaledTouchSlop();
        mayTap = false;
        openWaitingField(tap);
        if (!tap || game.streamView.getWidth() <= 0 || game.streamView.getHeight() <= 0) return;
        if (!pointsAtPicture(event)) {
            hostKeyboard.tapped(Float.NaN, Float.NaN, SystemClock.uptimeMillis());
            return;
        }
        tappedField = hostKeyboard.tapped(pictureX(view, event.getX()), pictureY(view, event.getY()),
                SystemClock.uptimeMillis());
        if (tappedField != 0) game.keyboardPanHandler.postDelayed(openTapped, HostKeyboard.SETTLED_MS);
    }

    private void forgetTap() {
        mayTap = false;
        tappedField = 0;
        fieldWaits = false;
        hostKeyboard.forgetTap();
        game.keyboardPanHandler.removeCallbacks(openTapped);
    }

    private void openTappedField() {
        if (tappedField == 0 || !hostKeyboard.isFocused(tappedField) || game.isFinishing() ||
                game.streamView == null || focusedField == null ||
                hostKeyboard.visible() || isSystemKeyboardVisible() || !mayShowKeyboard()) {
            return;
        }
        tappedField = 0;
        game.streamView.setHostTextField(focusedField);
        openForField();
    }

    // Every inset dispatch on the stream window. The window takes no room from the keyboard
    // (adjustNothing): the video surface keeps its size, and the stream moves up instead. Android
    // reports the keyboard's insets to such a window from 11 on; before, legacyKeyboard measures it.
    void onWindowInsets(WindowInsetsCompat insets) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return;
        onKeyboardInsets(insets.isVisible(WindowInsetsCompat.Type.ime()),
                insets.getInsets(WindowInsetsCompat.Type.ime()).bottom);
    }

    // The keyboard showed, hid or changed height, covering imeBottom px of the content view's bottom.
    void onKeyboardInsets(boolean visible, int imeBottom) {
        if (game.streamView == null) return;
        keyboardInsetBottom = imeBottom;
        if (hostKeyboard.onVisibility(visible, SystemClock.uptimeMillis())) {
            LimeLog.info(hostKeyboard.visible() ? "Soft keyboard shown" : "Soft keyboard hidden");
        }
        if (visible) {
            game.keyboardPanHandler.removeCallbacks(keyboardRefused);
            imeWasVisible = true;
        } else if (imeWasVisible) {
            imeWasVisible = false;
            game.streamView.setTextInputEnabled(false);
        }
        if (!visible && game.connected && game.streamMenu == null) {
            game.videoOutput.hideSystemUi(150);
        }
        // Insets come before layout: measure the stream once it is laid out, once for a burst.
        game.keyboardPanHandler.removeCallbacks(game.keyboardPan);
        game.keyboardPanHandler.post(game.keyboardPan);
    }

    // Android keeps its keyboard hidden beside a physical one unless its own setting allows both, and says nothing.
    private void explainRefusedKeyboard() {
        if (game.streamView == null || !game.foreground || !game.connected || game.isFinishing() ||
                game.streamMenu != null || !hasHardwareKeyboard() || isSystemKeyboardVisible()) {
            return;
        }
        LimeLog.info("Soft keyboard stays hidden beside the physical keyboard");
        game.messages.alert(R.string.system_keyboard_hidden_by_android, Toast.LENGTH_LONG);
    }

    // The insets are the content view's, and the content view is the stream's parent.
    void updateKeyboardPan() {
        if (game.streamView == null) return;
        float pan = 0;
        View parent = (View) game.streamView.getParent();
        if (parent != null) {
            pan = hostKeyboard.pan(parent.getHeight(), keyboardInsetBottom, game.streamView.getTop() + game.streamView.pictureOffsetY(), game.streamView.getHeight(),
                    HostKeyboard.MARGIN_DP * game.getResources().getDisplayMetrics().density);
        }
        if (pan == game.streamView.keyboardPan()) {
            if (game.desktopGestures != null) game.desktopGestures.setKeyboardCover(keyboardInsetBottom);
            return;
        }
        LimeLog.info(pan == 0 ? "Stream moves back down" : "Stream moves " + Math.round(-pan) + " px up for the soft keyboard");
        game.streamView.setKeyboardPan(pan);
        if (game.desktopGestures != null) {
            game.desktopGestures.setKeyboardCover(keyboardInsetBottom);
            game.desktopGestures.syncBounds();
        }
    }

    /**
     * Opens or closes the system keyboard. {@code openBeforeMenu}: it was open when the stream menu running this
     * opened. The menu took the window's focus and the keyboard with it, and Android brings the keyboard back only
     * once the menu is gone, so asking now would open it again instead of closing it.
     */
    void toggleKeyboard(boolean openBeforeMenu) {
        if (!game.foreground || !game.connected || game.isFinishing() || game.streamMenu != null || !game.conn.canSendInput()) {
            return;
        }
        LimeLog.info("Toggling keyboard overlay");
        game.keyboardPanHandler.removeCallbacks(keyboardRefused);
        // Below Android 11 the window's own insets never show the keyboard (adjustNothing); the legacy probe does.
        boolean visible = openBeforeMenu || isSystemKeyboardVisible();
        if (!visible) {
            owner.hideKeyboardOverlay();
            owner.hidePcKeyboard();
            game.touchInput.setInputGrabState(true);
            game.streamView.setTextInputEnabled(true);
        }
        game.streamView.requestFocus();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            if (visible) {
                game.getWindow().getInsetsController().hide(WindowInsets.Type.ime());
            } else {
                game.getWindow().getInsetsController().show(WindowInsets.Type.ime());
            }
        } else {
            InputMethodManager inputManager = (InputMethodManager) game.getSystemService(Context.INPUT_METHOD_SERVICE);
            if (visible) {
                inputManager.hideSoftInputFromWindow(game.streamView.getWindowToken(), 0);
            } else {
                inputManager.showSoftInput(game.streamView, 0);
            }
        }
        if (visible) {
            imeWasVisible = false;
            game.streamView.setTextInputEnabled(false);
        } else {
            game.keyboardPanHandler.postDelayed(keyboardRefused, KEYBOARD_REFUSED_AFTER_MS);
        }
    }

    /**
     * Back closes the system keyboard. The stream view takes every key before the keyboard can, so a remote's Back
     * never reaches it: it opened the menu instead, and the keyboard came back each time the menu closed.
     */
    void closeSystemKeyboard() {
        LimeLog.info("Closing the soft keyboard");
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            game.getWindow().getInsetsController().hide(WindowInsets.Type.ime());
        } else {
            InputMethodManager inputManager = (InputMethodManager) game.getSystemService(Context.INPUT_METHOD_SERVICE);
            inputManager.hideSoftInputFromWindow(game.streamView.getWindowToken(), 0);
        }
        imeWasVisible = false;
        if (game.streamView != null) {
            game.streamView.setTextInputEnabled(false);
        }
    }

    void hideSystemKeyboard() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsets insets = game.streamView.getRootWindowInsets();
            if (insets != null && insets.isVisible(WindowInsets.Type.ime())) {
                game.getWindow().getInsetsController().hide(WindowInsets.Type.ime());
            }
        } else {
            InputMethodManager inputManager = (InputMethodManager) game.getSystemService(Context.INPUT_METHOD_SERVICE);
            inputManager.hideSoftInputFromWindow(game.streamView.getWindowToken(), 0);
        }
        imeWasVisible = false;
        if (game.streamView != null) {
            game.streamView.setTextInputEnabled(false);
        }
    }
}
