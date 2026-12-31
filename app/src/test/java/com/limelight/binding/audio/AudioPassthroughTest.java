package com.limelight.binding.audio;

import android.media.AudioDeviceInfo;
import android.media.AudioFormat;
import android.media.AudioManager;

import org.junit.Test;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

public class AudioPassthroughTest {
    @Test public void explicitDolbyOnlyNarrowsDirectPlaybackForStereoOrFivePointOne() {
        for (int channels : new int[] {2, 4, 6, 8, 12}) {
            boolean dolbyLayout = channels == 2 || channels == 6;
            for (int bits = 0; bits <= 14; bits += 2) {
                for (String automatic : new String[] {null, "auto", "unknown"}) {
                    assertEquals(bits, AudioPassthrough.requestedCodecs(bits,
                            AudioPassthrough.selectedCodec(automatic), channels));
                }
                assertEquals(dolbyLayout ? bits & AudioPassthrough.CODEC_AC3 : 0,
                        AudioPassthrough.requestedCodecs(bits, AudioPassthrough.selectedCodec("ac3"), channels));
                assertEquals(dolbyLayout ? bits & AudioPassthrough.CODEC_EAC3 : 0,
                        AudioPassthrough.requestedCodecs(bits, AudioPassthrough.selectedCodec("eac3"), channels));
            }
        }
        int preAndroid10 = AudioPassthrough.playableCodecs(28, 6, (encoding, mask) -> true);
        assertEquals(0, AudioPassthrough.requestedCodecs(preAndroid10, AudioPassthrough.CODEC_AC3, 6));
    }

