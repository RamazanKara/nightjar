/** Routes keyboard input and shortcuts during a stream. */
package com.limelight;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.InputArrival;
import com.limelight.binding.input.KeyboardAccessibilityService;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamHotkeys;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.binding.input.StylusButtonMapper;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.HostKeyboard;
import com.limelight.ui.StreamMenuModel;
import com.limelight.binding.input.keyboard.PcKeyboardEngine;
import androidx.core.view.WindowInsetsCompat;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.Toast;
import java.util.HashMap;
import java.util.Map;

/** The stream's keyboard input: hardware and soft keyboards, modifier state, special keys, the PC keyboard and keyboard overlays and the host's text fields. */
final class GameKeyboardInput {
    private final Game game;
    // Whether a host text field may open the soft keyboard, whose it is, and how far the stream
    // moves up for it.
    private final HostKeyboard hostKeyboard = new HostKeyboard();
    private final GameHostTextInput hostTextInput;
    private final GamePcKeyboardInput pcKeyboard;
    // Controller keys the on-screen PC keyboard took on their way down, so their release goes to it too.
    final android.util.SparseBooleanArray pcKeyboardKeys = new android.util.SparseBooleanArray();
    // The pad whose stick or hat is steering the on-screen keyboard, or -1.
    int pcKeyboardAxisDevice = -1;
    private final KeyboardAccessibilityService.StreamKeyTarget accessibilityKeyTarget;

    GameKeyboardInput(Game game) {
        this.game = game;
        this.hostTextInput = new GameHostTextInput(game, hostKeyboard, this);
        this.pcKeyboard = new GamePcKeyboardInput(game, this);
        this.accessibilityKeyTarget = new KeyboardAccessibilityService.StreamKeyTarget() {
            @Override
            public boolean isCapturingSystemKeys() {
                return game.isCapturingAccessibilitySystemKeys();
            }

            @Override
            public boolean mapsKeyboardBack() {
                return game.prefConfig != null && game.prefConfig.backAsMeta;
            }

            @Override
            public boolean onAccessibilityKeyDown(KeyEvent event) {
                InputArrival.note(game.conn, event);
                return game.handleKeyDown(event);
            }

            @Override
            public boolean onAccessibilityKeyUp(KeyEvent event) {
                InputArrival.note(game.conn, event);
                return game.handleKeyUp(event);
            }
        };
    }

    /** Registers or clears this stream as the active target for {@link KeyboardAccessibilityService}. */
    void setAccessibilityKeyTargetActive(boolean active) {
        if (active) {
            KeyboardAccessibilityService.setActiveTarget(accessibilityKeyTarget);
        } else {
            KeyboardAccessibilityService.clearActiveTarget(accessibilityKeyTarget);
        }
    }

    void requestTextInput() {
        hostTextInput.requestTextInput();
    }

    void reportKeyboardLayout() {
        hostTextInput.reportKeyboardLayout();
    }

    boolean isSystemKeyboardVisible() {
        return hostTextInput.isSystemKeyboardVisible();
    }

    void onHostTextField(int kind, int inputType, int flags, int element) {
        hostTextInput.onHostTextField(kind, inputType, flags, element, -1, -1, -1, -1);
    }

    void onHostTextField(int kind, int inputType, int flags, int element,
                         int left, int top, int right, int bottom) {
        hostTextInput.onHostTextField(kind, inputType, flags, element, left, top, right, bottom);
    }

    void noteStreamPress(View view, MotionEvent event) {
        hostTextInput.noteStreamPress(view, event);
    }

    void onWindowInsets(WindowInsetsCompat insets) {
        hostTextInput.onWindowInsets(insets);
    }

    void onKeyboardInsets(boolean visible, int imeBottom) {
        hostTextInput.onKeyboardInsets(visible, imeBottom);
    }

    void updateKeyboardPan() {
        hostTextInput.updateKeyboardPan();
    }

    private final Map<Short, Byte> pressedKeys = new HashMap<>();

    // How long a shortcut's keys stay down on the PC, as nightjar-policy's shortcuts::HOLD_MS: a chord pressed and
    // released in the same instant reaches the PC, but what reads the keys once a frame (the Steam overlay's
    // Shift + Tab, many games) never sees it held.
    static final long SHORTCUT_HOLD_MS = com.limelight.binding.input.TimedMacro.CLASSIC_HOLD;
    private final Handler shortcutRelease = new Handler(Looper.getMainLooper());
    private final ShortcutPlayback playback = new ShortcutPlayback(shortcutRelease, new ShortcutPlayback.Output() {
        @Override public boolean ready() {
            return game.foreground && game.connected && game.grabbedInput && game.desktopWindowFocused
                    && game.streamMenu == null && game.conn != null && game.conn.canSendInput();
        }
        @Override public int[] press(int[] keys) { return pressShortcut(keys); }
        @Override public void release(int[] keys) { releaseShortcut(keys); }
    });

    private boolean waitingForAllModifiersUp = false;
    private int specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;

    private final Map<Short, Integer> customPressedKeys = new HashMap<>();
    // The keys the modern controller's WASD stick holds. Like the classic touch keys, a key held here and by a
    // keyboard goes up on the PC only once both let go.
    private final java.util.Set<Short> stickPressedKeys = new java.util.HashSet<>();

    // The last key sent down was Alt or Win: what would open the PC's menu bar or Start menu if it went up next.
    private boolean loneModifier;

    boolean hasHardwareKeyboard() {
        return hostTextInput.hasHardwareKeyboard();
    }

    // Before a lone Alt or Win goes up while the system keys are kept here, as at Alt+Tab done on this device.
    private void maskLoneModifier() {
        if (loneModifier && !game.sendsSystemKeys()) breakLoneModifierTap();
    }

    /** Lets everything held go as the system keys change hands. */
    void releaseForSystemKeys() {
        if (loneModifier) breakLoneModifierTap();
        releaseKeyboardInput();
    }

    void setMetaKeyCaptureState(boolean enabled) {
        pcKeyboard.setMetaKeyCaptureState(enabled);
    }

    void rearmMetaKeyCaptureIfEnabled() {
        pcKeyboard.rearmMetaKeyCaptureIfEnabled();
    }

    void syncExternalDisplayKeyboardCapture(android.view.Window externalWindow, boolean attached) {
        pcKeyboard.syncExternalDisplayKeyboardCapture(externalWindow, attached);
    }

