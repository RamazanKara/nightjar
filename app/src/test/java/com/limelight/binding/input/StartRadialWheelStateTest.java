/**
 * Unit tests for {@link StartRadialWheelState}: 8-sector stick/D-pad geometry, hysteresis,
 * Start hold-vs-tap state machine, multi-controller owner gate, chord pass-through, and
 * 2-second cancelable disconnect confirmation countdown.
 */
package com.limelight.binding.input;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/** Pure JUnit tests for the Hold-Start 8-sector radial quick wheel state machine. */
public class StartRadialWheelStateTest {

    @Test
    public void eightSectorsMapClockwiseFromNorthMatchingDesktop() {
        assertEquals(StartRadialWheelState.Sector.CONTROL_CENTER.index, StartRadialWheelState.sectorFromVector(0f, -1f));
        assertEquals(StartRadialWheelState.Sector.MOUSE_EMULATION.index, StartRadialWheelState.sectorFromVector(1f, -1f));
        assertEquals(StartRadialWheelState.Sector.KEYBOARD.index, StartRadialWheelState.sectorFromVector(1f, 0f));
        assertEquals(StartRadialWheelState.Sector.HUD_CYCLE.index, StartRadialWheelState.sectorFromVector(1f, 1f));
        assertEquals(StartRadialWheelState.Sector.SCREENSHOT.index, StartRadialWheelState.sectorFromVector(0f, 1f));
        assertEquals(StartRadialWheelState.Sector.SAVE_CLIP.index, StartRadialWheelState.sectorFromVector(-1f, 1f));
        assertEquals(StartRadialWheelState.Sector.MIC_MUTE.index, StartRadialWheelState.sectorFromVector(-1f, 0f));
        assertEquals(StartRadialWheelState.Sector.DISCONNECT.index, StartRadialWheelState.sectorFromVector(-1f, -1f));
    }

    @Test
    public void stickDeadzoneAndHysteresisPreventFlickerAndCancelCleanly() {
        // Inside activate threshold from neutral -> stays neutral
        assertEquals(StartRadialWheelState.SECTOR_NONE,
                StartRadialWheelState.sectorForStick(0f, -0.35f, StartRadialWheelState.SECTOR_NONE));
        // Past activate threshold -> highlights North (Control Center)
        assertEquals(0, StartRadialWheelState.sectorForStick(0f, -0.50f, StartRadialWheelState.SECTOR_NONE));
        // Between cancel (0.28) and activate (0.42) while already active -> keeps highlight
        assertEquals(0, StartRadialWheelState.sectorForStick(0f, -0.35f, 0));
        // Inside cancel radius (< 0.28) -> returns cleanly to neutral (cancel)
        assertEquals(StartRadialWheelState.SECTOR_NONE,
                StartRadialWheelState.sectorForStick(0f, -0.20f, 0));
        // Non-finite inputs never throw or select a sector
        assertEquals(StartRadialWheelState.SECTOR_NONE,
                StartRadialWheelState.sectorForStick(Float.NaN, -1f, 0));
        assertEquals(StartRadialWheelState.SECTOR_NONE,
                StartRadialWheelState.sectorForStick(0f, Float.POSITIVE_INFINITY, 0));
    }

    @Test
    public void disabledWheelPassesStartThroughWithZeroDelay() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();