    @Test public void preferredOutputMustAdvertiseTheRequestedDolbyFormat() {
        int[] any = {};
        int[] ac3 = {AudioFormat.ENCODING_AC3};
        int[] pcm = {AudioFormat.ENCODING_PCM_16BIT};
        assertFalse(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_AC3, 6, pcm, any, any));
        assertFalse(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_AC3, 6, any, any, any));
        assertFalse(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_EAC3, 6, ac3, any, any));
        assertFalse(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_AC3, 6, ac3, new int[] {44100}, any));
        assertFalse(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_AC3, 6, ac3, any, new int[] {2}));
        assertTrue(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_AC3, 6, ac3, any, any));
        assertTrue(AudioPassthrough.supportsOutput(AudioPassthrough.CODEC_AC3, 6, ac3, new int[] {48000}, new int[] {2, 6}));
    }

    /** Compared with FFmpeg: -c:a ac3 -b:a 448k, then the same frame through -f spdif. */
    @Test public void anOpticalBurstIsWhatFfmpegWrites() throws Exception {
        byte[] frame = resource("dolby-5.1.ac3"), expected = resource("dolby-5.1.spdif");
        short[] burst = new short[Spdif.BURST_WORDS];
        java.util.Arrays.fill(burst, (short) 0x5555);
        assertTrue(Spdif.pack(frame, frame.length, burst));
        java.nio.ByteBuffer bytes = java.nio.ByteBuffer.allocate(Spdif.BURST_BYTES).order(java.nio.ByteOrder.LITTLE_ENDIAN);
        bytes.asShortBuffer().put(burst);
        org.junit.Assert.assertArrayEquals(expected, bytes.array());

        assertFalse("half a frame", Spdif.pack(frame, frame.length / 2, burst));
        assertFalse("nothing", Spdif.pack(frame, 0, burst));
        byte[] eac3 = frame.clone();
        eac3[5] = (byte) (16 << 3);
        assertFalse("E-AC3 has other bursts", Spdif.pack(eac3, eac3.length, burst));
        frame[0] = 0;
        assertFalse("no sync word", Spdif.pack(frame, frame.length, burst));
    }

    private static byte[] resource(String name) throws java.io.IOException {
        try (java.io.InputStream in = AudioPassthroughTest.class.getResourceAsStream("/audio/" + name)) {
            return in.readAllBytes();
        }
    }

    @Test public void opticalAsksForAc3AndOnlyWhereTheOutputTakesItsBursts() {
        assertEquals(AudioPassthrough.CODEC_AC3, AudioPassthrough.selectedCodec("ac3_spdif"));
        assertTrue(AudioPassthrough.takesSpdif((encoding, mask) ->
                encoding == AudioFormat.ENCODING_IEC61937 && mask == AudioFormat.CHANNEL_OUT_STEREO));
        assertFalse(AudioPassthrough.takesSpdif((encoding, mask) -> encoding == AudioFormat.ENCODING_AC3));
        int[] any = {}, spdif = {AudioFormat.ENCODING_IEC61937};
        assertTrue(AudioPassthrough.supportsSpdif(spdif, new int[] {48000}, new int[] {2}));
        assertFalse(AudioPassthrough.supportsSpdif(new int[] {AudioFormat.ENCODING_AC3}, any, any));
        int[] pcm = {AudioFormat.ENCODING_PCM_16BIT};
        for (boolean direct : new boolean[] {true, false}) {
            assertTrue(AudioPassthrough.routeTakesSpdif(AudioDeviceInfo.TYPE_USB_DEVICE, spdif, any, any, () -> direct));
            assertEquals("optical that doesn't name it", direct,
                    AudioPassthrough.routeTakesSpdif(AudioDeviceInfo.TYPE_LINE_DIGITAL, pcm, any, any, () -> direct));
            for (int type : new int[] {AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
                    AudioDeviceInfo.TYPE_USB_DEVICE}) {
                assertFalse("noise on " + type, AudioPassthrough.routeTakesSpdif(type, any, any, any, () -> direct));
            }
        }
    }

    @Test public void aSoundbarThatDecodesDolbyButNotSurroundPcmGetsOnlyDolby() {
        List<Integer> masks = new ArrayList<>();
        int codecs = AudioPassthrough.playableCodecs(29, 6, (encoding, mask) -> {
            masks.add(mask);
            return encoding == AudioFormat.ENCODING_AC3 || encoding == AudioFormat.ENCODING_E_AC3;
        });
        assertEquals(AudioPassthrough.CODEC_AC3 | AudioPassthrough.CODEC_EAC3, codecs);
        for (int mask : masks) assertEquals(AudioFormat.CHANNEL_OUT_5POINT1, mask);
        assertEquals("AC3, E-AC3", AudioPassthrough.names(codecs));
    }

    @Test public void anOutputThatTakesPcmAsIsGetsPcm() {
        int codecs = AudioPassthrough.playableCodecs(29, 2,
                (encoding, mask) -> encoding == AudioFormat.ENCODING_PCM_16BIT && mask == AudioFormat.CHANNEL_OUT_STEREO);
        assertEquals(AudioPassthrough.CODEC_PCM, codecs);
        assertEquals("PCM", AudioPassthrough.names(codecs));
    }

    @Test public void nothingIsAskedForWhereTheRouteCannotBeAskedOrHasNoLayout() {
        AudioPassthrough.DirectPlayback everything = (encoding, mask) -> true;
        // Android 9 has no isDirectPlaybackSupported.
        assertEquals(0, AudioPassthrough.playableCodecs(28, 6, everything));
        // No passthrough layout for quad or 7.1.4.
        assertEquals(0, AudioPassthrough.playableCodecs(29, 4, everything));
        assertEquals(0, AudioPassthrough.playableCodecs(29, 12, everything));
        assertEquals(0, AudioPassthrough.playableCodecs(29, 6, (encoding, mask) -> false));
        assertEquals("none", AudioPassthrough.names(0));
    }

    @Test public void theCodecBitsAreTheProtocolsOwn() throws java.io.IOException {
        java.io.File source = new java.io.File("../protocol/core/src/audio_ext.rs");
        if (!source.isFile()) source = new java.io.File("protocol/core/src/audio_ext.rs");
        String rust = new String(java.nio.file.Files.readAllBytes(source.toPath()),
                java.nio.charset.StandardCharsets.UTF_8);
        assertTrue(rust.contains("pub const CODEC_PCM: u8 = " + AudioPassthrough.CODEC_PCM + ";"));
        assertTrue(rust.contains("pub const CODEC_AC3: u8 = " + AudioPassthrough.CODEC_AC3 + ";"));
        assertTrue(rust.contains("pub const CODEC_EAC3: u8 = " + AudioPassthrough.CODEC_EAC3 + ";"));
    }

    @Test public void android13AsksGetDirectPlaybackSupportAndOlderAsksTheOldCall() {
        AudioPassthrough.DirectPlayback legacy = (encoding, mask) -> encoding == AudioFormat.ENCODING_AC3;
        AudioPassthrough.DirectSupport modern = (encoding, mask) ->
                encoding == AudioFormat.ENCODING_E_AC3 ? AudioManager.DIRECT_PLAYBACK_BITSTREAM_SUPPORTED
                        : AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED;
        assertEquals(AudioPassthrough.CODEC_AC3,
                AudioPassthrough.playableCodecs(29, 6, AudioPassthrough.select(29, legacy, modern)));
        assertEquals(AudioPassthrough.CODEC_AC3,
                AudioPassthrough.playableCodecs(32, 6, AudioPassthrough.select(32, legacy, modern)));
        assertEquals(AudioPassthrough.CODEC_EAC3,
                AudioPassthrough.playableCodecs(33, 6, AudioPassthrough.select(33, legacy, modern)));
        assertEquals(AudioPassthrough.CODEC_EAC3,
                AudioPassthrough.playableCodecs(36, 6, AudioPassthrough.select(36, legacy, modern)));
    }

    @Test public void everyDirectModeCountsAsTheOldCallCountedIt() {
        int[] modes = {
                AudioManager.DIRECT_PLAYBACK_BITSTREAM_SUPPORTED,
                AudioManager.DIRECT_PLAYBACK_OFFLOAD_SUPPORTED,
                AudioManager.DIRECT_PLAYBACK_OFFLOAD_GAPLESS_SUPPORTED,
                AudioManager.DIRECT_PLAYBACK_BITSTREAM_SUPPORTED | AudioManager.DIRECT_PLAYBACK_OFFLOAD_SUPPORTED,
        };
        for (int mode : modes) {
            assertTrue(AudioPassthrough.select(33, null, (encoding, mask) -> mode)
                    .supports(AudioFormat.ENCODING_AC3, AudioFormat.CHANNEL_OUT_5POINT1));
        }
        assertFalse(AudioPassthrough.select(33, null, (encoding, mask) -> AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED)
                .supports(AudioFormat.ENCODING_AC3, AudioFormat.CHANNEL_OUT_5POINT1));
        assertEquals(0, AudioPassthrough.playableCodecs(33, 6,
                AudioPassthrough.select(33, null, (encoding, mask) -> AudioManager.DIRECT_PLAYBACK_NOT_SUPPORTED)));
    }

    @Test public void onlyDolbyCodecsHaveACompressedEncoding() {
        assertEquals(AudioFormat.ENCODING_AC3, AudioPassthrough.encoding(AudioPassthrough.CODEC_AC3));
        assertEquals(AudioFormat.ENCODING_E_AC3, AudioPassthrough.encoding(AudioPassthrough.CODEC_EAC3));
        assertEquals(0, AudioPassthrough.encoding(AudioPassthrough.CODEC_PCM));
        assertEquals(0, AudioPassthrough.encoding(1));
    }
}
