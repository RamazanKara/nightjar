package com.limelight.binding.video;

import org.junit.Test;
import static org.junit.Assert.*;

public class DisplayFrameRatePolicyTest {
    @Test
    public void android15AndOlderCannotEnableArr() {
        for (int sdk : new int[] {21, 30, 31, 34, 35}) {
            assertFalse(DisplayFrameRatePolicy.useAdaptiveRefreshRate(sdk, true, false));
            assertFalse(DisplayFrameRatePolicy.useAdaptiveRefreshRate(sdk, true, true));
        }
    }

    @Test
    public void android16RequiresArrSupport() {
        for (int sdk : new int[] {36, 37}) {
            assertTrue(DisplayFrameRatePolicy.useAdaptiveRefreshRate(sdk, true, true));
            assertFalse(DisplayFrameRatePolicy.useAdaptiveRefreshRate(sdk, true, false));
            assertFalse(DisplayFrameRatePolicy.useAdaptiveRefreshRate(sdk, false, true));
        }
    }

    @Test
    public void streamRequestRoundsPanelMaximumWithinHostLimits() {
        assertEquals(120, DisplayFrameRatePolicy.streamFrameRate(119.88f));
        assertEquals(144, DisplayFrameRatePolicy.streamFrameRate(144));
        assertEquals(1000, DisplayFrameRatePolicy.streamFrameRate(1200));
        assertEquals(1, DisplayFrameRatePolicy.streamFrameRate(0.5f));
    }

    @Test
    public void contentRateVoteNeedsTheSettingARubylightHostAndASeamlessSurface() {
        assertTrue(DisplayFrameRatePolicy.followsContentRate(31, true, true, false, false));
        assertTrue(DisplayFrameRatePolicy.followsContentRate(30, true, true, false, false));
        assertTrue(DisplayFrameRatePolicy.followsContentRate(36, true, true, false, false));
        // Off, and a host that sends no clock sync (Sunshine, GFE, older Rubylight).
        assertFalse(DisplayFrameRatePolicy.followsContentRate(31, false, true, false, false));
        assertFalse(DisplayFrameRatePolicy.followsContentRate(31, true, false, false, false));
        // Below API 30 there is no frame rate vote.
        assertFalse(DisplayFrameRatePolicy.followsContentRate(29, true, true, false, false));
        assertFalse(DisplayFrameRatePolicy.followsContentRate(21, true, true, false, false));
        // ARR keeps the stream rate vote.
        assertFalse(DisplayFrameRatePolicy.followsContentRate(36, true, true, true, false));
        assertFalse(DisplayFrameRatePolicy.followsContentRate(36, true, true, true, true));
    }

    @Test
    public void vrrWithoutArrFollowsTheContentRateWithoutTheSetting() {
        // Android before 16 (ANDROID_TOO_OLD) and a panel without ARR (PANEL_WITHOUT_ARR):
        // the panel maximum alone judders, so the game's rate is followed, setting or not.
        for (int sdk : new int[] {30, 31, 33, 35, 36}) {
            boolean arr = DisplayFrameRatePolicy.useAdaptiveRefreshRate(sdk, true, false);
            assertFalse(arr);
            assertTrue(DisplayFrameRatePolicy.followsContentRate(sdk, false, true, arr, true));
            assertTrue(DisplayFrameRatePolicy.followsContentRate(sdk, true, true, arr, true));
        }
        // Still only with a host's frame times and a seamless vote.
        assertFalse(DisplayFrameRatePolicy.followsContentRate(33, false, false, false, true));
        assertFalse(DisplayFrameRatePolicy.followsContentRate(29, false, true, false, true));
        // Under ARR it stays off.
        assertTrue(DisplayFrameRatePolicy.useAdaptiveRefreshRate(36, true, true));
        assertFalse(DisplayFrameRatePolicy.followsContentRate(36, false, true, true, true));
    }