    private static int getModifierMask(int androidKeyCode) {
        if (androidKeyCode == KeyEvent.KEYCODE_CTRL_LEFT ||
            androidKeyCode == KeyEvent.KEYCODE_CTRL_RIGHT) {
            return KeyboardPacket.MODIFIER_CTRL << (androidKeyCode == KeyEvent.KEYCODE_CTRL_RIGHT ? 8 : 0);
        }
        else if (androidKeyCode == KeyEvent.KEYCODE_SHIFT_LEFT ||
                 androidKeyCode == KeyEvent.KEYCODE_SHIFT_RIGHT) {
            return KeyboardPacket.MODIFIER_SHIFT << (androidKeyCode == KeyEvent.KEYCODE_SHIFT_RIGHT ? 8 : 0);
        }
        else if (androidKeyCode == KeyEvent.KEYCODE_ALT_LEFT ||
                 androidKeyCode == KeyEvent.KEYCODE_ALT_RIGHT) {
            return KeyboardPacket.MODIFIER_ALT << (androidKeyCode == KeyEvent.KEYCODE_ALT_RIGHT ? 8 : 0);
        }
        else if (androidKeyCode == KeyEvent.KEYCODE_META_LEFT ||
                androidKeyCode == KeyEvent.KEYCODE_META_RIGHT) {
            return KeyboardPacket.MODIFIER_META << (androidKeyCode == KeyEvent.KEYCODE_META_RIGHT ? 8 : 0);
        }
        else {
            return 0;
        }
    }

    // Returns true if the key stroke was consumed
    private boolean handleSpecialKeys(int androidKeyCode, boolean down) {
        int modifierMask = getModifierMask(androidKeyCode);
        int nonModifierKeyCode = modifierMask == 0 ? androidKeyCode : KeyEvent.KEYCODE_UNKNOWN;

        if (down) {
            game.modifierFlags |= modifierMask;
        }
        else {
            game.modifierFlags &= ~modifierMask;
        }

        // Handle the special combos on the key up
        if (waitingForAllModifiersUp || specialKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
            if (specialKeyCode == androidKeyCode) {
                // If this is a key up for the special key itself, eat that because the host never saw the original key down
                return true;
            }
            else if (game.modifierFlags != 0) {
                // While we're waiting for modifiers to come up, eat all key downs and allow all key ups to pass
                return down;
            }
            else {
                // When all modifiers are up, perform the special action
                StreamHotkeys.Match match = specialHotkey;
                specialHotkey = null;
                if (match != null) runHotkey(match);
                else if (pendingMacro != null) shortcutRelease.post(afterModifiers);

                // Reset special key state
                specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;
                waitingForAllModifiersUp = false;
            }
        }
        // A stream hotkey: Ctrl, Alt or Shift held and a key the user's chord names, matched as the PC would see it
        else if (down && nonModifierKeyCode != KeyEvent.KEYCODE_UNKNOWN &&
                (getModifierState() & (KeyboardPacket.MODIFIER_CTRL | KeyboardPacket.MODIFIER_ALT | KeyboardPacket.MODIFIER_SHIFT)) != 0) {
            StreamHotkeys.Match match = hotkeys().at(getModifierState(), KeyboardTranslator.translateKeyCode(androidKeyCode) & 0xFF);
            if (match == null && getModifierState() == 7 && takesPadShortcuts()
                    && androidKeyCode >= KeyEvent.KEYCODE_0 && androidKeyCode <= KeyEvent.KEYCODE_9) {
                int digit = androidKeyCode - KeyEvent.KEYCODE_0;
                if (digit == 0) {
                    if (pendingMacro == null && !playback.active()) return false;
                    cancelShortcutReleases();
                } else {
                    KeyboardShortcuts.Shortcut target = null;
                    for (KeyboardShortcuts.Shortcut saved : KeyboardShortcuts.load(game)) {
                        if (saved.macro != null && --digit == 0) { target = saved; break; }
                    }
                    if (target == null) return false;
                    cancelShortcutReleases();
                    pendingMacro = target;
                }
            } else if (match == null || !claims(match)) {
                // This isn't a special combo that we consume on the client side
                return false;
            }
            // Remember that a special key combo was activated, so we can consume all key
            // events until the modifiers come up
            specialKeyCode = androidKeyCode;
            specialHotkey = match;
            waitingForAllModifiersUp = true;
            breakLoneModifierTap();
            return true;
        }

        // Not a special combo
        return false;
    }

    // The stream's hotkeys, read once per stream from the table desktop Nightjar shares and the user's changes.
    private StreamHotkeys.Table hotkeys;
    private StreamHotkeys.Match specialHotkey;
    private KeyboardShortcuts.Shortcut pendingMacro;
    private final Runnable afterModifiers = () -> {
        KeyboardShortcuts.Shortcut saved = pendingMacro;
        pendingMacro = null;
        if (saved != null) sendPadShortcut(saved);
    };

    private StreamHotkeys.Table hotkeys() {
        if (hotkeys == null) {
            try {
                hotkeys = new StreamHotkeys.Table(StreamHotkeys.load(PreferenceManager.getDefaultSharedPreferences(game)));
            } catch (StreamMenuModel.Refused e) {
                // Said once; the stream menu stays on Back, the floating button and the controller chord.
                LimeLog.severe("Stream hotkeys unavailable: " + e.getMessage());
                game.messages.alert(game.getString(R.string.stream_hotkeys_unavailable, e.getMessage()), Toast.LENGTH_LONG);
                hotkeys = StreamHotkeys.Table.EMPTY;
            }
        }
        return hotkeys;
    }

    // The mouse mode chords are Nightjar's only while automatic mouse mode has the PC's cursor state; otherwise they
    // reach the PC like any other keys, as before Android had them.
    private boolean claims(StreamHotkeys.Match match) {
        String id = match.hotkey.id;
        return !(StreamHotkeys.MOUSE_MODE.equals(id) || StreamHotkeys.MOUSE_MODE_LOCK.equals(id))
                || game.touchInput.mouseModeHotkeysAvailable();
    }

    private void runHotkey(StreamHotkeys.Match match) {
        switch (match.hotkey.id) {
            case StreamHotkeys.CAPTURE: {
                Handler h = game.getWindow().getDecorView().getHandler();
                if (h != null) {
                    h.postDelayed(game.toggleGrab, 250);
                }
                break;
            }
            case StreamHotkeys.QUIT:
                game.menuActions.leaveStream();
                break;
            case StreamHotkeys.STREAM_MENU:
                game.showStreamMenuFromController();
                break;
            case StreamHotkeys.PC_KEYBOARD:
                togglePcKeyboard();
                break;
            case StreamHotkeys.OVERLAY:
                game.overlays.togglePerformanceOverlay();
                break;
            case StreamHotkeys.SYSTEM_KEYS:
                game.lifecycle.toggleSystemKeys();
                break;
            case StreamHotkeys.SEND_CLIPBOARD:
                game.menuActions.transferClipboard(true);
                break;
            case StreamHotkeys.FETCH_CLIPBOARD:
                game.menuActions.transferClipboard(false);
                break;
            case StreamHotkeys.CURSOR:
                game.touchInput.toggleCursorVisibility();
                break;
            case StreamHotkeys.MOUSE_MODE:
                game.touchInput.flipMouseMode();
                break;
            case StreamHotkeys.MOUSE_MODE_LOCK:
                game.touchInput.toggleMouseModeLock();
                break;
            default:
                LimeLog.warning("No handler for stream hotkey " + match.hotkey.id);
                return;
        }
        // An old chord (Ctrl+Alt+Shift+C for the cursor) still works this release, and says once where it moved.
        if (match.hotkey.chord != null && match.firstOldUse(PreferenceManager.getDefaultSharedPreferences(game))) {
            game.messages.alert(game.getString(R.string.stream_hotkey_moved, StreamHotkeys.label(game, match.old),
                    StreamHotkeys.label(game, match.hotkey.chord)), Toast.LENGTH_LONG);
        }
    }

