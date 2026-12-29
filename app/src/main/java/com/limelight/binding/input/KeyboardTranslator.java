/** Maps Android key events to the Windows virtual keys sent to the host. */
package com.limelight.binding.input;

import android.annotation.TargetApi;
import android.annotation.SuppressLint;
import android.hardware.input.InputManager;
import android.os.Build;
import android.util.SparseArray;
import android.view.InputDevice;
import android.view.KeyEvent;

import com.limelight.nvstream.input.KeyboardPacket;

import java.util.Arrays;
import java.util.function.BiConsumer;
import java.util.function.Consumer;
import java.util.function.IntUnaryOperator;

/**
 * Class to translate a Android key code into the codes GFE is expecting
 * @author Diego Waxemberg
 * @author Cameron Gutman
 */
public class KeyboardTranslator implements InputManager.InputDeviceListener {
    
    /**
     * GFE's prefix for every key code
     */
    private static final short KEY_PREFIX = (short) 0x80;
    
    public static final int VK_0 = 48;
    public static final int VK_9 = 57;
    public static final int VK_A = 65;
    public static final int VK_Z = 90;
    public static final int VK_NUMPAD0 = 96;
    public static final int VK_BACK_SLASH = 92;
    public static final int VK_CAPS_LOCK = 20;
    public static final int VK_CLEAR = 12;
    public static final int VK_COMMA = 44;
    public static final int VK_BACK_SPACE = 8;
    public static final int VK_EQUALS = 61;
    public static final int VK_ESCAPE = 27;
    public static final int VK_F1 = 112;
    public static final int VK_F13 = 0x7C;
    public static final int VK_END = 35;
    public static final int VK_HOME = 36;
    public static final int VK_NUM_LOCK = 144;
    public static final int VK_PAGE_UP = 33;
    public static final int VK_PAGE_DOWN = 34;
    public static final int VK_PLUS = 521;
    public static final int VK_CLOSE_BRACKET = 93;
    public static final int VK_SCROLL_LOCK = 145;
    public static final int VK_SEMICOLON = 59;
    public static final int VK_SLASH = 47;
    public static final int VK_SPACE = 32;
    public static final int VK_PRINTSCREEN = 0x2C;
    public static final int VK_TAB = 9;
    public static final int VK_LEFT = 37;
    public static final int VK_RIGHT = 39;
    public static final int VK_UP = 38;
    public static final int VK_DOWN = 40;
    public static final int VK_BACK_QUOTE = 192;
    public static final int VK_QUOTE = 222;
    public static final int VK_PAUSE = 19;

    static class KeyboardMapping {
        private final int[] deviceKeyCodeToQwertyKeyCode;

        @TargetApi(33)
        public KeyboardMapping(InputDevice device) {
            this(device, KeyEvent.getMaxKeyCode(), device::getKeyCodeForKeyLocation);
        }

        KeyboardMapping(InputDevice device, int maxKeyCode, IntUnaryOperator keyCodeForLocation) {
            this.deviceKeyCodeToQwertyKeyCode = new int[Math.max(0, maxKeyCode) + 1];

            // Any unmatched keycodes are treated as unknown
            Arrays.fill(deviceKeyCodeToQwertyKeyCode, KeyEvent.KEYCODE_UNKNOWN);

            for (int i = 0; i <= maxKeyCode; i++) {
                int deviceKeyCode = keyCodeForLocation.applyAsInt(i);
                if (deviceKeyCode > KeyEvent.KEYCODE_UNKNOWN
                        && deviceKeyCode < deviceKeyCodeToQwertyKeyCode.length) {
                    deviceKeyCodeToQwertyKeyCode[deviceKeyCode] = i;
                }
            }
        }

        public int getQwertyKeyCodeForDeviceKeyCode(int deviceKeyCode) {
            if (deviceKeyCode < 0 || deviceKeyCode >= deviceKeyCodeToQwertyKeyCode.length) {
                return KeyEvent.KEYCODE_UNKNOWN;
            }

            return deviceKeyCodeToQwertyKeyCode[deviceKeyCode];
        }
    }

