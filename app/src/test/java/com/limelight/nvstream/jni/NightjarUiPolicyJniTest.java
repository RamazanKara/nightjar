package com.limelight.nvstream.jni;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

/**
 * Every export of {@code protocol/android/src/policy_ui_70.rs} links and answers what
 * {@code nightjar-policy} decides, on the host library the unit tests load.
 */
public class NightjarUiPolicyJniTest {
    @Test
    public void aBrowserVisitLastsAnHourUpToAWeek() {
        int[] choices = NightjarUiPolicyJni.workBrowserChoices(true);
        assertArrayEquals(new int[] {3600, 14_400, 28_800, 86_400, 604_800}, choices);
        for (int seconds : choices) {
            assertEquals(seconds, NightjarUiPolicyJni.workBrowserSeconds(seconds, true));
            assertEquals(3600, NightjarUiPolicyJni.workBrowserSeconds(seconds, false));
        }
        assertArrayEquals(new int[] {3600}, NightjarUiPolicyJni.workBrowserChoices(false));
        for (int damaged : new int[] {-1, 0, 7200, Integer.MAX_VALUE}) {
            assertEquals(3600, NightjarUiPolicyJni.workBrowserSeconds(damaged, true));
        }
        assertEquals(3600, NightjarUiPolicyJni.workBrowserCodeSeconds());
        assertArrayEquals(new int[] {7, 0, 0}, NightjarUiPolicyJni.workBrowserTimeLeft(604_800_000L));
        assertArrayEquals(new int[] {0, 3, 59}, NightjarUiPolicyJni.workBrowserTimeLeft(14_339_000L));
    }

    @Test
    public void tiersLand() {
        assertEquals("live", NightjarUiPolicyJni.tierLand(true, false, false, false, false, false, null));
        assertEquals("live", NightjarUiPolicyJni.tierLand(true, false, false, false, false, false, "LIVE"));
        assertEquals("live", NightjarUiPolicyJni.tierLand(true, false, false, false, false, false, "LENS"));
        assertEquals("baked", NightjarUiPolicyJni.tierLand(true, false, false, false, false, true, null));
        assertEquals("solid", NightjarUiPolicyJni.tierLand(true, false, true, false, true, false, null));
        assertEquals("baked", NightjarUiPolicyJni.tierLand(true, false, false, false, false, false, "BAKED"));
        assertEquals("live", NightjarUiPolicyJni.tierLand(true, false, false, false, false, false, "SOLID"));
    }

    @Test
    public void viewportAndResolutionAnswer() {
        float[] tv = NightjarUiPolicyJni.viewportScale(1920f, 1080f, 0f, "tv", 100, false);
        assertEquals(9, tv.length);
        assertEquals(2f, tv[0], 1e-5f);
        float[] phone = NightjarUiPolicyJni.viewportScale(393f, 852f, 420f, "phone", 100, false);
        assertEquals(1f, phone[0], 0f);
        assertEquals(48f, phone[6], 0f);
        assertArrayEquals(new int[] {100, 1920, 1080, 85, 1632, 918, 75, 1440, 810, 67, 1280, 720, 50, 960, 540},
                NightjarUiPolicyJni.resolutionChoices(1920, 1080));
    }

    @Test
    public void glyphsAnswer() {
        assertEquals("button:B", NightjarUiPolicyJni.inputGlyph("pad", 0x057E, "go", false));
        assertEquals("button:×", NightjarUiPolicyJni.inputGlyph("pad", 0x054C, "go", false));
        assertEquals("remote_hold_ok:Hold OK", NightjarUiPolicyJni.inputGlyph("remote", 0, "more", false));
        assertNull(NightjarUiPolicyJni.inputGlyph("touch", 0, "go", false));
    }

    @Test
    public void feedbackAnswersAndIsSilentInAStream() {
        long limiter = NightjarUiPolicyJni.feedbackLimiterCreate();
        try {
            assertEquals("press|", NightjarUiPolicyJni.feedbackLimited(limiter, "confirm", false, true, false, 100));
            assertEquals("|", NightjarUiPolicyJni.feedbackLimited(limiter, "confirm", true, true, true, 200));
            assertEquals("tick|", NightjarUiPolicyJni.feedbackLimited(limiter, "focus_tick", false, true, false, 1000));
            assertEquals("|", NightjarUiPolicyJni.feedbackLimited(limiter, "focus_tick", false, true, false, 1020));
        } finally {
            NightjarUiPolicyJni.feedbackLimiterDestroy(limiter);
        }
    }

    @Test
    public void controlCenterCallAnswersJson() {
        assertEquals("{\"ok\":\"sheet\"}", NightjarUiPolicyJni.controlCenterCall(
                "{\"op\":\"placement\",\"form\":\"phone\",\"width_dp\":393,\"height_dp\":852}"));
        assertTrue(NightjarUiPolicyJni.controlCenterCall("nope").contains("\"error\":\"invalid\""));
        assertTrue(NightjarUiPolicyJni.controlCenterCall(null).contains("\"error\":\"invalid\""));
    }
}
