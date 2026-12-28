package com.limelight.binding.input.driver;

import org.junit.Test;
import java.util.Arrays;
import static org.junit.Assert.*;

public class DualSenseAudioPacketTest {
    @Test public void microphonePacketsRoundTripAndRejectMalformedInput() {
        byte[] samples = new byte[784];
        Arrays.fill(samples, (byte)42);
        byte[] packet = DualSenseAudioPacket.pcm(15, -1, samples, samples.length);
        assertTrue(DualSenseAudioPacket.validPcm(packet));
        assertEquals(15, DualSenseAudioPacket.id(packet));
        assertEquals(-1, DualSenseAudioPacket.sequence(packet));
        assertArrayEquals(samples, Arrays.copyOfRange(packet, 12, packet.length));
        assertFalse(DualSenseAudioPacket.validPcm(Arrays.copyOf(packet, packet.length - 1)));
        packet[10] = 1;
        assertFalse(DualSenseAudioPacket.validPcm(packet));
        assertNull(DualSenseAudioPacket.pcm(16, 0, samples, 4));
        assertNull(DualSenseAudioPacket.pcm(0, 0, samples, 3));
        assertFalse(DualSenseAudioPacket.validControl(new byte[] {1, 2}));
    }

    @Test public void speakerAndHapticsCanShareAUsbTransferWithoutOverwritingEachOther() {
        DualSenseHapticsQueue haptics = new DualSenseHapticsQueue();
        DualSenseHapticsQueue speaker = new DualSenseHapticsQueue();
        byte[] hapticsPcm = new byte[960];
        byte[] speakerPcm = new byte[960];
        for (int i = 0; i < 240; i++) {
            hapticsPcm[i * 4] = 1;
            hapticsPcm[i * 4 + 1] = 2;
            hapticsPcm[i * 4 + 2] = 3;
            hapticsPcm[i * 4 + 3] = 4;
            speakerPcm[i * 4] = 5;
            speakerPcm[i * 4 + 1] = 6;
            speakerPcm[i * 4 + 2] = 7;
            speakerPcm[i * 4 + 3] = 8;
        }
        // Two 5 ms packets reach the start watermark; frames from FADE_FRAMES onward play unattenuated.
        haptics.offer(0, hapticsPcm, 100);
        haptics.offer(1, hapticsPcm, 100);
        speaker.offer(0, speakerPcm, 100);
        speaker.offer(1, speakerPcm, 100);
        byte[] usb = new byte[DualSenseHapticsQueue.USB_BYTES];
        assertTrue(haptics.render(usb, 100));
        assertTrue(speaker.render(usb, 100, 0, false));
        int offset = DualSenseHapticsQueue.FADE_FRAMES * 8;
        assertArrayEquals(new byte[] {5, 6, 7, 8, 1, 2, 3, 4}, Arrays.copyOfRange(usb, offset, offset + 8));
    }

    @Test public void aSpeakerOnlyHostPlaysAtFullVolumeUnmutedAndFollowsTheHeadset() {
        DualSenseReport.Output output = new DualSenseReport.Output(true);
        byte[] report = output.speakerInto(false, null);
        assertEquals("volumes and route are set", 0xf0, report[1] & 0xf0);
        assertEquals(0x64, report[6]);
        assertEquals("built-in speaker", 0x30, report[8] & 0x30);
        assertEquals("mute light", 0, report[9]);
        assertEquals(0, report[10] & 0x10);
        report = output.speakerInto(true, null);
        assertEquals("headset", 0, report[8] & 0x30);
        assertEquals(0x64, report[6]);
        // Rumble, lights and triggers sent later keep the sound on.
        assertEquals(0x64, output.led((byte) 1, (byte) 2, (byte) 3)[6]);
    }

    @Test public void audioControlsPreserveTriggersAndLocalMuteWins() {
        DualSenseReport.Output output = new DualSenseReport.Output(true);
        output.audio(false, true);
        byte[] control = {1, 2, 0, 0, (byte)0xf0, 3, 80, 61, 64, 0x30, 0, 0};
        byte[] report = output.audioControl(control);
        assertEquals(0x10, report[10] & 0x10);
        assertEquals(1, report[9]);
        output.waveform(true);
        report = output.audio(true, false);
        assertEquals(0, report[8] & 0x30);
        assertEquals(0, report[1] & 3);
        assertEquals(0, report[10] & 0x10);
    }
}
