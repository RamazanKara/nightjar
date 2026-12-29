/** Checks Android key translation and text input. */
package com.limelight.binding.input;

import android.view.InputDevice;
import android.view.KeyEvent;
import com.limelight.nvstream.input.KeyboardPacket;
import org.junit.Test;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.*;

public class KeyboardTranslatorTest {
    @Test
    public void numpadEqualsUsesTheEqualsVirtualKey() {
        assertEquals((short) 0x80BB, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_NUMPAD_EQUALS));
    }

    @Test
    public void numpadAndPrintScreenHaveWindowsVirtualKeys() {
        assertEquals((short) 0x810D, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_NUMPAD_ENTER));
        assertEquals((short) 0x806C, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_NUMPAD_COMMA));
        assertEquals((short) 0x802C, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_SYSRQ));
        assertEquals(KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_SCREENSHOT),
                KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_SYSRQ));
        assertEquals(0, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_UNKNOWN));
    }

    @Test
    public void leftAndRightModifiersRemainDistinctIncludingAltGr() {
        assertEquals((short) 0x80A4, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_ALT_LEFT));
        assertEquals((short) 0x80A5, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_ALT_RIGHT));
        assertEquals((short) 0x80A2, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_CTRL_LEFT));
        assertEquals((short) 0x80A3, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_CTRL_RIGHT));
    }

    @Test
    public void unicodeKeepsSupplementaryCharactersAndRejectsDeadKeys() {
        assertEquals("é", KeyboardTranslator.textForCodePoint(0xe9));
        assertEquals("\uD83D\uDE00", KeyboardTranslator.textForCodePoint(0x1f600));
        for (int invalid : new int[] {0, -1, 0x80000065, 0xd800, 0xdfff, 0x110000}) {
            assertNull(KeyboardTranslator.textForCodePoint(invalid));
        }
    }

    @Test
    public void committedAndMultipleTextKeepsUnicodeIntact() {
        List<String> text = new ArrayList<>();
        assertTrue(KeyboardTranslator.sendTextInput("hello", text::add,
                (key, direction) -> fail("Printable text became a raw key")));
        assertTrue(KeyboardTranslator.sendTextInput(new StringBuilder("é\uD83D\uDE00中文"), text::add,
                (key, direction) -> fail("Unicode text became a raw key")));
        assertEquals(Arrays.asList("hello", "é\uD83D\uDE00中文"), text);
    }

    @Test
    public void backspaceAndEnterSendBalancedKeysInTextOrder() {
        List<Object> events = new ArrayList<>();
        assertTrue(KeyboardTranslator.sendTextInput("hello\b\nworld", events::add,
                (key, direction) -> {
                    events.add(key);
                    events.add(direction);
                }));
        assertEquals(Arrays.asList("hello", (short) 0x8008, KeyboardPacket.KEY_DOWN,
                (short) 0x8008, KeyboardPacket.KEY_UP, (short) 0x800D, KeyboardPacket.KEY_DOWN,
                (short) 0x800D, KeyboardPacket.KEY_UP, "world"), events);
        assertEquals((short) 0x8008, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_DEL));
        assertEquals((short) 0x800D, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_ENTER));
    }

    @Test
    public void carriageReturnLineFeedSendsOneEnterPerLineBreak() {
        List<Byte> directions = new ArrayList<>();
        assertTrue(KeyboardTranslator.sendTextInput("\r\n\r\n", text -> fail("Sent control text"),
                (key, direction) -> {
                    assertEquals((short) 0x800D, key.shortValue());
                    directions.add(direction);
                }));
        assertEquals(Arrays.asList(KeyboardPacket.KEY_DOWN, KeyboardPacket.KEY_UP,
                KeyboardPacket.KEY_DOWN, KeyboardPacket.KEY_UP), directions);
    }

    @Test
    public void missingOrEmptyTextSendsNothing() {
        assertFalse(KeyboardTranslator.sendTextInput(null, text -> fail("Sent null text"),
                (key, direction) -> fail("Sent a key for null text")));
        assertTrue(KeyboardTranslator.sendTextInput("", text -> fail("Sent empty text"),
                (key, direction) -> fail("Sent a key for empty text")));
    }

    @Test
    public void keyboardBackBecomesTheWindowsKeyOnlyWhenEnabled() {
        assertEquals(KeyEvent.KEYCODE_META_LEFT, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, true, false, false));
        assertEquals(KeyEvent.KEYCODE_BACK, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, false, false, false));
        // Back that is not from a keyboard keeps opening the stream menu.
        assertEquals(KeyEvent.KEYCODE_BACK, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, false, true, false, true));
        assertEquals((short) 0x805B, KeyboardTranslator.translateKeyCode(
                KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, true, false, false)));
    }

    // #50: the Esc key of many Android keyboards sends Back, which must reach the PC as Esc.
    @Test
    public void keyboardBackBecomesEscWhenSystemKeysGoToThePc() {
        assertEquals(KeyEvent.KEYCODE_ESCAPE, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, false, true, false));
        assertEquals((short) 0x801B, KeyboardTranslator.translateKeyCode(
                KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, false, true, false)));
        // Keyboard Back sends Windows key is the explicit choice and wins.
        assertEquals(KeyEvent.KEYCODE_META_LEFT, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, true, true, false));
        // Back that is not from a keyboard, or with the option off, stays Back.
        assertEquals(KeyEvent.KEYCODE_BACK, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, false, false, true, false));
        assertEquals(KeyEvent.KEYCODE_BACK, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_BACK, true, false, false, false));
    }

    @Test
    public void rightAltBecomesCommandAndLeftAltStaysAlt() {
        assertEquals(KeyEvent.KEYCODE_META_LEFT, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_ALT_RIGHT, false, false, false, true));
        assertEquals(KeyEvent.KEYCODE_ALT_RIGHT, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_ALT_RIGHT, false, false, false, false));
        assertEquals(KeyEvent.KEYCODE_ALT_LEFT, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_ALT_LEFT, false, true, false, true));
        assertEquals(KeyEvent.KEYCODE_C, KeyboardTranslator.remapPhysicalKey(KeyEvent.KEYCODE_C, true, true, false, true));
    }

    @Test
    public void onlyARealAlphabeticKeyboardCountsAsKeyboardBack() {
        int keyboard = InputDevice.SOURCE_KEYBOARD;
        assertTrue(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, true, false, keyboard));
        // Navigation bar or gesture and fallback keys, virtual devices, remotes and controllers.
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, true, false, true, false, keyboard));
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, true, true, false, keyboard));
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, false, false, keyboard));
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, true, true, keyboard));
        // The right-click Back some devices synthesize comes from the mouse.
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, true, false, InputDevice.SOURCE_MOUSE));
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, true, false, InputDevice.SOURCE_MOUSE_RELATIVE));
        // Composite keyboard+touchpad folios (e.g. Samsung Book Cover Keyboard) carry SOURCE_KEYBOARD alongside pointer bits (nightjar#291).
        assertTrue(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, true, false,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE));
        assertTrue(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_BACK, false, false, true, false,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_TOUCHPAD | InputDevice.SOURCE_MOUSE));
        assertFalse(KeyboardTranslator.isKeyboardBack(KeyEvent.KEYCODE_ESCAPE, false, false, true, false, keyboard));
    }

    @Test
    public void rightAltAsCommandDropsAltOnlyForRightAlt() {
        int right = KeyEvent.META_ALT_ON | KeyEvent.META_ALT_RIGHT_ON;
        int left = KeyEvent.META_ALT_ON | KeyEvent.META_ALT_LEFT_ON;
        int meta = KeyEvent.META_META_ON;
        assertEquals(right, KeyboardTranslator.remapRightAltState(right, false, true));
        assertEquals(meta, KeyboardTranslator.remapRightAltState(right, true, false));
        assertEquals(meta, KeyboardTranslator.remapRightAltState(KeyEvent.META_ALT_RIGHT_ON, true, false));
        assertEquals(left, KeyboardTranslator.remapRightAltState(left, true, false));
        assertEquals(left | meta, KeyboardTranslator.remapRightAltState(left | right, true, true));
        // A generic Alt flag belongs to a known held Right Alt, otherwise keep it.
        assertEquals(meta, KeyboardTranslator.remapRightAltState(KeyEvent.META_ALT_ON, true, true));
        assertEquals(KeyEvent.META_ALT_ON, KeyboardTranslator.remapRightAltState(KeyEvent.META_ALT_ON, true, false));
        assertEquals(KeyEvent.META_SHIFT_ON, KeyboardTranslator.remapRightAltState(KeyEvent.META_SHIFT_ON, false, false));
    }

    @Test
    public void iso102ndScanCodeMediaAndJapaneseKeysMapToWindowsVirtualKeys() {
        KeyboardTranslator translator = new KeyboardTranslator();
        assertEquals((short) 0x80E2, translator.translate(KeyEvent.KEYCODE_BACKSLASH, 86, -1));
        assertNotEquals((short) 0x80E2, translator.translate(KeyEvent.KEYCODE_BACKSLASH, 43, -1));
        assertEquals((short) 0x80B0, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_MEDIA_NEXT));
        assertEquals((short) 0x80B1, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_MEDIA_PREVIOUS));
        assertEquals((short) 0x80B2, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_MEDIA_STOP));
        assertEquals((short) 0x80B3, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE));
        assertEquals((short) 0x8015, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_KANA));
        assertEquals((short) 0x801C, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_HENKAN));
        assertEquals((short) 0x801D, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_MUHENKAN));
        assertEquals((short) 0x80F0, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_EISU));
        assertEquals((short) 0x80F2, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_KATAKANA_HIRAGANA));
        assertEquals((short) 0x80F3, KeyboardTranslator.translateKeyCode(KeyEvent.KEYCODE_ZENKAKU_HANKAKU));
    }

    @Test
    public void isoAndBackslashPositionsAreNormalizedEvenWithoutADeviceMap() {
        KeyboardTranslator translator = new KeyboardTranslator();
        for (int keyCode : new int[] {KeyEvent.KEYCODE_PLUS, KeyEvent.KEYCODE_BACKSLASH}) {
            assertEquals((short) 0x80E2, translator.translate(keyCode, 86, -1));
            assertTrue(translator.hasNormalizedMapping(keyCode, 86, -1));
        }
        assertEquals((short) 0x80DC, translator.translate(KeyEvent.KEYCODE_BACKSLASH, 43, -1));
        assertTrue(translator.hasNormalizedMapping(KeyEvent.KEYCODE_BACKSLASH, 43, -1));
        assertFalse(translator.hasNormalizedMapping(KeyEvent.KEYCODE_BACKSLASH, 0, -1));
        assertFalse(translator.hasNormalizedMapping(KeyEvent.KEYCODE_PLUS, 0, -1));
        assertEquals((short) 0x80BB, translator.translate(KeyEvent.KEYCODE_PLUS, 43, -1));
        assertEquals((short) 0x8041, translator.translate(KeyEvent.KEYCODE_A, 86, -1));
    }

    // nightjar#223: physical keyboards on Android 17 / OEM devices can report keycodes above getMaxKeyCode() or < 0.
    @Test
    public void keyboardMappingIgnoresOutOfBoundsDeviceKeyCodesWithoutCrashing() {
        int maxKeyCode = 315;
        KeyboardTranslator.KeyboardMapping mapping = new KeyboardTranslator.KeyboardMapping(null, maxKeyCode, loc -> {
            if (loc == KeyEvent.KEYCODE_Q) return KeyEvent.KEYCODE_A;
            if (loc == KeyEvent.KEYCODE_A) return KeyEvent.KEYCODE_Q;
            if (loc == KeyEvent.KEYCODE_W) return maxKeyCode + 1;
            if (loc == KeyEvent.KEYCODE_E) return 10000;
            if (loc == KeyEvent.KEYCODE_R) return -1;
            if (loc == KeyEvent.KEYCODE_T) return maxKeyCode;
            return KeyEvent.KEYCODE_UNKNOWN;
        });

        assertEquals(KeyEvent.KEYCODE_Q, mapping.getQwertyKeyCodeForDeviceKeyCode(KeyEvent.KEYCODE_A));
        assertEquals(KeyEvent.KEYCODE_A, mapping.getQwertyKeyCodeForDeviceKeyCode(KeyEvent.KEYCODE_Q));
        assertEquals(KeyEvent.KEYCODE_T, mapping.getQwertyKeyCodeForDeviceKeyCode(maxKeyCode));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, mapping.getQwertyKeyCodeForDeviceKeyCode(KeyEvent.KEYCODE_UNKNOWN));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, mapping.getQwertyKeyCodeForDeviceKeyCode(maxKeyCode + 1));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, mapping.getQwertyKeyCodeForDeviceKeyCode(10000));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, mapping.getQwertyKeyCodeForDeviceKeyCode(-1));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, mapping.getQwertyKeyCodeForDeviceKeyCode(Integer.MIN_VALUE));
        assertEquals(KeyEvent.KEYCODE_UNKNOWN, mapping.getQwertyKeyCodeForDeviceKeyCode(Integer.MAX_VALUE));
    }
}
