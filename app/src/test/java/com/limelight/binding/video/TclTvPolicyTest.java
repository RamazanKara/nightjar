package com.limelight.binding.video;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class TclTvPolicyTest {
    @Test
    public void firmwareBeforeTheComposerFixKeepsTheLayer() {
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-T653T01-LF1V643"));
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-0012T01-LF1V654"));
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-T653T02-LF1V333"));
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-0012T02-LF1V338"));
    }

    @Test
    public void fixedFirmwareTurnsTheLayerOff() {
        assertFalse(TclTvPolicy.keepsCompositorLayer("V8-T653T01-LF1V655"));
        assertFalse(TclTvPolicy.keepsCompositorLayer("V8-0012T01-LF1V667"));
        assertFalse(TclTvPolicy.keepsCompositorLayer("V8-T653T02-LF1V339"));
        assertFalse(TclTvPolicy.keepsCompositorLayer("V8-0012T02-LF1V340"));
    }

    @Test
    public void unknownOrUnreadableFirmwareKeepsTheLayer() {
        assertTrue(TclTvPolicy.keepsCompositorLayer(""));
        assertTrue(TclTvPolicy.keepsCompositorLayer(null));
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-T653T01-LF1V"));
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-T653T01-LF1V999999999999999999999"));
        assertTrue(TclTvPolicy.keepsCompositorLayer("V8-T653T99-LF1V999"));
        assertTrue(TclTvPolicy.keepsCompositorLayer("some other build"));
    }

    @Test
    public void g15FirmwareBeforeV048000462TurnsGameModeOff() {
        assertTrue(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-LF1V047", "6748", "6748"));
        assertTrue(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-LF1V048.000461", "", ""));
        assertTrue(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-LF1V047", "other", "other"));
        // Board 6748 with a readable version.
        assertTrue(TclTvPolicy.disablesMinimalPostProcessing("V8-T653T01-LF1V047", "something6748", "board"));
        assertTrue(TclTvPolicy.disablesMinimalPostProcessing("V8-T653T01-LF1V047", "hardware", "6748-board"));
    }

    @Test
    public void fixedOrUnknownG15FirmwareLeavesGameModeOn() {
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-LF1V048.000462", "6748", "6748"));
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-LF1V048", "6748", "6748"));
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-LF1V049.000001", "6748", "6748"));
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing("V8-T653T01-LF1V047", "mt5896", "mt5896"));
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing("", "6748", "6748"));
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing("V8-0016T01-unknown", "6748", "6748"));
        assertFalse(TclTvPolicy.disablesMinimalPostProcessing(null, null, null));
    }
}