        assertEquals(StartRadialWheelState.StartDownAction.PASS, state.onStartDown(false, pad, false));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
        assertEquals(StartRadialWheelState.StartUpAction.PASS, state.onStartUp(pad));
    }

    @Test
    public void shortTapStartEmitsTapAndDoesNotOpenWheel() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();

        assertEquals(StartRadialWheelState.StartDownAction.HOLD_START, state.onStartDown(true, pad, false));
        assertEquals(StartRadialWheelState.Phase.HOLD_PENDING, state.phase());
        assertEquals(StartRadialWheelState.StartDownAction.SWALLOW, state.onStartDown(true, pad, true));
        assertEquals(StartRadialWheelState.StartUpAction.TAP, state.onStartUp(pad));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
        assertFalse(state.isOverlayVisible());
    }

    @Test
    public void chordDuringHoldPendingReleasesStartImmediately() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();

        assertEquals(StartRadialWheelState.StartDownAction.HOLD_START, state.onStartDown(true, pad, false));
        assertTrue(state.onChord(pad));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
        assertFalse(state.onHoldExpired(pad));
        assertEquals(StartRadialWheelState.StartUpAction.PASS, state.onStartUp(pad));
    }

    @Test
    public void holdPastDelayOpensWheelAndCommitsSelectedSectorOnRelease() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad1 = new Object();
        Object pad2 = new Object();

        assertEquals(StartRadialWheelState.StartDownAction.HOLD_START, state.onStartDown(true, pad1, false));
        assertTrue(state.onHoldExpired(pad1));
        assertTrue(state.isWheelOpen());
        assertTrue(state.isOwner(pad1));
        // Second pad cannot hijack or pass Start through while wheel is open
        assertEquals(StartRadialWheelState.StartDownAction.SWALLOW, state.onStartDown(true, pad2, false));
        assertEquals(StartRadialWheelState.StartUpAction.SWALLOW, state.onStartUp(pad2));

        // Flick East -> Keyboard (sector 2)
        assertTrue(state.updateFromStick(0.85f, 0f));
        assertEquals(StartRadialWheelState.Sector.KEYBOARD.index, state.selectedSector());

        // Release Start commits Keyboard
        assertEquals(StartRadialWheelState.StartUpAction.COMMIT_SECTOR, state.onStartUp(pad1));
        assertEquals(StartRadialWheelState.Sector.KEYBOARD.index, state.lastCommittedPlace());
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
    }

    @Test
    public void recenteringStickBeforeReleaseCancelsCleanly() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();

        state.onStartDown(true, pad, false);
        assertTrue(state.onHoldExpired(pad));
        assertTrue(state.updateFromStick(0f, 0.9f)); // South -> Screenshot
        assertEquals(StartRadialWheelState.Sector.SCREENSHOT.index, state.selectedSector());
        assertTrue(state.updateFromStick(0.05f, 0.05f)); // Recenter -> neutral
        assertEquals(StartRadialWheelState.SECTOR_NONE, state.selectedSector());
        assertEquals(StartRadialWheelState.StartUpAction.CANCEL, state.onStartUp(pad));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
    }

    @Test
    public void dpadKeysSelectCardinalAndDiagonalSectors() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();
        state.onStartDown(true, pad, false);
        state.onHoldExpired(pad);

        // Up + Left -> NW (Disconnect, sector 7)
        assertTrue(state.updateFromDpadKey(true, false, false, false, true));
        assertEquals(StartRadialWheelState.Sector.CONTROL_CENTER.index, state.selectedSector());
        assertTrue(state.updateFromDpadKey(false, false, true, false, true));
        assertEquals(StartRadialWheelState.Sector.DISCONNECT.index, state.selectedSector());
        // Release Up -> W (Mic Mute, sector 6)
        assertTrue(state.updateFromDpadKey(true, false, false, false, false));
        assertEquals(StartRadialWheelState.Sector.MIC_MUTE.index, state.selectedSector());
        // Add Down -> SW (Save Clip, sector 5)
        assertTrue(state.updateFromDpadKey(false, true, false, false, true));
        assertEquals(StartRadialWheelState.Sector.SAVE_CLIP.index, state.selectedSector());
        // Release Down & Left -> neutral
        assertTrue(state.updateFromDpadKey(false, true, false, false, false));
        assertTrue(state.updateFromDpadKey(false, false, true, false, false));
        assertEquals(StartRadialWheelState.SECTOR_NONE, state.selectedSector());
    }

    @Test
    public void stickJitterDoesNotWipeActiveDigitalDpadSelection() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();
        state.onStartDown(true, pad, false);
        state.onHoldExpired(pad);

        assertTrue(state.updateFromDpadKey(true, false, false, false, true));
        assertEquals(StartRadialWheelState.Sector.CONTROL_CENTER.index, state.selectedSector());
        // Analog stick resting at (0, 0) or jittering must not overwrite held digital D-pad selection.
        assertFalse(state.updateFromStick(0f, 0f));
        assertFalse(state.updateFromStick(0.05f, 0.03f));
        assertEquals(StartRadialWheelState.Sector.CONTROL_CENTER.index, state.selectedSector());
    }

    @Test
    public void startPressCancelingDisconnectCountdownSetsAtomicConsumeFlag() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();
        state.startDisconnectCountdown(StartRadialWheelState.Sector.DISCONNECT.index, 5000L);

        assertEquals(StartRadialWheelState.StartDownAction.SWALLOW, state.onStartDown(true, pad, false));
        assertFalse(state.isDisconnectCountdownActive());
        assertTrue(state.consumeCountdownCanceledByStart());
        assertFalse(state.consumeCountdownCanceledByStart());
        assertEquals(StartRadialWheelState.StartUpAction.SWALLOW, state.onStartUp(pad));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
    }

    @Test
    public void disconnectCountdownTracksRemainingTimeCanCancelAndCompletesAtTwoSeconds() {
        StartRadialWheelState state = new StartRadialWheelState();
        long t0 = 10_000L;

        state.startDisconnectCountdown(StartRadialWheelState.Sector.DISCONNECT.index, t0);
        assertTrue(state.isDisconnectCountdownActive());
        assertTrue(state.isOverlayVisible());
        assertEquals(2000L, state.disconnectRemainingMs(t0));
        assertEquals(0f, state.disconnectProgress(t0), 0.001f);
        assertFalse(state.pollDisconnectCountdownComplete(t0 + 1000L));
        assertEquals(1000L, state.disconnectRemainingMs(t0 + 1000L));
        assertEquals(0.5f, state.disconnectProgress(t0 + 1000L), 0.001f);

        // Canceling aborts disconnect cleanly
        assertTrue(state.cancelDisconnectCountdown());
        assertFalse(state.isDisconnectCountdownActive());
        assertFalse(state.pollDisconnectCountdownComplete(t0 + 3000L));

        // Letting a fresh countdown expire completes cleanly
        state.startDisconnectCountdown(StartRadialWheelState.Sector.DISCONNECT.index, t0);
        assertTrue(state.pollDisconnectCountdownComplete(t0 + StartRadialWheelState.DISCONNECT_COUNTDOWN_MS));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
    }

    @Test
    public void theCountdownStaysOnThePlaceItsWayOutSitsIn() {
        for (int place = 0; place < StartRadialWheelState.SECTOR_COUNT; place++) {
            StartRadialWheelState state = new StartRadialWheelState();
            state.startDisconnectCountdown(place, 1000L);
            assertEquals(place, state.selectedSector());
            assertFalse(state.pollDisconnectCountdownComplete(2999L));
            assertEquals(place, state.selectedSector());
            assertTrue(state.pollDisconnectCountdownComplete(3000L));
        }
    }

    @Test
    public void dismissWhileHeldSwallowsReleaseUntilLifted() {
        StartRadialWheelState state = new StartRadialWheelState();
        Object pad = new Object();

        state.onStartDown(true, pad, false);
        state.onHoldExpired(pad);
        assertTrue(state.dismiss(true));
        assertEquals(StartRadialWheelState.Phase.SWALLOW_UNTIL_UP, state.phase());
        assertTrue(state.dismiss(true));
        assertEquals("A second keep-swallowing dismiss still swallows the release",
                StartRadialWheelState.Phase.SWALLOW_UNTIL_UP, state.phase());
        assertEquals(StartRadialWheelState.StartUpAction.SWALLOW, state.onStartUp(pad));
        assertEquals(StartRadialWheelState.Phase.IDLE, state.phase());
    }
}