    // The host has already seen Ctrl, Alt and Shift go down for a client-side combo like Ctrl+Alt+Shift+K, and
    // sees them go up. Windows reads Alt or Ctrl+Shift going up with nothing between as a tap (the menu bar,
    // the input language switch), so put a key it ignores between them.
    private void breakLoneModifierTap() {
        if (!game.grabbedInput || !game.connected || game.conn == null || !game.conn.canSendInput()) return;
        short neutral = (short) (0x8000 | PcKeyboardEngine.NEUTRAL_VK);
        byte modifiers = getModifierState();
        sendKeyboardInput(neutral, KeyboardPacket.KEY_DOWN, modifiers, (byte) 0);
        sendKeyboardInput(neutral, KeyboardPacket.KEY_UP, modifiers, (byte) 0);
    }

    // We cannot simply use modifierFlags for all key event processing, because
    // some IMEs will not generate real key events for pressing Shift. Instead
    // they will simply send key events with isShiftPressed() returning true,
    // and we will need to send the modifier flag ourselves.
    private byte getModifierState(KeyEvent event, int scanCode) {
        // Start with the global modifier state to ensure we cover the case
        // detailed in https://github.com/moonlight-stream/moonlight-android/issues/840
        byte modifier = getModifierState();
        if (event.isShiftPressed()) {
            modifier |= KeyboardPacket.MODIFIER_SHIFT;
        }
        if (event.isCtrlPressed()) {
            modifier |= KeyboardPacket.MODIFIER_CTRL;
        }
        boolean rightAltAsMeta = game.prefConfig != null && game.prefConfig.rightAltAsMeta;
        int state = event.getMetaState();
        if (event.isMetaPressed() && Boolean.FALSE.equals(game.systemKeysToggled())) state &= ~KeyEvent.META_META_ON;
        state = KeyboardTranslator.remapRightAltState(state, rightAltAsMeta,
                rightAltAsMeta && !leftMetaSources.isEmpty()
                        && leftMetaSources.contains(metaSource(event.getDeviceId(), KeyEvent.KEYCODE_ALT_RIGHT)));
        if ((state & KeyEvent.META_ALT_ON) != 0) {
            modifier |= KeyboardPacket.MODIFIER_ALT;
        }
        if ((state & KeyEvent.META_META_ON) != 0) {
            modifier |= KeyboardPacket.MODIFIER_META;
        }
        // A semantic Plus needs Shift on the US =/+ key. The ISO key keeps only the user's modifiers.
        if (event.getKeyCode() == KeyEvent.KEYCODE_PLUS && !KeyboardTranslator.isIso102nd(event.getKeyCode(), scanCode)) {
            modifier |= KeyboardPacket.MODIFIER_SHIFT;
        }
        return modifier;
    }

    private static int physicalScanCode(KeyEvent event) {
        if (event.getDeviceId() < 0 || !event.isFromSource(InputDevice.SOURCE_KEYBOARD)
                || (event.getFlags() & (KeyEvent.FLAG_SOFT_KEYBOARD | KeyEvent.FLAG_FALLBACK)) != 0) {
            return 0;
        }
        return event.getScanCode();
    }

    private void sendTranslatedKey(KeyEvent event, int keyCode, int scanCode, short translated, byte direction) {
        // A modifier may be the start of this device's own Alt+Tab.
        if (direction == KeyboardPacket.KEY_DOWN && !KeyEvent.isModifierKey(keyCode)) game.controllersOnlyUsed();
        boolean normalized = game.keyboardTranslator.hasNormalizedMapping(keyCode, scanCode, event.getDeviceId());
        sendKeyboardInput(translated, direction, getModifierState(event, scanCode),
                normalized ? 0 : MoonBridge.SS_KBE_FLAG_NON_NORMALIZED);
    }

    private byte getModifierState() {
        return (byte) (game.modifierFlags | (game.modifierFlags >> 8));
    }

    // Back, Right Alt and Left Meta may all hold the same host key. Keep the press's
    // identity even if Android has already removed the device when cancelling Back.
    private final java.util.Set<Long> leftMetaSources = new java.util.HashSet<>();

    private static long metaSource(int deviceId, int keyCode) {
        return ((long) deviceId << 32) | keyCode;
    }

    private boolean shareLeftMeta(KeyEvent event, int keyCode, boolean down) {
        if (keyCode != KeyEvent.KEYCODE_META_LEFT || !game.grabbedInput) return false;
        long source = metaSource(event.getDeviceId(), event.getKeyCode());
        if (down) {
            return event.getRepeatCount() > 0 || !leftMetaSources.add(source) || leftMetaSources.size() > 1;
        }
        return !leftMetaSources.remove(source) || !leftMetaSources.isEmpty();
    }

    // The keyboard options can turn a physical Back or Right Alt into the Windows key, and sending
    // system keys turns a keyboard's Back (the Esc key of many keyboards made for Android) into Esc.
    // Physical Back opens stream menu is an explicit choice, so it keeps keyboard Back.
    private int physicalKeyCode(KeyEvent event, boolean remote) {
        int keyCode = event.getKeyCode();
        if (keyCode == KeyEvent.KEYCODE_DPAD_CENTER && remote) {
            return KeyEvent.KEYCODE_ENTER;
        }
        if (game.prefConfig == null) {
            return keyCode;
        }
        boolean backAsEscape = game.sendsSystemKeys() && !game.prefConfig.backOpensMenu;
        boolean keyboardBack = false;
        if (keyCode == KeyEvent.KEYCODE_BACK && (game.prefConfig.backAsMeta || backAsEscape)) {
            if (leftMetaSources.contains(metaSource(event.getDeviceId(), keyCode))) return KeyEvent.KEYCODE_META_LEFT;
            InputDevice device = event.getDevice();
            keyboardBack = device != null && KeyboardTranslator.isKeyboardBack(keyCode,
                    (event.getFlags() & (KeyEvent.FLAG_VIRTUAL_HARD_KEY | KeyEvent.FLAG_FALLBACK | KeyEvent.FLAG_SOFT_KEYBOARD)) != 0,
                    device.isVirtual(), device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC,
                    ControllerHandler.isGameControllerDevice(device), event.getSource());
            // A dedicated built-in key can be a separate non-alphabetic device. Never
            // take a pad's Select, a gesture, or an explicit Guide or Control Center choice.
            if (!keyboardBack && game.prefConfig.backAsMeta && !game.prefConfig.backOpensMenu
                    && !game.prefConfig.backAsGuide && game.connected && game.grabbedInput
                    && device != null && !device.isVirtual() && event.isFromSource(InputDevice.SOURCE_KEYBOARD)
                    && game.controllerHandler != null && game.controllerHandler.isHandheldSystemBack(event)) {
                return KeyEvent.KEYCODE_META_LEFT;
            }
            // Esc only from an external keyboard: a keyboard phone's own keyboard may have no Ctrl
            // for Ctrl+Alt+Shift+M, and below Android 10 we cannot tell, so Back stays Back there.
            backAsEscape &= keyboardBack && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && device.isExternal();
        }
        return KeyboardTranslator.remapPhysicalKey(keyCode, keyboardBack, game.prefConfig.backAsMeta, backAsEscape,
                game.prefConfig.rightAltAsMeta);
    }