    private final SparseArray<KeyboardMapping> keyboardMappings = new SparseArray<>();

    public KeyboardTranslator() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            for (int deviceId : InputDevice.getDeviceIds()) {
                InputDevice device = InputDevice.getDevice(deviceId);
                if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                    keyboardMappings.set(deviceId, new KeyboardMapping(device));
                }
            }
        }
    }

    public boolean hasNormalizedMapping(int keycode, int scanCode, int deviceId) {
        if (scanCodeKey(keycode, scanCode) != 0) {
            return true;
        }
        if (deviceId >= 0) {
            KeyboardMapping mapping = keyboardMappings.get(deviceId);
            if (mapping != null) {
                // Try to map this device-specific keycode onto a QWERTY layout.
                // GFE assumes incoming keycodes are from a QWERTY keyboard.
                int qwertyKeyCode = mapping.getQwertyKeyCodeForDeviceKeyCode(keycode);
                if (qwertyKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    return true;
                }
            }
        }

        return false;
    }

    /**
     * Translates the given keycode and returns the GFE keycode
     * @param keycode the code to be translated
     * @param deviceId InputDevice.getId() or -1 if unknown
     * @return a GFE keycode for the given keycode
     */
    @SuppressLint("InlinedApi")
    public short translate(int keycode, int deviceId) {
        return translate(keycode, 0, deviceId);
    }

    /** Translates a key event's keycode and Linux scan code into a host Windows virtual key. */
    @SuppressLint("InlinedApi")
    public short translate(int keycode, int scanCode, int deviceId) {
        short position = scanCodeKey(keycode, scanCode);
        return position != 0 ? position : translateInternal(keycode, deviceId);
    }

    // Generic.kl calls both positions BACKSLASH. Spain's layout calls the ISO key PLUS,
    // so the inverse device map can lose the other BACKSLASH entirely (nightjar#476).
    public static boolean isIso102nd(int keycode, int scanCode) {
        return scanCode == 86 && (keycode == KeyEvent.KEYCODE_BACKSLASH || keycode == KeyEvent.KEYCODE_PLUS);
    }

    private static short scanCodeKey(int keycode, int scanCode) {
        // Linux KEY_HOMEPAGE is the consumer Browser Home key (SDL AC_HOME on desktop).
        if (scanCode == 172 && keycode == KeyEvent.KEYCODE_HOME) {
            return (short) ((KEY_PREFIX << 8) | 0xAC);
        }
        if (isIso102nd(keycode, scanCode)) {
            return (short) ((KEY_PREFIX << 8) | 0xE2);
        }
        if (scanCode == 43 && keycode == KeyEvent.KEYCODE_BACKSLASH) {
            return translateKeyCode(KeyEvent.KEYCODE_BACKSLASH);
        }
        return 0;
    }

    @SuppressLint("InlinedApi")
    private short translateInternal(int keycode, int deviceId) {

        // If a device ID was provided, look up the keyboard mapping
        if (deviceId >= 0) {
            KeyboardMapping mapping = keyboardMappings.get(deviceId);
            if (mapping != null) {
                // Try to map this device-specific keycode onto a QWERTY layout.
                // GFE assumes incoming keycodes are from a QWERTY keyboard.
                int qwertyKeyCode = mapping.getQwertyKeyCodeForDeviceKeyCode(keycode);
                if (qwertyKeyCode != KeyEvent.KEYCODE_UNKNOWN) {
                    keycode = qwertyKeyCode;
                }
            }
        }
        
        return translateKeyCode(keycode);
    }

    /**
     * The Android key a physical keyboard key stands for once the keyboard options apply: Back on
     * a keyboard can send the Windows key or, as the Esc key of many keyboards made for Android
     * sends Back, Esc; Right Alt can act as Command (Windows) for macOS hosts.
     */
    public static int remapPhysicalKey(int keyCode, boolean keyboardBack, boolean backAsMeta,
                                       boolean backAsEscape, boolean rightAltAsMeta) {
        if (keyCode == KeyEvent.KEYCODE_BACK && keyboardBack && backAsMeta) {
            return KeyEvent.KEYCODE_META_LEFT;
        }
        if (keyCode == KeyEvent.KEYCODE_BACK && keyboardBack && backAsEscape) {
            return KeyEvent.KEYCODE_ESCAPE;
        }
        if (keyCode == KeyEvent.KEYCODE_ALT_RIGHT && rightAltAsMeta) {
            return KeyEvent.KEYCODE_META_LEFT;
        }
        return keyCode;
    }

    /**
     * Back from a real alphabetic keyboard, as opposed to a controller, a TV remote, the navigation
     * bar or gesture, or the synthetic Back some devices send for a right click.
     * Composite keyboard+touchpad folios (e.g. Samsung Book Cover Keyboard) can report
     * {@code SOURCE_KEYBOARD | SOURCE_MOUSE/TOUCHPAD}; requiring {@code SOURCE_KEYBOARD} already
     * excludes plain mouse right-click Back events without rejecting composite folios (nightjar#291).
     */
    public static boolean isKeyboardBack(int keyCode, boolean synthetic, boolean virtualDevice,
                                         boolean alphabeticKeyboard, boolean gameController, int source) {
        return keyCode == KeyEvent.KEYCODE_BACK && !synthetic && !virtualDevice && alphabeticKeyboard &&
                !gameController && (source & InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD;
    }

    /** Some keyboards report the modifier only on the chord key, others omit its side. */
    public static int remapRightAltState(int state, boolean enabled, boolean rightAltHeld) {
        if (!enabled || (!rightAltHeld && (state & KeyEvent.META_ALT_RIGHT_ON) == 0)) return state;
        state &= ~KeyEvent.META_ALT_RIGHT_ON;
        if ((state & KeyEvent.META_ALT_LEFT_ON) == 0) state &= ~KeyEvent.META_ALT_ON;
        return state | KeyEvent.META_META_ON;
    }

    public static String textForCodePoint(int codePoint) {
        if (codePoint <= 0 || !Character.isValidCodePoint(codePoint) ||
                (codePoint >= Character.MIN_SURROGATE && codePoint <= Character.MAX_SURROGATE)) {
            return null;
        }
        return new String(Character.toChars(codePoint));
    }

    public static boolean sendTextInput(CharSequence text, Consumer<String> sendText,
                                        BiConsumer<Short, Byte> sendKey) {
        if (text == null) {
            return false;
        }
        int start = 0;
        for (int i = 0; i < text.length(); i++) {
            char character = text.charAt(i);
            int keyCode;
            if (character == '\b') {
                keyCode = KeyEvent.KEYCODE_DEL;
            } else if (character == '\n' || character == '\r') {
                keyCode = KeyEvent.KEYCODE_ENTER;
            } else {
                continue;
            }
            if (i > start) {
                sendText.accept(text.subSequence(start, i).toString());
            }
            short translated = translateKeyCode(keyCode);
            sendKey.accept(translated, KeyboardPacket.KEY_DOWN);
            sendKey.accept(translated, KeyboardPacket.KEY_UP);
            if (character == '\r' && i + 1 < text.length() && text.charAt(i + 1) == '\n') {
                i++;
            }
            start = i + 1;
        }
        if (start < text.length()) {
            sendText.accept(text.subSequence(start, text.length()).toString());
        }
        return true;
    }

    @SuppressLint("InlinedApi")
    public static short translateKeyCode(int keycode) {
        int translated;
        // This is a poor man's mapping between Android key codes
        // and Windows VK_* codes. For all defined VK_ codes, see:
        // https://msdn.microsoft.com/en-us/library/windows/desktop/dd375731(v=vs.85).aspx
        if (keycode >= KeyEvent.KEYCODE_0 &&
            keycode <= KeyEvent.KEYCODE_9) {
            translated = (keycode - KeyEvent.KEYCODE_0) + VK_0;
        }
        else if (keycode >= KeyEvent.KEYCODE_A &&
                 keycode <= KeyEvent.KEYCODE_Z) {
            translated = (keycode - KeyEvent.KEYCODE_A) + VK_A;
        }
        else if (keycode >= KeyEvent.KEYCODE_NUMPAD_0 &&
                 keycode <= KeyEvent.KEYCODE_NUMPAD_9) {
            translated = (keycode - KeyEvent.KEYCODE_NUMPAD_0) + VK_NUMPAD0;
        }
        else if (keycode >= KeyEvent.KEYCODE_F1 &&
                 keycode <= KeyEvent.KEYCODE_F12) {
            translated = (keycode - KeyEvent.KEYCODE_F1) + VK_F1;
        }
        else if (keycode >= KeyEvent.KEYCODE_F13 &&
                 keycode <= KeyEvent.KEYCODE_F24) {
            translated = (keycode - KeyEvent.KEYCODE_F13) + VK_F13;
        }
        else {
            switch (keycode) {
            case KeyEvent.KEYCODE_ALT_LEFT:
                translated = 0xA4;
                break;

            case KeyEvent.KEYCODE_ALT_RIGHT:
                translated = 0xA5;
                break;
                
            case KeyEvent.KEYCODE_BACKSLASH:
                translated = 0xdc;
                break;
                
            case KeyEvent.KEYCODE_CAPS_LOCK:
                translated = VK_CAPS_LOCK;
                break;
                
            case KeyEvent.KEYCODE_CLEAR:
                translated = VK_CLEAR;
                break;
                
            case KeyEvent.KEYCODE_COMMA:
                translated = 0xbc;
                break;
                
            case KeyEvent.KEYCODE_CTRL_LEFT:
                translated = 0xA2;
                break;

            case KeyEvent.KEYCODE_CTRL_RIGHT:
                translated = 0xA3;
                break;
                
            case KeyEvent.KEYCODE_DEL:
                translated = VK_BACK_SPACE;
                break;
                
            case KeyEvent.KEYCODE_ENTER:
                translated = 0x0d;
                break;

            case KeyEvent.KEYCODE_NUMPAD_ENTER:
                // The keypad's own: the shared input queue sends it as Enter with the extended bit.
                translated = 0x10d;
                break;

            case KeyEvent.KEYCODE_PLUS:
            case KeyEvent.KEYCODE_EQUALS:
            case KeyEvent.KEYCODE_NUMPAD_EQUALS:
                translated = 0xbb;
                break;
                
            case KeyEvent.KEYCODE_ESCAPE:
                translated = VK_ESCAPE;
                break;
                
            case KeyEvent.KEYCODE_FORWARD_DEL:
                translated = 0x2e;
                break;
                
            case KeyEvent.KEYCODE_INSERT:
                translated = 0x2d;
                break;
                
            case KeyEvent.KEYCODE_LEFT_BRACKET:
                translated = 0xdb;
                break;

            case KeyEvent.KEYCODE_META_LEFT:
                translated = 0x5b;
                break;

            case KeyEvent.KEYCODE_META_RIGHT:
                translated = 0x5c;
                break;

            case KeyEvent.KEYCODE_MENU:
                translated = 0x5d;
                break;

            case KeyEvent.KEYCODE_MINUS:
                translated = 0xbd;
                break;
                
            case KeyEvent.KEYCODE_MOVE_END:
                translated = VK_END;
                break;
                
            case KeyEvent.KEYCODE_MOVE_HOME:
                translated = VK_HOME;
                break;
                
            case KeyEvent.KEYCODE_NUM_LOCK:
                translated = VK_NUM_LOCK;
                break;
                
            case KeyEvent.KEYCODE_PAGE_DOWN:
                translated = VK_PAGE_DOWN;
                break;
                
            case KeyEvent.KEYCODE_PAGE_UP:
                translated = VK_PAGE_UP;
                break;
                
            case KeyEvent.KEYCODE_PERIOD:
                translated = 0xbe;
                break;
                
            case KeyEvent.KEYCODE_RIGHT_BRACKET:
                translated = 0xdd;
                break;
                
            case KeyEvent.KEYCODE_SCROLL_LOCK:
                translated = VK_SCROLL_LOCK;
                break;
                
            case KeyEvent.KEYCODE_SEMICOLON:
                translated = 0xba;
                break;
                
            case KeyEvent.KEYCODE_SHIFT_LEFT:
                translated = 0xA0;
                break;

            case KeyEvent.KEYCODE_SHIFT_RIGHT:
                translated = 0xA1;
                break;
                
            case KeyEvent.KEYCODE_SLASH:
                translated = 0xbf;
                break;
                
            case KeyEvent.KEYCODE_SPACE:
                translated = VK_SPACE;
                break;
                
            case KeyEvent.KEYCODE_SYSRQ:
                // Android defines this as SysRq/PrntScrn
                translated = VK_PRINTSCREEN;
                break;
                
            case KeyEvent.KEYCODE_TAB:
                translated = VK_TAB;
                break;
                
            case KeyEvent.KEYCODE_DPAD_LEFT:
                translated = VK_LEFT;
                break;
                
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                translated = VK_RIGHT;
                break;
                
            case KeyEvent.KEYCODE_DPAD_UP:
                translated = VK_UP;
                break;
                
            case KeyEvent.KEYCODE_DPAD_DOWN:
                translated = VK_DOWN;
                break;
                
            case KeyEvent.KEYCODE_GRAVE:
                translated = VK_BACK_QUOTE;
                break;
                
            case KeyEvent.KEYCODE_APOSTROPHE:
                translated = 0xde;
                break;
                
            case KeyEvent.KEYCODE_BREAK:
                translated = VK_PAUSE;
                break;

            case KeyEvent.KEYCODE_NUMPAD_DIVIDE:
                translated = 0x6F;
                break;

            case KeyEvent.KEYCODE_NUMPAD_MULTIPLY:
                translated = 0x6A;
                break;

            case KeyEvent.KEYCODE_NUMPAD_SUBTRACT:
                translated = 0x6D;
                break;

            case KeyEvent.KEYCODE_NUMPAD_ADD:
                translated = 0x6B;
                break;

            case KeyEvent.KEYCODE_NUMPAD_DOT:
                translated = 0x6E;
                break;

            case KeyEvent.KEYCODE_NUMPAD_COMMA:
                translated = 0x6C;
                break;

            case KeyEvent.KEYCODE_PRINT:
                translated = 0x2A;
                break;

            case KeyEvent.KEYCODE_SCREENSHOT:
                translated = 0x2C;
                break;

            case KeyEvent.KEYCODE_MEDIA_NEXT:
                translated = 0xB0;
                break;

            case KeyEvent.KEYCODE_MEDIA_PREVIOUS:
                translated = 0xB1;
                break;

            case KeyEvent.KEYCODE_MEDIA_STOP:
                translated = 0xB2;
                break;

            case KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE:
            case KeyEvent.KEYCODE_MEDIA_PLAY:
            case KeyEvent.KEYCODE_MEDIA_PAUSE:
                translated = 0xB3;
                break;

            case KeyEvent.KEYCODE_KANA:
                translated = 0x15;
                break;

            case KeyEvent.KEYCODE_HENKAN:
                translated = 0x1C;
                break;

            case KeyEvent.KEYCODE_MUHENKAN:
                translated = 0x1D;
                break;

            case KeyEvent.KEYCODE_EISU:
                translated = 0xF0;
                break;

            case KeyEvent.KEYCODE_KATAKANA_HIRAGANA:
                translated = 0xF2;
                break;

            case KeyEvent.KEYCODE_ZENKAKU_HANKAKU:
                translated = 0xF3;
                break;

            default:
                return 0;
            }
        }
        
        return (short) ((KEY_PREFIX << 8) | translated);
    }

    @Override
    public void onInputDeviceAdded(int index) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InputDevice device = InputDevice.getDevice(index);
            if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                keyboardMappings.put(index, new KeyboardMapping(device));
            }
        }
    }

    @Override
    public void onInputDeviceRemoved(int index) {
        keyboardMappings.remove(index);
    }

    @Override
    public void onInputDeviceChanged(int index) {
        keyboardMappings.remove(index);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            InputDevice device = InputDevice.getDevice(index);
            if (device != null && device.getKeyboardType() == InputDevice.KEYBOARD_TYPE_ALPHABETIC) {
                keyboardMappings.set(index, new KeyboardMapping(device));
            }
        }
    }
}