    @Test
    public void theRendererTracksTheContentRateForVrrOrTheSettingWithLowerRefresh() {
        assertTrue(DisplayFrameRatePolicy.tracksContentRate(true, true, false));
        assertFalse(DisplayFrameRatePolicy.tracksContentRate(true, false, false));
        assertFalse(DisplayFrameRatePolicy.tracksContentRate(false, true, false));
        // VRR turns lower refresh off and stands in for both.
        assertTrue(DisplayFrameRatePolicy.tracksContentRate(false, false, true));
        assertTrue(DisplayFrameRatePolicy.tracksContentRate(true, false, true));
    }

    @Test
    public void withoutTheOptInAVrrGameWhoseRateDividesThePanelMaximumStaysThere() {
        // 60 on 60 Hz would hold each frame for the next 16.7 ms refresh instead of 8.3 ms.
        float[] seamless = {120f, 60f};
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(60f, 120f, false, seamless), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(59.94f, 120f, false, seamless), 0f);
        // A measured rate a hair above 60 is still 60, not a lone 60.02 Hz vote.
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(60.4f, 120f, false, seamless), 0f);
        // 30, 40 and 24 divide 120: the panel maximum.
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(30f, 120f, false, seamless), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(40f, 120f, false, seamless), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(24f, 120f, false, seamless), 0f);
    }

    @Test
    public void withoutTheOptInAVrrGameThatWouldJudderGetsASeamlessMultiple() {
        float[] seamless = {120f, 60f, 90f};
        // 90 fps judders at 120: 90 is seamless.
        assertEquals(90f, DisplayFrameRatePolicy.vrrContentVote(90f, 120f, false, seamless), 0f);
        // 45 fps doubles to 90.
        assertEquals(90f, DisplayFrameRatePolicy.vrrContentVote(45f, 120f, false, seamless), 0f);
        // 50 fps would need 100 Hz, which the panel lacks: the maximum.
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(50f, 120f, false, seamless), 0f);
        // 90 reached only with a blank is not voted.
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(90f, 120f, false, new float[] {120f, 60f}), 0f);
        // Never above the panel maximum.
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(144f, 120f, false, seamless), 0f);
        // No game rate or no panel maximum: nothing to change.
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(0f, 120f, false, seamless), 0f);
    }

    @Test
    public void withTheOptInAVrrVoteIsTheVoteWithoutVrr() {
        // A lower refresh rate allowed: the game's rate, as contentVote gives it without VRR.
        float[] seamless = {120f, 60f, 90f};
        assertEquals(60f, DisplayFrameRatePolicy.vrrContentVote(60f, 120f, true, seamless), 0f);
        assertEquals(DisplayFrameRatePolicy.contentVote(60f, 120f, true, 120f),
                DisplayFrameRatePolicy.vrrContentVote(60f, 120f, true, seamless), 0f);
        assertEquals(90f, DisplayFrameRatePolicy.vrrContentVote(90f, 120f, true, seamless), 0f);
        assertEquals(50f, DisplayFrameRatePolicy.vrrContentVote(50f, 120f, true, seamless), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.vrrContentVote(144f, 120f, true, seamless), 0f);
    }

    @Test
    public void aVrrVoteIsTheMatchingModesRate() {
        // A game measured at 44.75 fps doubles to 89.5: the vote is the 90 Hz mode itself.
        float[] seamless = {120f, 60f, 90f};
        assertEquals(90f, DisplayFrameRatePolicy.vrrContentVote(44.75f, 120f, false, seamless), 0f);
        assertEquals(90f, DisplayFrameRatePolicy.vrrContentVote(89.6f, 120f, false, seamless), 0f);
        assertEquals(59.94f, DisplayFrameRatePolicy.vrrContentVote(59.9f, 100f, false, new float[] {100f, 59.94f}), 0f);
    }

    @Test
    public void aVrrGameOnAFixedPanelKeepsThePanelMaximumAndNoMismatch() {
        // Retroid Pocket 6: one 120 Hz mode, a game at 90. And a 60 Hz phone with a game at 45.
        float[][] panels = {{120f, 90f}, {60f, 45f}};
        for (float[] panel : panels) {
            float maximum = panel[0];
            float vote = DisplayFrameRatePolicy.vrrContentVote(panel[1], maximum, false, new float[] {maximum});
            assertEquals(maximum, vote, 0f);
            RefreshSwitchDiagnosis.PanelMode only = new RefreshSwitchDiagnosis.PanelMode(1, 1920, 1080, maximum, null);
            for (int sdk : new int[] {30, 33}) {
                assertFalse(RefreshSwitchDiagnosis.diagnose(sdk, vote, true, only,
                        java.util.Collections.singletonList(only), RefreshSwitchDiagnosis.Conditions.NONE).mismatch());
            }
        }
    }

    @Test
    public void arrVotesTheStreamRateNeverZeroNorAboveThePanel() {
        assertEquals(120f, DisplayFrameRatePolicy.arrVote(120f, 120f), 0f);
        assertEquals(90f, DisplayFrameRatePolicy.arrVote(90f, 120f), 0f);
        assertEquals(59.94f, DisplayFrameRatePolicy.arrVote(59.94f, 120f), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.arrVote(144f, 120f), 0f);
        // No stream rate yet: the panel maximum, which VRR streams at.
        assertEquals(120f, DisplayFrameRatePolicy.arrVote(0f, 120f), 0f);
        // An unknown panel maximum does not cap.
        assertEquals(144f, DisplayFrameRatePolicy.arrVote(144f, 0f), 0f);
    }

    @Test
    public void arrHalfRateIsFlaggedAfterThreeSecondsAndClearsAtOnce() {
        DisplayFrameRatePolicy.ArrHalfRateCheck check = new DisplayFrameRatePolicy.ArrHalfRateCheck();
        // 120 fps rendered, 60 presented, the display at 60: Android's 60 Hz cap for games.
        assertFalse(check.update(0, 120f, 60f, 60f, 120f));
        assertFalse(check.update(1_000, 119f, 61f, 60f, 120f));
        assertFalse(check.update(2_999, 120f, 59f, 60f, 120f));
        assertTrue(check.update(3_000, 120f, 60f, 60f, 120f));
        assertTrue(check.flagged());
        assertTrue(check.update(4_000, 120f, 60f, 60f, 120f));
        // The screen shows the rendered frames again: cleared on the first sample.
        assertFalse(check.update(5_000, 120f, 118f, 120f, 120f));
        assertFalse(check.flagged());
        // A broken run starts over.
        assertFalse(check.update(6_000, 120f, 60f, 60f, 120f));
        assertFalse(check.update(7_000, 120f, 100f, 60f, 120f));
        assertFalse(check.update(8_000, 120f, 60f, 60f, 120f));
        assertFalse(check.update(10_999, 120f, 60f, 60f, 120f));
        assertTrue(check.update(11_000, 120f, 60f, 60f, 120f));
        check.reset();
        assertFalse(check.flagged());
        assertFalse(check.update(12_000, 120f, 60f, 60f, 120f));
        // A device that stops reporting presented frames clears the flag: no evidence left.
        assertFalse(check.update(16_000, 120f, -1f, 60f, 120f));
        assertFalse(check.flagged());
    }

    @Test
    public void onlyAboutHalfOfTheRenderedFramesCountsAsHalf() {
        assertTrue(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 60f, 60f, 120f));
        assertTrue(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(144f, 72f, 72f, 144f));
        assertTrue(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 50f, 60f, 120f));
        assertTrue(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 70f, 60f, 120f));
        // Full rate, a few drops, or a third are not half.
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 120f, 60f, 120f));
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 100f, 60f, 120f));
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 40f, 60f, 120f));
        // Too few frames to judge.
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(30f, 15f, 60f, 120f));
    }

    @Test
    public void noPresentedCountMeansNoVerdict() {
        // rates[2] = -1: the rendered rate stands in on the overlay, but cannot show a cap.
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, -1f, 60f, 120f));
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(60f, -1f, 60f, 120f));
    }

    @Test
    public void framesTheClientDropsAreNotBlamedOnAndroid() {
        // 120 fps received but 60 rendered (a slow decoder), all 60 presented: not half.
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(60f, 60f, 120f, 120f));
    }

    @Test
    public void wifiPairsOnAFullRateScreenAreNotACap() {
        // Frames arriving two at a time: the compositor shows the newer of each pair, so half are
        // presented while the display runs at the full 120 Hz.
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 60f, 120f, 120f));
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 60f, 90f, 120f));
        // The display at about half the stream rate is the cap.
        assertTrue(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 60f, 60f, 120f));
        // An unknown display or stream rate cannot tell a cap from Wi-Fi pairs: nothing is said.
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 60f, 0f, 120f));
        assertFalse(DisplayFrameRatePolicy.ArrHalfRateCheck.isHalf(120f, 60f, 60f, 0f));
    }

    @Test
    public void contentVoteMayLowerTheRateOnlyWhereLowerRefreshIsAllowed() {
        // 120 Hz panel, a 120 fps stream whose game runs at 60: lowering is the point of the vote.
        assertEquals(60f, DisplayFrameRatePolicy.contentVote(60f, 120f, true, 120f), 0f);
        // With "Allow lower refresh rate" off the vote stays at the mode that setting keeps.
        assertEquals(120f, DisplayFrameRatePolicy.contentVote(60f, 120f, false, 120f), 0f);
        // A game faster than the base vote raises it either way, up to the panel maximum.
        assertEquals(90f, DisplayFrameRatePolicy.contentVote(90f, 60f, false, 120f), 0f);
        assertEquals(90f, DisplayFrameRatePolicy.contentVote(90f, 60f, true, 120f), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.contentVote(144f, 60f, true, 120f), 0f);
        // An unknown panel maximum does not cap.
        assertEquals(144f, DisplayFrameRatePolicy.contentVote(144f, 60f, true, 0f), 0f);
    }

    @Test
    public void contentRateVotesOncePerTwoSecondsAndOnlyOnARealChange() {
        DisplayFrameRatePolicy.ContentRateVote vote = new DisplayFrameRatePolicy.ContentRateVote();
        // No content rate yet.
        assertEquals(0f, vote.next(0, 0), 0f);
        assertEquals(60f, vote.next(100, 60_000), 0f);
        // Within 3%: no change, now or later (59.94 against 60 is the usual noise).
        assertEquals(0f, vote.next(300, 59_940), 0f);
        assertEquals(0f, vote.next(9_000, 61_500), 0f);
        // A real change inside 2 s of the last vote waits, and is not lost.
        assertEquals(0f, vote.next(1_900, 90_000), 0f);
        assertEquals(0f, vote.next(2_099, 90_000), 0f);
        assertEquals(90f, vote.next(2_100, 90_000), 0f);
        assertEquals(0f, vote.next(2_200, 90_000), 0f);
        // The rate dropping out (tracker lost it) votes nothing and keeps the last vote.
        assertEquals(0f, vote.next(5_000, 0), 0f);
        // 3% hysteresis: 92 is inside it from 90, 93 is past it.
        assertEquals(0f, vote.next(9_000, 92_000), 0f);
        assertEquals(93f, vote.next(9_000, 93_000), 0f);
    }

    @Test
    public void contentRateVoteIsRepeatedAfterSomethingElseReplacedIt() {
        DisplayFrameRatePolicy.ContentRateVote vote = new DisplayFrameRatePolicy.ContentRateVote();
        assertEquals(90f, vote.next(0, 90_000), 0f);
        assertEquals(0f, vote.next(500, 90_000), 0f);
        // A new surface or stream rate made the base vote: the same content rate votes again,
        // still no sooner than 2 s after the last content vote.
        vote.invalidate();
        assertEquals(0f, vote.next(1_000, 90_000), 0f);
        assertEquals(90f, vote.next(2_000, 90_000), 0f);
        vote.invalidate();
        assertEquals(0f, vote.next(3_999, 90_000), 0f);
        assertEquals(90f, vote.next(4_000, 90_000), 0f);
    }

    @Test
    public void contentRateVoteIsWithdrawnWhenTheGameStopsHoldingARate() {
        DisplayFrameRatePolicy.ContentRateVote vote = new DisplayFrameRatePolicy.ContentRateVote();
        // Nothing voted: nothing to withdraw.
        assertFalse(vote.withdraw(0, 0));
        assertEquals(90f, vote.next(0, 90_000), 0f);
        // A rate still reported is not withdrawn; an unreported one only 2 s after the vote.
        assertFalse(vote.withdraw(5_000, 90_000));
        assertFalse(vote.withdraw(1_999, 0));
        assertTrue(vote.withdraw(2_000, 0));
        // Once withdrawn it is not withdrawn again, and the next steady rate votes again.
        assertFalse(vote.withdraw(3_000, 0));
        assertEquals(0f, vote.next(3_000, 60_000), 0f);
        assertEquals(60f, vote.next(4_000, 60_000), 0f);
    }

    @Test
    public void aVrrRequestThatArrCannotServeSaysWhyItFellBackToTheTopRate() {
        // Not asked for: nothing to explain, whatever the device is.
        for (int sdk : new int[] {30, 36}) {
            assertEquals(DisplayFrameRatePolicy.ArrState.NOT_REQUESTED, DisplayFrameRatePolicy.arrState(sdk, false, true));
            assertEquals(DisplayFrameRatePolicy.ArrState.NOT_REQUESTED, DisplayFrameRatePolicy.arrState(sdk, false, false));
        }
        // Before Android 16 there is no ARR, with or without a capable panel.
        for (int sdk : new int[] {21, 30, 31, 34, 35}) {
            assertEquals(DisplayFrameRatePolicy.ArrState.ANDROID_TOO_OLD, DisplayFrameRatePolicy.arrState(sdk, true, true));
            assertEquals(DisplayFrameRatePolicy.ArrState.ANDROID_TOO_OLD, DisplayFrameRatePolicy.arrState(sdk, true, false));
        }
        // On Android 16 the panel decides.
        assertEquals(DisplayFrameRatePolicy.ArrState.IN_USE, DisplayFrameRatePolicy.arrState(36, true, true));
        assertEquals(DisplayFrameRatePolicy.ArrState.PANEL_WITHOUT_ARR, DisplayFrameRatePolicy.arrState(36, true, false));
        assertEquals(DisplayFrameRatePolicy.ArrState.PANEL_WITHOUT_ARR, DisplayFrameRatePolicy.arrState(37, true, false));
    }

    private static RefreshSwitchDiagnosis.PanelMode mode(int id, int width, int height, float hz, float... alternatives) {
        return new RefreshSwitchDiagnosis.PanelMode(id, width, height, hz, alternatives);
    }

    @Test
    public void topRateLeavesOutRatesOnlyASmallerModeOffers() {
        // nightjar#7: a TV box at 4K60 that also lists 1080p at 120 Hz. A 4K stream asked the PC for 120 fps
        // under VRR while the screen stayed at 60 Hz, so half the frames could never show.
        RefreshSwitchDiagnosis.PanelMode uhd60 = mode(1, 3840, 2160, 60f);
        java.util.List<RefreshSwitchDiagnosis.PanelMode> tv = java.util.Arrays.asList(uhd60,
                mode(2, 3840, 2160, 59.94f), mode(3, 3840, 2160, 50f), mode(4, 1920, 1080, 120f), mode(5, 1920, 1080, 60f));
        assertEquals(60f, DisplayFrameRatePolicy.maxRefreshRate(uhd60, tv, 3840, 2160), 0f);
        // A stream the 1080p mode holds whole may still use it, as without VRR above 60 fps.
        assertEquals(120f, DisplayFrameRatePolicy.maxRefreshRate(uhd60, tv, 1920, 1080), 0f);
        // Without a stream size every mode counts, as maxRefreshRate(Display) always did.
        assertEquals(120f, DisplayFrameRatePolicy.maxRefreshRate(uhd60, tv, 0, 0), 0f);
    }

    @Test
    public void topRateCountsTheCurrentSizeAndSeamlessAlternatives() {
        // A phone listed in portrait: its own size always counts, alternatives included.
        RefreshSwitchDiagnosis.PanelMode phone60 = mode(1, 1080, 2400, 60f, 120f);
        java.util.List<RefreshSwitchDiagnosis.PanelMode> phone = java.util.Arrays.asList(phone60, mode(2, 1080, 2400, 120f, 60f));
        assertEquals(120f, DisplayFrameRatePolicy.maxRefreshRate(phone60, phone, 2560, 1440), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.maxRefreshRate(phone60, java.util.Collections.singletonList(phone60), 1920, 1080), 0f);
        // A panel resting at WQHD 60 Hz with 120 Hz only at FHD: a 1080p stream fits FHD, a 1440p stream does not.
        RefreshSwitchDiagnosis.PanelMode wqhd60 = mode(1, 1440, 3200, 60f);
        java.util.List<RefreshSwitchDiagnosis.PanelMode> wqhd = java.util.Arrays.asList(wqhd60, mode(2, 1080, 2400, 120f));
        assertEquals(120f, DisplayFrameRatePolicy.maxRefreshRate(wqhd60, wqhd, 1920, 1080), 0f);
        assertEquals(60f, DisplayFrameRatePolicy.maxRefreshRate(wqhd60, wqhd, 2560, 1440), 0f);
    }

    @Test
    public void aVrrStreamNeverLowersTheRateChosenInSettingsToTheCurrentMode() {
        // nightjar#231: a 1440p VRR stream asked at 120 on a Hisense Pentonic TV. The mode list
        // reports the 4K60 UI mode (or 120 Hz only at 1080p), so the size-filtered top is 60; the
        // vote must still be 120, and the diagnosis then reports a screen that did not follow.
        assertEquals(120f, DisplayFrameRatePolicy.vrrTargetHz(120f, 60.000004f, 120f), 0f);
        // Nothing proves the screen takes the asked rate anywhere: its own top stands.
        assertEquals(60f, DisplayFrameRatePolicy.vrrTargetHz(120f, 60f, 60f), 0f);
        // An unknown top at any size leaves the request standing.
        assertEquals(120f, DisplayFrameRatePolicy.vrrTargetHz(120f, 60f, 0f), 0f);
        // The screen's top rate still raises a lower request, as VRR always has.
        assertEquals(120f, DisplayFrameRatePolicy.vrrTargetHz(60f, 120f, 120f), 0f);
        assertEquals(60f, DisplayFrameRatePolicy.vrrTargetHz(30f, 60f, 60f), 0f);
        assertEquals(120f, DisplayFrameRatePolicy.vrrRefreshRate(true, false, 120, 60.000004f, 120f), 0f);
        // ARR chooses its own rate: its panel maximum stays the stream's rate.
        assertEquals(60f, DisplayFrameRatePolicy.vrrRefreshRate(true, true, 120, 60f, 120f), 0f);
        // Without VRR nothing changes.
        assertEquals(60f, DisplayFrameRatePolicy.vrrRefreshRate(false, false, 120, 60f, 120f), 0f);
    }

    @Test
    public void aModeFitsTheStreamInEitherOrientation() {        assertTrue(DisplayFrameRatePolicy.modeFitsStream(1080, 2400, 1440, 3200, 1920, 1080));
        assertTrue(DisplayFrameRatePolicy.modeFitsStream(2400, 1080, 3200, 1440, 1920, 1080));
        assertFalse(DisplayFrameRatePolicy.modeFitsStream(1920, 1080, 3840, 2160, 3840, 2160));
        // The current size always fits, even below the stream (a 4K stream on a 1080p screen).
        assertTrue(DisplayFrameRatePolicy.modeFitsStream(1920, 1080, 1920, 1080, 3840, 2160));
        assertTrue(DisplayFrameRatePolicy.modeFitsStream(1280, 720, 3840, 2160, 0, 0));
    }

    @Test
    public void aDefaultTopRateStillFollowsTheDisplay() {
        // A TV listing 1080p120 beside 4K60: the default fps is 120 (any size) and keeps following.
        assertTrue(DisplayFrameRatePolicy.fpsFollowsDisplay(false, 120, 120f));
        assertFalse(DisplayFrameRatePolicy.fpsFollowsDisplay(false, 60, 120f));
        assertTrue(DisplayFrameRatePolicy.fpsFollowsDisplay(true, 60, 120f));
    }

    @Test
    public void internalNonTvDisplaysPinTheWindowModeEvenWhenAlreadyActiveOnAndroid12Plus() {
        // Phone/tablet without ARR: always pins, even if the panel started at 120 Hz from touch boost.
        assertTrue(DisplayFrameRatePolicy.pinsWindowDisplayMode(35, false, false, false, false, false));
        assertTrue(DisplayFrameRatePolicy.pinsWindowDisplayMode(35, false, false, false, true, false));
        // Android 16 ARR never pins a fixed window mode.
        assertFalse(DisplayFrameRatePolicy.pinsWindowDisplayMode(36, true, false, false, true, true));
        // TV and external HDMI displays keep the setFrameRate()-only path for same-resolution switches on API 31+.
        assertFalse(DisplayFrameRatePolicy.pinsWindowDisplayMode(31, false, true, false, true, false));
        assertFalse(DisplayFrameRatePolicy.pinsWindowDisplayMode(35, false, true, false, false, false));
        assertFalse(DisplayFrameRatePolicy.pinsWindowDisplayMode(35, false, false, true, true, false));
        // TV / external still pin when resolution changes, or before Android 12.
        assertTrue(DisplayFrameRatePolicy.pinsWindowDisplayMode(35, false, true, false, true, true));
        assertTrue(DisplayFrameRatePolicy.pinsWindowDisplayMode(30, false, true, false, true, false));
        assertTrue(DisplayFrameRatePolicy.pinsWindowDisplayMode(35, false, false, true, true, true));

        assertTrue(DisplayFrameRatePolicy.syncsWindowDisplayModeWithVote(false, false, false));
        assertFalse(DisplayFrameRatePolicy.syncsWindowDisplayModeWithVote(true, false, false));
        assertFalse(DisplayFrameRatePolicy.syncsWindowDisplayModeWithVote(false, true, false));
        assertFalse(DisplayFrameRatePolicy.syncsWindowDisplayModeWithVote(false, false, true));
    }

    @Test
    public void windowModeForVoteHonoursSeamlessnessReductionAndFractionalMatches() {
        RefreshSwitchDiagnosis.PanelMode m60 = mode(1, 1080, 2400, 60f, 90f, 120f);
        RefreshSwitchDiagnosis.PanelMode m90 = mode(2, 1080, 2400, 90f, 60f, 120f);
        RefreshSwitchDiagnosis.PanelMode m120 = mode(3, 1080, 2400, 120f, 60f, 90f);
        RefreshSwitchDiagnosis.PanelMode otherSize = mode(4, 1440, 3200, 120f);
        java.util.List<RefreshSwitchDiagnosis.PanelMode> phone = java.util.Arrays.asList(m60, m90, m120, otherSize);

        assertEquals(3, DisplayFrameRatePolicy.windowModeForVote(35, 120f, false, false, m120, phone).id);
        assertEquals(3, DisplayFrameRatePolicy.windowModeForVote(35, 60f, false, true, m120, phone).id);
        assertEquals(1, DisplayFrameRatePolicy.windowModeForVote(35, 60f, true, true, m120, phone).id);
        assertEquals(2, DisplayFrameRatePolicy.windowModeForVote(35, 90f, false, true, m120, phone).id);
        assertEquals(2, DisplayFrameRatePolicy.windowModeForVote(35, 45f, true, true, m120, phone).id);
        assertNull(DisplayFrameRatePolicy.windowModeForVote(35, 50f, true, true, m120, phone));

        // Non-seamless panel: a seamless-only vote never picks a mode that would blank.
        RefreshSwitchDiagnosis.PanelMode ns60 = mode(1, 1080, 2400, 60f);
        RefreshSwitchDiagnosis.PanelMode ns120 = mode(2, 1080, 2400, 120f);
        java.util.List<RefreshSwitchDiagnosis.PanelMode> nonSeamless = java.util.Arrays.asList(ns60, ns120);
        assertEquals(2, DisplayFrameRatePolicy.windowModeForVote(35, 60f, true, true, ns120, nonSeamless).id);
        assertNull(DisplayFrameRatePolicy.windowModeForVote(35, 120f, false, true, ns60, nonSeamless));
        assertEquals(2, DisplayFrameRatePolicy.windowModeForVote(35, 120f, false, false, ns60, nonSeamless).id);

        // Fractional modes in the same nominal bucket prefer the closer multiple.
        RefreshSwitchDiagnosis.PanelMode m5994 = mode(1, 1080, 2400, 59.94f, 60f, 119.88f, 120f);
        RefreshSwitchDiagnosis.PanelMode m6000 = mode(2, 1080, 2400, 60f, 59.94f, 119.88f, 120f);
        RefreshSwitchDiagnosis.PanelMode m11988 = mode(3, 1080, 2400, 119.88f, 59.94f, 60f, 120f);
        RefreshSwitchDiagnosis.PanelMode m12000 = mode(4, 1080, 2400, 120f, 59.94f, 60f, 119.88f);
        java.util.List<RefreshSwitchDiagnosis.PanelMode> fractional = java.util.Arrays.asList(m5994, m6000, m11988, m12000);
        assertEquals(1, DisplayFrameRatePolicy.windowModeForVote(35, 59.94f, true, false, m12000, fractional).id);
        assertEquals(3, DisplayFrameRatePolicy.windowModeForVote(35, 59.94f, false, false, m12000, fractional).id);
    }

    @Test
    public void unlockedFpsAboveReportedDisplayRefreshEnablesAdaptiveHostFrameClock() {
        // Android 14 TV reporting 60 Hz UI mode with Unlock FPS at 90/120 fps (nightjar#379).
        assertTrue(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 90_000, 60f));
        assertTrue(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 120_000, 60f));
        assertTrue(DisplayFrameRatePolicy.usesHostFrameTimes(false, true, 90_000, 60f));
        assertTrue(DisplayFrameRatePolicy.hostClockAdaptive(false, true, 90_000, 60f));

        // Without Unlock FPS, or when stream FPS fits within the reported display refresh: unchanged.
        assertFalse(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(false, 90_000, 60f));
        assertFalse(DisplayFrameRatePolicy.usesHostFrameTimes(false, false, 90_000, 60f));
        assertFalse(DisplayFrameRatePolicy.hostClockAdaptive(false, false, 90_000, 60f));

        assertFalse(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 60_000, 60f));
        assertFalse(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 60_500, 60f));
        assertFalse(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 120_000, 120f));
        assertFalse(DisplayFrameRatePolicy.usesHostFrameTimes(false, true, 60_000, 60f));
        assertFalse(DisplayFrameRatePolicy.usesHostFrameTimes(false, true, 120_000, 120f));
        assertFalse(DisplayFrameRatePolicy.hostClockAdaptive(false, true, 60_000, 60f));

        // Android 16 ARR + VRR stays unchanged.
        assertTrue(DisplayFrameRatePolicy.usesHostFrameTimes(true, false, 60_000, 120f));
        assertTrue(DisplayFrameRatePolicy.hostClockAdaptive(true, false, 60_000, 120f));
        assertFalse(DisplayFrameRatePolicy.hostClockAdaptive(false, false, 60_000, 60f));

        // Guard invalid display refresh / FPS inputs.
        assertFalse(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 90_000, 0f));
        assertFalse(DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, 0, 60f));
    }
}