    private boolean routeAsRemoteKey(KeyEvent event) {
        return game.controllerHandler == null ? ControllerHandler.isRemoteControlEvent(event)
                : game.controllerHandler.routeAsRemoteKey(event);
    }

    private boolean handleRemoteMenuKey(KeyEvent event, boolean remote) {
        int key = event.getKeyCode();
        if (key != KeyEvent.KEYCODE_BACK && key != KeyEvent.KEYCODE_MENU) return false;
        // A composite mouse can advertise the same D-pad as a remote. The source of
        // this particular event distinguishes its side button from a remote Back (#343).
        if (isMouseNavigationKeyEvent(event) || !remote) return false;
        // These are local navigation on a TV remote, even while PC input is captured.
        if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) {
            if (key == KeyEvent.KEYCODE_BACK) game.onBack(true);
            else game.showStreamMenuFromController();
        }
        return true;
    }

    // The key that went down while a held last picture stood where the stream was; 0 without one.
    private int heldPictureKey;

    /**
     * Over a held last picture there is no stream menu to open, and the stream's controller input has stopped: Back and
     * a controller's menu buttons show the reconnect screen. On release, which would otherwise reach that screen and
     * close the stream, and only of a press that began over the picture. Every other button was meant for the game.
     */
    private boolean handleHeldPictureKey(KeyEvent event) {
        int key = event.getKeyCode();
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            if (key != KeyEvent.KEYCODE_BACK && key != KeyEvent.KEYCODE_MENU && key != KeyEvent.KEYCODE_BUTTON_MODE
                    && key != KeyEvent.KEYCODE_BUTTON_SELECT && key != KeyEvent.KEYCODE_BUTTON_START) return false;
            if (game.connected || !game.streamRecovery.holdsPicture()) return false;
            if (event.getRepeatCount() == 0) heldPictureKey = key;
            return true;
        }
        if (heldPictureKey == 0 || heldPictureKey != key) return false;
        heldPictureKey = 0;
        if (!event.isCanceled()) game.streamRecovery.endHoldEarly();
        return true;
    }

    private boolean handlePhysicalBackMenuKey(KeyEvent event, int keyCode) {
        if (!game.connected || game.prefConfig == null || !game.prefConfig.backOpensMenu || event.getKeyCode() != KeyEvent.KEYCODE_BACK) return false;
        // A handheld's dedicated Back can share its gamepad device. Reserve that physical key
        // before controller remapping, while keeping Select/Start and keyboard Windows-key mode.
        if (keyCode != KeyEvent.KEYCODE_BACK) return false;
        // A mouse side button also arrives as KEYCODE_BACK (MotionEvent BUTTON_BACK plus a
        // synthetic or consumer-interface key). It is a host mouse button, never the stream
        // menu: when navigation handling above did not claim it (alphabetic composite mice
        // report their consumer interface as a keyboard), consume it here instead of falling
        // through to onBack (nightjar#343).
        if (isFromAttachedMouseDevice(event)) return true;
        // Back as everywhere else: an open system keyboard (or the layout editor) goes first, then the menu.
        if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) game.onBack(true);
        return true;
    }

    private boolean handleStylusButtonKey(KeyEvent event, boolean down) {
        StylusButtonMapper.Button button = StylusButtonMapper.Button.fromKeyCode(event.getKeyCode());
        if (button == null) {
            return false;
        }
        String mapping = game.stylusButtonMapping(button);
        if (!down) {
            // Always clear tracked keyHeld state on release, even if Control Center opened,
            // capture dropped, or the stream disconnected while the button was held.
            game.stylusButtons.onKeyButton(button, false, mapping);
            return game.connected && game.streamMenu == null;
        }
        if (!game.connected || game.streamMenu != null) {
            return false;
        }
        if (event.getRepeatCount() > 0) {
            return true;
        }
        if (!game.grabbedInput && !StylusButtonMapper.VALUE_CONTROL_CENTER.equals(mapping)) {
            return true;
        }
        game.stylusButtons.onKeyButton(button, true, mapping);
        return true;
    }

    static final long MOUSE_NAV_DEDUP_WINDOW_MS = 100L;
    private static final int LINUX_SCAN_CODE_ESC = 1;
    private long lastMotionBackDownMs = Long.MIN_VALUE;
    private long lastMotionBackUpMs = Long.MIN_VALUE;
    private long lastMotionForwardDownMs = Long.MIN_VALUE;
    private long lastMotionForwardUpMs = Long.MIN_VALUE;
    private boolean dedupedBackKeyDown = false;
    private boolean dedupedForwardKeyDown = false;

    void noteMotionNavButtonHandled(int keyCode, boolean down, long nowMs) {
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            if (down) {
                lastMotionBackDownMs = nowMs;
            } else {
                lastMotionBackUpMs = nowMs;
            }
        } else if (keyCode == KeyEvent.KEYCODE_FORWARD) {
            if (down) {
                lastMotionForwardDownMs = nowMs;
            } else {
                lastMotionForwardUpMs = nowMs;
            }
        }
    }

    private boolean isWithinMotionNavDedupWindow(int keyCode, boolean down, long nowMs) {
        if (keyCode == KeyEvent.KEYCODE_BACK) {
            return down
                    ? isWithinDedupWindow(nowMs, lastMotionBackDownMs)
                    : isWithinDedupWindow(nowMs, lastMotionBackUpMs)
                        || isWithinDedupWindow(nowMs, lastMotionBackDownMs);
        }
        if (keyCode == KeyEvent.KEYCODE_FORWARD) {
            return down
                    ? isWithinDedupWindow(nowMs, lastMotionForwardDownMs)
                    : isWithinDedupWindow(nowMs, lastMotionForwardUpMs)
                        || isWithinDedupWindow(nowMs, lastMotionForwardDownMs);
        }
        return false;
    }

    private static boolean isWithinDedupWindow(long nowMs, long recordedMs) {
        return recordedMs != Long.MIN_VALUE
                && nowMs >= recordedMs
                && (nowMs - recordedMs) <= MOUSE_NAV_DEDUP_WINDOW_MS;
    }

    /**
     * Returns whether {@code event} is a synthetic/paired Back/Forward key event that Android
     * may emit alongside a mouse {@link MotionEvent} ({@code FLAG_FALLBACK}, null/virtual device,
     * OEM {@code uinput_nav}, or mouse/consumer nav key; nightjar#317).
     */
    static boolean isDedupableSyntheticNavKey(KeyEvent event) {
        if (event == null || (event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }
        int keyCode = event.getKeyCode();
        if (keyCode != KeyEvent.KEYCODE_BACK && keyCode != KeyEvent.KEYCODE_FORWARD) {
            return false;
        }
        if (event.getScanCode() == LINUX_SCAN_CODE_ESC) {
            return false;
        }
        if ((event.getFlags() & KeyEvent.FLAG_FALLBACK) != 0) {
            return true;
        }
        InputDevice device = event.getDevice();
        if (device == null || device.isVirtual()) {
            return true;
        }
        String name = device.getName();
        if (name != null && name.toLowerCase(java.util.Locale.ROOT).contains("uinput")) {
            return true;
        }
        return isMouseNavigationKeyEvent(event) || isMouseConsumerNavigationKeyEvent(event);
    }

    /**
     * Returns whether {@code event} is a mouse-synthesized Back/Forward navigation key event
     * (from a plain mouse or composite gaming mouse, including {@code KEYBOARD_TYPE_ALPHABETIC}
     * macro-capable mice) rather than a trackpad/folio or virtual navigation key (nightjar#317).
     */
    static boolean isMouseNavigationKeyEvent(KeyEvent event) {
        if (event == null || (event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }
        int keyCode = event.getKeyCode();
        if (keyCode != KeyEvent.KEYCODE_BACK && keyCode != KeyEvent.KEYCODE_FORWARD) {
            return false;
        }
        if (event.getScanCode() == LINUX_SCAN_CODE_ESC) {
            return false;
        }
        if (!event.isFromSource(InputDevice.SOURCE_MOUSE) &&
                !event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) {
            return false;
        }
        InputDevice device = event.getDevice();
        if (!event.isFromSource(InputDevice.SOURCE_KEYBOARD)) {
            if (device == null) {
                return true;
            }
            int sources = device.getSources();
            return (sources & InputDevice.SOURCE_TOUCHPAD) != InputDevice.SOURCE_TOUCHPAD
                    && !GameMouseInput.isTrackpadDeviceName(device.getName());
        }
        if (device == null || device.isVirtual()) {
            return false;
        }
        int sources = device.getSources();
        if (GameMouseInput.isExcludedMouseDevice(false, sources, false, device.getName())
                || (sources & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD
                || GameMouseInput.isTrackpadDeviceName(device.getName())) {
            return false;
        }
        return true;
    }

    /**
     * Returns whether {@code event} is a Back/Forward key event from a mouse's secondary
     * HID consumer/keyboard interface (carrying {@code SOURCE_KEYBOARD} rather than
     * {@code SOURCE_MOUSE}, so {@link GameMouseInput} may not receive a matching
     * {@link MotionEvent}; nightjar#317). Allows {@code KEYBOARD_TYPE_ALPHABETIC} composite
     * mice when an attached mouse shares the same VID:PID, excluding trackpads/folios and
     * keyboard {@code KEY_ESC} scan codes.
     */
    static boolean isMouseConsumerNavigationKeyEvent(KeyEvent event) {
        if (event == null || (event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }
        int keyCode = event.getKeyCode();
        if (keyCode != KeyEvent.KEYCODE_BACK && keyCode != KeyEvent.KEYCODE_FORWARD) {
            return false;
        }
        if (event.getScanCode() == LINUX_SCAN_CODE_ESC) {
            return false;
        }
        if (event.isFromSource(InputDevice.SOURCE_MOUSE) ||
                event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) {
            return false;
        }
        InputDevice device = event.getDevice();
        if (device == null || device.isVirtual()) {
            return false;
        }
        boolean external = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || device.isExternal();
        if (!external) {
            return false;
        }
        if (ControllerHandler.isRemoteControlDevice(device)) {
            return false;
        }
        int sources = device.getSources();
        if (GameMouseInput.isExcludedMouseDevice(false, sources, false, device.getName())
                || (sources & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD
                || GameMouseInput.isTrackpadDeviceName(device.getName())) {
            return false;
        }
        if (device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
            return false;
        }
        if (GameMouseInput.isExternalMouseOrRelativeCandidate(false, true, sources, false, device.getName())) {
            return true;
        }
        return hasAttachedMouseWithVidPid(device.getVendorId(), device.getProductId());
    }

    /**
     * Whether {@code event} comes from a mouse: a classified mouse navigation key, or any
     * external device sharing its VID:PID with an attached mouse (a composite mouse's
     * keyboard/consumer interface, which may report an alphabetic keyboard type).
     */
    private boolean isFromAttachedMouseDevice(KeyEvent event) {
        if (isMouseNavigationKeyEvent(event) || isMouseConsumerNavigationKeyEvent(event)) {
            return true;
        }
        InputDevice device = event.getDevice();
        if (device == null || device.isVirtual()) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && !device.isExternal()) {
            return false;
        }
        return hasAttachedMouseWithVidPid(device.getVendorId(), device.getProductId());
    }

    private static boolean hasAttachedMouseWithVidPid(int vendorId, int productId) {
        if (vendorId == 0 || productId == 0) {
            return false;
        }
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice candidate = InputDevice.getDevice(id);
            if (candidate == null) {
                continue;
            }
            if (candidate.getVendorId() != vendorId || candidate.getProductId() != productId) {
                continue;
            }
            int candidateSources = candidate.getSources();
            if ((candidateSources & InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD
                    || GameMouseInput.isTrackpadDeviceName(candidate.getName())) {
                continue;
            }
            boolean external = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || candidate.isExternal();
            if (GameMouseInput.isExternalMouseOrRelativeCandidate(
                    candidate.isVirtual(), external, candidateSources, false, candidate.getName())) {
                return true;
            }
        }
        return false;
    }

    private boolean handleMouseNavigationKey(KeyEvent event, boolean down) {
        int keyCode = event.getKeyCode();
        if (keyCode != KeyEvent.KEYCODE_BACK && keyCode != KeyEvent.KEYCODE_FORWARD) {
            return false;
        }
        if (event.getScanCode() == LINUX_SCAN_CODE_ESC) {
            return false;
        }

        if (isDedupableSyntheticNavKey(event)) {
            boolean pairedUp = !down
                    && (keyCode == KeyEvent.KEYCODE_BACK ? dedupedBackKeyDown : dedupedForwardKeyDown);
            if (pairedUp || isWithinMotionNavDedupWindow(keyCode, down, SystemClock.uptimeMillis())) {
                if (keyCode == KeyEvent.KEYCODE_BACK) {
                    dedupedBackKeyDown = down;
                } else {
                    dedupedForwardKeyDown = down;
                }
                return true;
            }
        }

        if (isMouseNavigationKeyEvent(event)) {
            // Mouse Back/Forward arriving without a preceding MotionEvent: when mouseNavButtons
            // is enabled, forward X1/X2 directly instead of dropping KEYCODE_FORWARD (nightjar#317).
            if (game.prefConfig.mouseNavButtons) {
                sendMouseNavigationKey(event, down);
            } else if (keyCode == KeyEvent.KEYCODE_BACK
                    && game.grabbedInput
                    && game.conn != null
                    && game.conn.canSendInput()) {
                if (down) {
                    if (event.getRepeatCount() == 0) {
                        game.conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_RIGHT);
                    }
                } else {
                    game.conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
                }
            }
            // Always return true, otherwise Back/Forward will be propagated
            // up to the parent, open the stream menu, or finish the activity.
            return true;
        }

        if (game.prefConfig.mouseNavButtons && isMouseConsumerNavigationKeyEvent(event)) {
            // Secondary HID consumer interfaces on composite 2.4GHz mice do not emit a
            // MotionEvent, so translate Back/Forward directly to X1/X2 while captured.
            sendMouseNavigationKey(event, down);
            return true;
        }

        return false;
    }

    private void sendMouseNavigationKey(KeyEvent event, boolean down) {
        if (game.grabbedInput && game.conn != null && game.conn.canSendInput() && (!down || event.getRepeatCount() == 0)) {
            game.touchInput.setMouseNavigationButton(event.getKeyCode(), down);
        }
    }

    private boolean canConsumeUngrabbedEscape(int keyCode) {
        return keyCode == KeyEvent.KEYCODE_ESCAPE
                && game.connected
                && game.streamMenu == null
                && game.spinner == null
                && (game.streamConnection == null || game.streamConnection.launchConfirmationDialog == null)
                && !isKeyboardOverlayVisible();
    }

    boolean handleKeyDown(KeyEvent event) {
        game.screenHold.noteInput();
        if (game.isSteamControllerLizardEvent(event.getDevice())) return true;
        boolean remote = routeAsRemoteKey(event);
        if (handleRemoteMenuKey(event, remote)) return true;
        // A key the keyboard took keeps being the keyboard's after it closed, so its repeats stay away from the game.
        if ((isPcKeyboardVisible() || pcKeyboardKeys.get(event.getKeyCode())) && handlePcKeyboardKey(event)) return true;
        if (game.magnifier.takes(event)) return true;
        if (handleStylusButtonKey(event, true)) return true;
        // Pass-through virtual navigation keys
        if ((event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }

        // Handle mouse-synthesized Back/Forward events and composite mouse HID consumer keys.
        if (handleMouseNavigationKey(event, true)) {
            return true;
        }

        if (handleHeldPictureKey(event)) return true;
        int keyCode = physicalKeyCode(event, remote);
        if (handlePhysicalBackMenuKey(event, keyCode)) return true;
        // Back as Guide for a handheld's Back that is not on its gamepad device
        if (game.connected && game.controllerHandler != null && game.controllerHandler.handleHandheldBackAsGuide(event)) return true;

        boolean handled = false;

        if (keyCode != KeyEvent.KEYCODE_META_LEFT && game.controllerHandler != null && !remote
                && ControllerHandler.isGameControllerDevice(event.getDevice())) {
            // Always try the controller handler first, unless it's an alphanumeric keyboard device.
            // Otherwise, controller handler will eat keyboard d-pad events.
            handled = game.controllerHandler.handleButtonDown(event);
        }

        // Try the keyboard handler if it wasn't handled as a game controller
        if (!handled) {
            if (Boolean.FALSE.equals(game.systemKeysToggled()) && (event.getKeyCode() == KeyEvent.KEYCODE_META_LEFT
                    || event.getKeyCode() == KeyEvent.KEYCODE_META_RIGHT)) {
                return false;
            }

            // Let this method take duplicate key down events
            if (shareLeftMeta(event, keyCode, true) || handleSpecialKeys(keyCode, true)) {
                return true;
            }

            // Pass through keyboard input if we're not grabbing, except Esc while connected without an
            // in-app dialog/Control Center: forward VK_ESCAPE instead of letting Android exit the Activity (nightjar#291).
            if (!game.grabbedInput) {
                if (canConsumeUngrabbedEscape(keyCode)) {
                    if (event.getRepeatCount() > 0) {
                        return true;
                    }
                    if (game.conn != null && game.conn.canSendInput() && game.keyboardTranslator != null) {
                        short translated = game.keyboardTranslator.translate(keyCode, event.getDeviceId());
                        if (translated != 0) {
                            sendTranslatedKey(event, keyCode, 0, translated, KeyboardPacket.KEY_DOWN);
                        }
                    }
                    return true;
                }
                return false;
            }
            if (game.keyboardTranslator == null || game.conn == null) {
                return false;
            }
            hostKeyboard.onInput(SystemClock.uptimeMillis());

            // We'll send it as a raw key event if we have a key mapping, otherwise we'll send it
            // as UTF-8 text (if it's a printable character).
            if (game.keyboardTranslator == null) {
                return false;
            }

            int scanCode = physicalScanCode(event);
            short translated = game.keyboardTranslator.translate(keyCode, scanCode, event.getDeviceId());
            if (translated == 0) {
                // Make sure it has a valid Unicode representation and it's not a dead character
                // (which we don't support). If those are true, we can send it as UTF-8 text.
                //
                // NB: We need to be sure this happens before the getRepeatCount() check because
                // UTF-8 events don't auto-repeat on the host side.
                int unicodeChar = event.getUnicodeChar();
                String text = KeyboardTranslator.textForCodePoint(unicodeChar);
                if (text != null) {
                    game.conn.sendUtf8Text(text);
                    return true;
                }

                return false;
            }

            // Eat repeat down events
            if (event.getRepeatCount() > 0) {
                return true;
            }

            sendTranslatedKey(event, keyCode, scanCode, translated, KeyboardPacket.KEY_DOWN);
        }

        return true;
    }

    boolean handleKeyUp(KeyEvent event) {
        game.screenHold.noteInput();
        if (game.isSteamControllerLizardEvent(event.getDevice())) return true;
        boolean remote = routeAsRemoteKey(event);
        if (handleRemoteMenuKey(event, remote)) return true;
        if ((pcKeyboardKeys.size() > 0 || isPcKeyboardVisible()) && handlePcKeyboardKey(event)) return true;
        if (game.magnifier.takes(event)) return true;
        if (handleStylusButtonKey(event, false)) return true;
        // Pass-through virtual navigation keys
        if ((event.getFlags() & KeyEvent.FLAG_VIRTUAL_HARD_KEY) != 0) {
            return false;
        }

        // Handle mouse-synthesized Back/Forward events and composite mouse HID consumer keys.
        if (handleMouseNavigationKey(event, false)) {
            return true;
        }

        if (handleHeldPictureKey(event)) return true;
        int keyCode = physicalKeyCode(event, remote);
        if (handlePhysicalBackMenuKey(event, keyCode)) return true;
        // Back as Guide for a handheld's Back that is not on its gamepad device
        if (game.connected && game.controllerHandler != null && game.controllerHandler.handleHandheldBackAsGuide(event)) return true;

        boolean handled = false;
        if (keyCode != KeyEvent.KEYCODE_META_LEFT && game.controllerHandler != null && !remote
                && ControllerHandler.isGameControllerDevice(event.getDevice())) {
            // Always try the controller handler first, unless it's an alphanumeric keyboard device.
            // Otherwise, controller handler will eat keyboard d-pad events.
            handled = game.controllerHandler.handleButtonUp(event);
        }

        // Try the keyboard handler if it wasn't handled as a game controller
        if (!handled) {
            if (shareLeftMeta(event, keyCode, false) || handleSpecialKeys(keyCode, false)) {
                return true;
            }

            // Pass through keyboard input if we're not grabbing, except Esc while connected without an
            // in-app dialog/Control Center (nightjar#291).
            if (!game.grabbedInput) {
                if (canConsumeUngrabbedEscape(keyCode)) {
                    if (game.conn != null && game.conn.canSendInput() && game.keyboardTranslator != null) {
                        short translated = game.keyboardTranslator.translate(keyCode, event.getDeviceId());
                        if (translated != 0) {
                            sendTranslatedKey(event, keyCode, 0, translated, KeyboardPacket.KEY_UP);
                        }
                    }
                    return true;
                }
                return false;
            }

            if (game.keyboardTranslator == null) {
                return false;
            }

            int scanCode = physicalScanCode(event);
            short translated = game.keyboardTranslator.translate(keyCode, scanCode, event.getDeviceId());
            if (translated == 0) {
                // If we sent this event as UTF-8 on key down, also report that it was handled
                // when we get the key up event for it.
                int unicodeChar = event.getUnicodeChar();
                return (unicodeChar & KeyCharacterMap.COMBINING_ACCENT) == 0 && (unicodeChar & KeyCharacterMap.COMBINING_ACCENT_MASK) != 0;
            }

            // Android cancels a held key when the window loses the keyboard.
            if (event.isCanceled()) maskLoneModifier();
            sendTranslatedKey(event, keyCode, scanCode, translated, KeyboardPacket.KEY_UP);
        }

        return true;
    }

    boolean handleKeyMultiple(KeyEvent event) {
        // We can receive keys from a software keyboard that don't correspond to any existing
        // KEYCODE value. Android will give those to us as an ACTION_MULTIPLE KeyEvent.
        //
        // Despite the fact that the Android docs say this is unused since API level 29, these
        // events are still sent as of Android 13 for the above case.
        //
        // For other cases of ACTION_MULTIPLE, we will not report those as handled so hopefully
        // they will be passed to us again as regular singular key events.
        if (event.getKeyCode() != KeyEvent.KEYCODE_UNKNOWN) {
            return false;
        }

        return game.handleTextInput(event.getCharacters());
    }

    boolean handleTextInput(CharSequence text) {
        game.screenHold.noteInput();
        if (!game.grabbedInput || game.conn == null || !game.conn.canSendInput()) {
            return false;
        }
        return KeyboardTranslator.sendTextInput(text, game.conn::sendUtf8Text,
                (key, direction) -> sendKeyboardInput(key, direction, (byte) 0,
                        MoonBridge.SS_KBE_FLAG_NON_NORMALIZED));
    }

    void toggleKeyboard() {
        toggleKeyboard(false);
    }

    void toggleKeyboard(boolean openBeforeMenu) {
        hostTextInput.toggleKeyboard(openBeforeMenu);
    }

    void togglePcKeyboard() {
        togglePcKeyboard(false);
    }

    void togglePcKeyboard(boolean systemKeyboardBeforeMenu) {
        pcKeyboard.togglePcKeyboard(systemKeyboardBeforeMenu);
    }

    boolean isPcKeyboardVisible() {
        return pcKeyboard.isPcKeyboardVisible();
    }

    void hidePcKeyboard() {
        pcKeyboard.hidePcKeyboard();
    }

    /**
     * A key of the modern controller's WASD stick, a Windows virtual-key code in the PC keyboard's form. It reaches
     * the PC only when no keyboard holds the same key, so either one letting go leaves it down while the other still
     * holds it; {@link #releaseKeyboardInput} lets it go with every other held key.
     */
    void sendOnScreenKey(int vk, boolean down) {
        if (!game.connected || game.conn == null || !game.conn.canSendInput()) return;
        short key = (short) (0x8000 | vk);
        synchronized (pressedKeys) {
            boolean changed = down ? stickPressedKeys.add(key) : stickPressedKeys.remove(key);
            if (changed && !pressedKeys.containsKey(key) && !customPressedKeys.containsKey(key)) {
                game.conn.sendKeyboardInput(key, down ? KeyboardPacket.KEY_DOWN : KeyboardPacket.KEY_UP,
                        (byte) (getModifierState() | customModifierState() | onScreenModifierState()), (byte) 0);
            }
        }
    }

    void sendPcKeyboardKey(int vk, boolean down, byte modifiers) {
        if (!game.connected || game.conn == null || !game.conn.canSendInput()) return;
        sendKeyboardInput((short) (0x8000 | vk), down ? KeyboardPacket.KEY_DOWN : KeyboardPacket.KEY_UP, modifiers, (byte) 0);
    }

    void closeSystemKeyboard() {
        hostTextInput.closeSystemKeyboard();
    }

    void hideSystemKeyboard() {
        hostTextInput.hideSystemKeyboard();
    }

    private boolean handlePcKeyboardKey(KeyEvent event) {
        return pcKeyboard.handlePcKeyboardKey(event);
    }

    void releasePcKeyboardPads() {
        pcKeyboard.releasePcKeyboardPads();
    }

    void handlePcKeyboardMotion(MotionEvent event) {
        pcKeyboard.handlePcKeyboardMotion(event);
    }

    void toggleKeyboardOverlay() {
        pcKeyboard.toggleKeyboardOverlay();
    }

    boolean isKeyboardOverlayVisible() {
        return pcKeyboard.isKeyboardOverlayVisible();
    }

    void hideKeyboardOverlay() {
        pcKeyboard.hideKeyboardOverlay();
    }

    /**
     * A shortcut chosen in the stream menu, run once the menu has closed: input is captured again for it, and a shortcut
     * that still cannot reach the PC says why instead of doing nothing.
     */
    void sendMenuShortcut(KeyboardShortcuts.Shortcut saved) {
        sendMenuShortcut(saved.keys(), saved);
    }

    void sendMenuShortcut(int... keys) {
        sendMenuShortcut(keys, null);
    }

    private void sendMenuShortcut(int[] keys, KeyboardShortcuts.Shortcut saved) {
        if (!game.foreground || !game.connected) return;
        if (!game.conn.canSendInput()) {
            android.widget.Toast.makeText(game, R.string.stream_shortcut_no_keyboard, android.widget.Toast.LENGTH_SHORT).show();
            return;
        }
        if (!game.grabbedInput) game.touchInput.setInputGrabState(true);
        if (!playback.start(keys, saved == null ? null : saved.macro)) {
            android.widget.Toast.makeText(game, R.string.stream_shortcut_not_sent, android.widget.Toast.LENGTH_SHORT).show();
        }
    }

    /**
     * Whether a controller combo may send a shortcut now: the stream has the focus, and neither the menu, the launch
     * curtain, an on-screen keyboard nor a layout editor is over it. Read from the USB drivers' threads too.
     */
    boolean takesPadShortcuts() {
        return game.foreground && game.connected && game.grabbedInput && game.desktopWindowFocused
                && game.streamMenu == null && !hostKeyboard.visible() && !isPcKeyboardVisible()
                && (game.streamConnection == null || !game.streamConnection.launchCurtain.isDown())
                && (game.gameTouchControls == null || !game.gameTouchControls.isEditing())
                && (game.modernController == null || !game.modernController.isEditing());
    }

    /** The shortcut of a controller combo; it says so when the PC cannot take keys now, as the menu's shortcuts do. */
    void sendPadShortcut(KeyboardShortcuts.Shortcut saved) {
        if (!game.foreground || !game.connected) return;
        if (!playback.start(saved.keys(), saved.macro)) {
            android.widget.Toast.makeText(game, R.string.stream_shortcut_not_sent, android.widget.Toast.LENGTH_SHORT).show();
        }
    }

    void sendPadShortcut(int... keys) {
        if (!game.foreground || !game.connected) return;
        if (!sendKeyboardShortcut(keys)) {
            android.widget.Toast.makeText(game, R.string.stream_shortcut_not_sent, android.widget.Toast.LENGTH_SHORT).show();
        }
    }

    /**
     * Presses {@code keys} on the PC, modifiers first whatever order they were saved in (older saved shortcuts kept
     * the typed order), holds them for {@link #SHORTCUT_HOLD_MS} and releases them in reverse; false when the stream
     * cannot take keys now.
     */
    boolean sendKeyboardShortcut(int... keys) {
        return playback.start(keys, null);
    }

    private int[] pressShortcut(int[] keys) {
        keys = modifiersFirst(keys);
        byte modifiers = getModifierState();
        int[] sent = new int[keys.length];
        int count = 0;
        for (int key : keys) {
            short code = game.keyboardTranslator.translate(key, -1);
            int mask = getModifierMask(key);
            modifiers |= (byte) (mask | (mask >> 8));
            if (!pressedKeys.containsKey(code)) {
                sendKeyboardInput(code, KeyboardPacket.KEY_DOWN, modifiers, (byte) 0);
                sent[count++] = key;
            }
        }
        return java.util.Arrays.copyOf(sent, count);
    }

    void cancelShortcutReleases() {
        pendingMacro = null;
        shortcutRelease.removeCallbacks(afterModifiers);
        playback.cancel();
    }

    // Lets go of a shortcut's keys in reverse, each with the modifiers still held then: the chord's own pressed before
    // it, and the physical ones.
    private void releaseShortcut(int[] keys) {
        if (game.keyboardTranslator == null) {
            return;
        }
        for (int i = keys.length - 1; i >= 0; i--) {
            byte modifiers = getModifierState();
            for (int j = 0; j < i; j++) {
                int mask = getModifierMask(keys[j]);
                modifiers |= (byte) (mask | (mask >> 8));
            }
            sendKeyboardInput(game.keyboardTranslator.translate(keys[i], -1), KeyboardPacket.KEY_UP, modifiers, (byte) 0);
        }
    }

    // A stable sort, as nightjar-policy's shortcuts::normalize_keys: modifiers keep their order, and so do the other keys.
    static int[] modifiersFirst(int[] keys) {
        int[] ordered = new int[keys.length];
        int at = 0;
        for (int key : keys) if (getModifierMask(key) != 0) ordered[at++] = key;
        for (int key : keys) if (getModifierMask(key) == 0) ordered[at++] = key;
        return ordered;
    }

    private void sendKeyboardInput(short key, byte direction, byte modifiers, byte flags) {
        synchronized (pressedKeys) {
            if (direction == KeyboardPacket.KEY_DOWN) {
                int vk = key & 0xFF;
                loneModifier = vk == 0xA4 || vk == 0xA5 || vk == 0x5B || vk == 0x5C;
                pressedKeys.put(key, flags);
            } else {
                pressedKeys.remove(key);
            }
            if (!customPressedKeys.containsKey(key) && !stickPressedKeys.contains(key)
                    && game.conn != null && game.conn.canSendInput()) {
                game.conn.sendKeyboardInput(key, direction, (byte)(modifiers | customModifierState() | onScreenModifierState()), flags);
            }
        }
    }

    byte onScreenModifierState() {
        int m = 0;
        for (short k : stickPressedKeys) {
            int vk = k & 0xFF;
            if (vk == 0xA0 || vk == 0xA1) m |= KeyboardPacket.MODIFIER_SHIFT;
            else if (vk == 0xA2 || vk == 0xA3) m |= KeyboardPacket.MODIFIER_CTRL;
            else if (vk == 0xA4 || vk == 0xA5) m |= KeyboardPacket.MODIFIER_ALT;
            else if (vk == 0x5B || vk == 0x5C) m |= KeyboardPacket.MODIFIER_META;
        }
        return (byte) m;
    }

    private byte customModifierState() {
        int modifiers = 0;
        for (int key : customPressedKeys.values()) {
            int mask = getModifierMask(key);
            modifiers |= mask | (mask >> 8);
        }
        return (byte)modifiers;
    }

    void sendCustomKey(int keyCode, boolean down) {
        if (game.keyboardTranslator == null) return;
        boolean canSend = game.conn != null && game.conn.canSendInput();
        if (down && !canSend) return;
        short key = game.keyboardTranslator.translate(keyCode, -1);
        synchronized (pressedKeys) {
            if (down) customPressedKeys.put(key, keyCode); else customPressedKeys.remove(key);
            if (canSend && !pressedKeys.containsKey(key) && !stickPressedKeys.contains(key)) {
                game.conn.sendKeyboardInput(key, down ? KeyboardPacket.KEY_DOWN : KeyboardPacket.KEY_UP,
                        (byte)(getModifierState() | customModifierState() | onScreenModifierState()), (byte)0);
            }
        }
    }

    void releaseKeyboardInput() {
        maskLoneModifier();
        loneModifier = false;
        game.stylusButtons.releaseAll();
        if (game.gameTouchControls != null) game.gameTouchControls.releaseInput();
        pcKeyboard.releaseAll();
        cancelShortcutReleases();
        boolean canSend = game.conn != null && game.conn.canSendInput();
        synchronized (pressedKeys) {
            // The stick's keys first: one a keyboard also holds goes up once, with the keyboard's below.
            for (short key : stickPressedKeys) {
                if (canSend && !pressedKeys.containsKey(key) && !customPressedKeys.containsKey(key)) {
                    game.conn.sendKeyboardInput(key, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
                }
            }
            stickPressedKeys.clear();
            for (short key : customPressedKeys.keySet()) {
                if (canSend && !pressedKeys.containsKey(key)) {
                    game.conn.sendKeyboardInput(key, KeyboardPacket.KEY_UP, (byte) 0, (byte) 0);
                }
            }
            customPressedKeys.clear();
            for (Map.Entry<Short, Byte> key : pressedKeys.entrySet()) {
                if (canSend) {
                    game.conn.sendKeyboardInput(key.getKey(), KeyboardPacket.KEY_UP, (byte) 0, key.getValue());
                }
            }
            pressedKeys.clear();
        }
        game.touchInput.releaseDesktopInput();
        leftMetaSources.clear();
        game.modifierFlags = 0;
        specialKeyCode = KeyEvent.KEYCODE_UNKNOWN;
        waitingForAllModifiersUp = false;
        if (game.getWindow() != null) {
            game.getWindow().getDecorView().removeCallbacks(game.toggleGrab);
        }
    }
}
