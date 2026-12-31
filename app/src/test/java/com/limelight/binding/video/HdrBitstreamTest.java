package com.limelight.binding.video;

import static org.junit.Assert.*;

import com.limelight.nvstream.jni.MoonBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.Random;

/** Made-up HEVC access units shaped like the Rubylight host's: slice, then the RPU, then FEC padding. */
@RunWith(RobolectricTestRunner.class)
public class HdrBitstreamTest {
    @Before
    @After
    public void forgetTheDecoders() {
        MediaCodecHelper.forgetCodecList();
    }

    /** NAL type 62, layer 0, TemporalId 0; an RPU ends with 0x80. */
    private static byte[] rpu() {
        ByteArrayOutputStream nal = new ByteArrayOutputStream();
        nal.write(new byte[] {0, 0, 0, 1, (byte) (62 << 1), 0x01, 0x19}, 0, 7);
        for (int i = 0; i < 120; i++) nal.write((i % 233) | 1);
        nal.write(0x80);
        return nal.toByteArray();
    }

    /** A TRAIL_R slice ending with a zero byte and its 0x03, then the RPU, then {@code padding} zeros. */
    private static byte[] accessUnit(int padding) {
        ByteArrayOutputStream au = new ByteArrayOutputStream();
        au.write(new byte[] {0, 0, 0, 1, 1 << 1, 0x01}, 0, 6);
        for (int i = 0; i < 3000; i++) au.write((i % 249) | 1);
        au.write(new byte[] {0, 0, 3}, 0, 3);
        byte[] rpu = rpu();
        au.write(rpu, 0, rpu.length);
        au.write(new byte[padding], 0, padding);
        return au.toByteArray();
    }

    @Test
    public void directScansMatchScalarAcrossWordAndSearchBoundaries() {
        Random random = new Random(41);
        byte[] bytes = new byte[4200];
        ByteBuffer view = ByteBuffer.allocateDirect(bytes.length);
        for (ByteOrder order : new ByteOrder[] {ByteOrder.BIG_ENDIAN, ByteOrder.LITTLE_ENDIAN}) {
            view.order(order);
            for (int trial = 0; trial < 500; trial++) {
                random.nextBytes(bytes);
                int length = trial < 64 ? trial : 4100 + random.nextInt(95);
                int from = random.nextInt(Math.min(length, 16) + 1);
                int end = Math.max(0, length - random.nextInt(20));
                java.util.Arrays.fill(bytes, end, length, (byte) 0);
                if (end >= 4) {
                    int marker = Math.min(end - 4, trial % 32);
                    bytes[marker] = bytes[marker + 1] = 0;
                    bytes[marker + 2] = 1;
                    bytes[marker + 3] = 62 << 1;
                }
                view.clear();
                view.put(bytes);
                view.position(length);
                view.limit(length);
                assertEquals(HdrBitstream.queuedLength(true, bytes, length),
                        HdrBitstream.queuedLength(true, view, length));
                assertEquals(HdrBitstream.startCode(bytes, from, length),
                        HdrBitstream.startCode(view, from, length));
                assertEquals(HdrBitstream.rpuQueuedLength(bytes, length),
                        HdrBitstream.rpuQueuedLength(view, length));
                assertEquals(length, view.position());
                assertEquals(length, view.limit());
            }
        }
    }

    @Test
    public void aDolbyVisionFrameEndsAtTheRpuStopByte() {
        int unpadded = accessUnit(0).length;
        for (int padding : new int[] {1, 7, 1391}) {
            byte[] au = accessUnit(padding);
            int length = HdrBitstream.queuedLength(true, au, au.length);
            assertEquals(unpadded, length);
            assertEquals((byte) 0x80, au[length - 1]);
        }
    }

    @Test
    public void aDolbyVisionFrameWithoutPaddingIsWhole() {
        byte[] au = accessUnit(0);
        assertEquals(au.length, HdrBitstream.queuedLength(true, au, au.length));
    }

    @Test
    public void onlyTheGivenLengthCounts() {
        // The bridge's buffer is reused: bytes past the decode unit's length are an older frame's.
        byte[] buffer = new byte[8192];
        byte[] au = accessUnit(300);
        System.arraycopy(au, 0, buffer, 0, au.length);
        buffer[au.length] = 0x55;
        assertEquals(accessUnit(0).length, HdrBitstream.queuedLength(true, buffer, au.length));
    }

    @Test
    public void aFrameThatIsNotDolbyVisionIsUntouched() {
        byte[] au = accessUnit(1391);
        assertEquals(au.length, HdrBitstream.queuedLength(false, au, au.length));
    }

    private static void assertEndsInRpu(boolean expected, byte[] au, int length) {
        assertEquals(expected, HdrBitstream.endsInRpu(au, length));
        assertEquals(expected, HdrBitstream.endsInRpu(java.nio.ByteBuffer.allocateDirect(au.length).put(au), length));
    }

    @Test
    public void aFrameEndsInAnRpuOnlyWhenItsLastNalUnitIsOne() {
        for (int padding : new int[] {0, 1, 1391}) {
            byte[] au = accessUnit(padding);
            assertEndsInRpu(true, au, au.length);
            // Without its RPU the frame's last NAL unit is the slice, however it is padded.
            assertEndsInRpu(false, au, au.length - padding - rpu().length);
        }
        ByteArrayOutputStream sliceLast = new ByteArrayOutputStream();
        sliceLast.write(rpu(), 0, rpu().length);
        sliceLast.write(new byte[] {0, 0, 1, 1 << 1, 0x01, 0x55, (byte) 0x80}, 0, 7);
        assertEndsInRpu(false, sliceLast.toByteArray(), sliceLast.size());
        assertEndsInRpu(false, new byte[] {0, 0, 1}, 3);
        assertEndsInRpu(false, new byte[16], 16);
        assertEndsInRpu(false, new byte[0], 0);
    }

    @Test
    public void onlyHevcDolbyVisionFramesEndAtTheRpu() {
        // Profile 8: the RPU NAL unit comes last, then the FEC padding.
        assertTrue(HdrBitstream.endsAtRpu(MoonBridge.VIDEO_FORMAT_H265_MAIN10));
        assertTrue(HdrBitstream.endsAtRpu(MoonBridge.VIDEO_FORMAT_H265));
        // Profile 10: the RPU OBU comes before the frame, and a zero byte can end an AV1 tile.
        assertFalse(HdrBitstream.endsAtRpu(MoonBridge.VIDEO_FORMAT_AV1_MAIN10));
        assertFalse(HdrBitstream.endsAtRpu(MoonBridge.VIDEO_FORMAT_AV1_MAIN8));
        assertFalse(HdrBitstream.endsAtRpu(MoonBridge.VIDEO_FORMAT_H264));
    }

    /** A prefix SEI NAL unit holding one T.35 message, as rust/core/src/hdr_dynamic.rs hevc_t35_sei writes it. */
    private static byte[] t35Sei(int[] header, int bodyLength) {
        ByteArrayOutputStream nal = new ByteArrayOutputStream();
        nal.write(new byte[] {0, 0, 0, 1, (byte) (39 << 1), 0x01, 0x04}, 0, 7);
        int size = header.length + bodyLength;
        for (; size >= 255; size -= 255) nal.write(0xFF);
        nal.write(size);
        for (int b : header) nal.write(b);
        for (int i = 0; i < bodyLength; i++) nal.write((i % 241) | 1);
        nal.write(0x80);
        return nal.toByteArray();
    }

    private static final int[] HDR10_PLUS = {0xB5, 0x00, 0x3C, 0x00, 0x01, 4, 1};
    private static final int[] VIVID = {0x26, 0x00, 0x04, 0x00, 0x05, 0x01};

    private static byte[] concat(byte[]... parts) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (byte[] part : parts) out.write(part, 0, part.length);
        return out.toByteArray();
    }

    private static byte[] slice() {
        byte[] au = accessUnit(0);
        return java.util.Arrays.copyOf(au, 6 + 3000 + 3);
    }

    private static final byte[] AUD = {0, 0, 0, 1, (byte) (35 << 1), 0x01, 0x50};

    @Test
    public void theVividSeiIsFoundBetweenTheHdr10PlusSeiAndTheSlice() {
        byte[] hdr10Plus = t35Sei(HDR10_PLUS, 20);
        byte[] vivid = t35Sei(VIVID, 300);
        byte[] au = concat(AUD, hdr10Plus, vivid, slice(), rpu());
        int[] range = new int[2];
        assertTrue(HdrBitstream.findVividSei(au, au.length, range));
        assertEquals(AUD.length + hdr10Plus.length, range[0]);
        assertEquals(AUD.length + hdr10Plus.length + vivid.length, range[1]);
        // What is left is the access unit without it.
        byte[] left = concat(java.util.Arrays.copyOfRange(au, 0, range[0]), java.util.Arrays.copyOfRange(au, range[1], au.length));
        assertArrayEquals(concat(AUD, hdr10Plus, slice(), rpu()), left);
    }

    @Test
    public void aDolbyVisionFrameLosesItsHdr10PlusSeiToo() {
        byte[] hdr10Plus = t35Sei(HDR10_PLUS, 20);
        byte[] vivid = t35Sei(VIVID, 300);
        byte[][] metadata = {concat(hdr10Plus, vivid), concat(vivid, hdr10Plus), hdr10Plus, vivid};
        for (byte[] units : metadata) {
            byte[] au = concat(AUD, units, slice(), rpu());
            int[] range = new int[2];
            int[] direct = new int[2];
            assertTrue(HdrBitstream.findVividSei(au, au.length, true, range));
            assertTrue(HdrBitstream.findVividSei(direct(au, 50), au.length, true, direct));
            assertArrayEquals(new int[] {AUD.length, AUD.length + units.length}, range);
            assertArrayEquals(range, direct);
        }
        // Another unit ends the run, and a frame that ends after its metadata still counts.
        byte[] apart = concat(hdr10Plus, AUD, vivid, slice());
        int[] range = new int[2];
        assertTrue(HdrBitstream.findVividSei(apart, apart.length, true, range));
        assertArrayEquals(new int[] {0, hdr10Plus.length}, range);
        assertTrue(HdrBitstream.findVividSei(hdr10Plus, hdr10Plus.length, true, range));
        assertArrayEquals(new int[] {0, hdr10Plus.length}, range);
        byte[] none = concat(AUD, slice(), rpu());
        assertFalse(HdrBitstream.findVividSei(none, none.length, true, range));
    }

    @Test
    public void aVividSeiWithoutAnythingBeforeItIsFound() {
        byte[] vivid = t35Sei(VIVID, 10);
        byte[] au = concat(vivid, slice());
        int[] range = new int[2];
        assertTrue(HdrBitstream.findVividSei(au, au.length, range));
        assertEquals(0, range[0]);
        assertEquals(vivid.length, range[1]);
    }

    @Test
    public void aFrameWithoutVividHasNoneToFind() {
        int[] range = {-7, -7};
        byte[] hdr10PlusOnly = concat(AUD, t35Sei(HDR10_PLUS, 20), slice());
        assertFalse(HdrBitstream.findVividSei(hdr10PlusOnly, hdr10PlusOnly.length, range));
        byte[] sdr = concat(AUD, slice());
        assertFalse(HdrBitstream.findVividSei(sdr, sdr.length, range));
        assertArrayEquals(new int[] {-7, -7}, range);
    }

    @Test
    public void aVividSeiAfterTheFirstSliceIsNotLookedFor() {
        // Only the units before the picture are the host's metadata; a slice may hold the same bytes.
        byte[] au = concat(slice(), t35Sei(VIVID, 10));
        assertFalse(HdrBitstream.findVividSei(au, au.length, new int[2]));
    }

    @Test
    public void aLongVividSeiHasAMultiByteSize() {
        byte[] vivid = t35Sei(VIVID, 600);
        byte[] au = concat(AUD, vivid, slice());
        int[] range = new int[2];
        assertTrue(HdrBitstream.findVividSei(au, au.length, range));
        assertEquals(AUD.length + vivid.length, range[1]);
    }

    @Test
    public void aTruncatedSeiIsNotVivid() {
        byte[] vivid = t35Sei(VIVID, 10);
        for (int cut = 4; cut < 12; cut++) {
            assertFalse(HdrBitstream.findVividSei(vivid, cut, new int[2]));
        }
    }

    @Test
    public void onlyMediaTekHevcAndDolbyVisionDecodersLoseVivid() {
        int hevc = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        int av1 = MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
        assertTrue(HdrBitstream.dropsVivid("c2.mtk.hevc.decoder", hevc));
        assertTrue(HdrBitstream.dropsVivid("c2.mtk.hevc.decoder", MoonBridge.VIDEO_FORMAT_H265));
        assertTrue(HdrBitstream.dropsVivid("c2.mtk.dvhe.st.decoder", hevc));
        assertTrue(HdrBitstream.dropsVivid("OMX.MTK.VIDEO.DECODER.HEVC", hevc));
        // AV1 has no Vivid carriage, and its OBUs are not walked for start codes: not through the
        // AV1 decoder, nor through the Dolby Vision profile 10 one (same MIME type as profile 8).
        assertFalse(HdrBitstream.dropsVivid("c2.mtk.av1.decoder", av1));
        assertFalse(HdrBitstream.dropsVivid("c2.mtk.dvav1.10.decoder", av1));
        assertFalse(HdrBitstream.dropsVivid("c2.mtk.avc.decoder", MoonBridge.VIDEO_FORMAT_H264));
        for (String other : new String[] {"c2.qti.hevc.decoder", "OMX.amlogic.hevc.decoder.awesome2",
                "c2.exynos.hevc.decoder", "c2.android.hevc.decoder", "OMX.Nvidia.h265.decode"}) {
            assertFalse(other, HdrBitstream.dropsVivid(other, hevc));
        }
    }

    @Test
    @Config(sdk = 34)
    public void dolbysOwnDecoderLosesVividOnMediaTekChipsOnly() {
        int hevc = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        for (String maker : new String[] {"Mediatek", " MediaTek Inc. ", "MTK"}) {
            ReflectionHelpers.setStaticField(android.os.Build.class, "SOC_MANUFACTURER", maker);
            assertTrue(maker, HdrBitstream.dropsVivid("c2.dolby.vision.decoder", hevc));
            assertFalse(maker, HdrBitstream.dropsVivid("c2.dolby.vision.decoder", MoonBridge.VIDEO_FORMAT_AV1_MAIN10));
            assertFalse(maker, HdrBitstream.dropsVivid("c2.android.hevc.decoder", hevc));
        }
        for (String maker : new String[] {"QTI", "Qualcomm", "Samsung", "Google", "Amlogic", "unknown", null}) {
            ReflectionHelpers.setStaticField(android.os.Build.class, "SOC_MANUFACTURER", maker);
            assertFalse(maker, HdrBitstream.dropsVivid("c2.dolby.vision.decoder", hevc));
        }
    }

    /** Fire TV sticks and older TVs: Android names no chip there, but MediaTek's own decoders are listed beside Dolby's. */
    @Test
    @Config(sdk = {28, 30, 34})
    public void dolbysOwnDecoderLosesVividBesideMediaTeksDecoders() {
        int hevc = MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        if (android.os.Build.VERSION.SDK_INT >= 31) {
            ReflectionHelpers.setStaticField(android.os.Build.class, "SOC_MANUFACTURER", "unknown");
        }
        String[] dolbys = {"c2.dolby.decoder.hevc", "c2.dolby.vision.decoder", "OMX.dolby.vision.dvhe.st.decoder"};
        for (String chip : new String[] {"c2.qti.hevc.decoder", "OMX.amlogic.hevc.decoder.awesome2", "c2.exynos.hevc.decoder"}) {
            listDecoder(chip);
            for (String dolby : dolbys) assertFalse(dolby + " beside " + chip, HdrBitstream.dropsVivid(dolby, hevc));
        }
        listDecoder("OMX.MTK.VIDEO.DECODER.HEVC");
        for (String dolby : dolbys) {
            assertTrue(dolby, HdrBitstream.dropsVivid(dolby, hevc));
            assertFalse(dolby, HdrBitstream.dropsVivid(dolby, MoonBridge.VIDEO_FORMAT_AV1_MAIN10));
        }
        assertFalse(HdrBitstream.dropsVivid("OMX.google.hevc.decoder", hevc));
    }

    /** This decoder as the only one; Android keeps the first list it read until the shadow's reset. */
    private static void listDecoder(String name) {
        ShadowMediaCodecList.reset();
        android.media.MediaFormat format = android.media.MediaFormat.createVideoFormat("video/hevc", 3840, 2160);
        ShadowMediaCodecList.addCodec(MediaCodecInfoBuilder.newBuilder().setName(name).setCapabilities(
                MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder().setMediaFormat(format)
                        .setColorFormats(new int[] {android.media.MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible})
                        .build()).build());
        MediaCodecHelper.forgetCodecList();
    }

    /** A VPS and an SPS, as a fused IDR frame puts them first. */
    private static final byte[] CSD = {0, 0, 0, 1, 0x40, 0x01, 0x0C, 0x01, 0, 0, 0, 1, 0x42, 0x01, 0x01, 0x01};

    @Test
    public void theDecoderGetsTheFrameAfterItsParameterSetsWithoutVividOrPadding() {
        byte[] hdr10Plus = t35Sei(HDR10_PLUS, 20);
        byte[] vivid = t35Sei(VIVID, 300);
        byte[] padded = concat(AUD, hdr10Plus, vivid, slice(), rpu(), new byte[1391]);
        // As submitDecodeUnit: the Dolby Vision trim, then the Vivid SEI in what is left of the frame.
        int length = HdrBitstream.queuedLength(true, padded, padded.length);
        int[] range = new int[2];
        assertTrue(HdrBitstream.findVividSei(padded, length, range));
        byte[] queued = concat(AUD, hdr10Plus, slice(), rpu());
        assertEquals(queued.length, HdrBitstream.putLength(length, range));

        java.nio.ByteBuffer buffer = java.nio.ByteBuffer.allocate(8192);
        buffer.put(CSD);
        HdrBitstream.put(buffer, padded, length, range);
        assertEquals(CSD.length + queued.length, buffer.position());
        assertArrayEquals(concat(CSD, queued), java.util.Arrays.copyOf(buffer.array(), buffer.position()));
    }

    @Test
    public void aVividSeiLastInWhatIsQueuedLeavesNothingAfterIt() {
        byte[] au = concat(AUD, t35Sei(VIVID, 10));
        int[] range = new int[2];
        assertTrue(HdrBitstream.findVividSei(au, au.length, range));
        assertEquals(au.length, range[1]);
        assertEquals(AUD.length, HdrBitstream.putLength(au.length, range));
        java.nio.ByteBuffer buffer = java.nio.ByteBuffer.allocate(64);
        HdrBitstream.put(buffer, au, au.length, range);
        assertArrayEquals(AUD, java.util.Arrays.copyOf(buffer.array(), buffer.position()));
    }

    @Test
    public void aFrameWithNothingToDropIsPutAsQueued() {
        // The bridge's buffer is reused: bytes past the decode unit's length are an older frame's.
        byte[] au = concat(AUD, slice());
        byte[] reused = java.util.Arrays.copyOf(au, au.length + 50);
        reused[au.length] = 0x55;
        assertEquals(au.length, HdrBitstream.putLength(au.length, null));
        java.nio.ByteBuffer buffer = java.nio.ByteBuffer.allocate(8192);
        buffer.put(CSD);
        HdrBitstream.put(buffer, reused, au.length, null);
        assertArrayEquals(concat(CSD, au), java.util.Arrays.copyOf(buffer.array(), buffer.position()));
    }

    private static java.nio.ByteBuffer direct(byte[] data, int extra) {
        java.nio.ByteBuffer direct = java.nio.ByteBuffer.allocateDirect(data.length + extra);
        direct.put(data);
        // Bytes past the decode unit's length are an older frame's.
        for (int i = 0; i < extra; i++) direct.put((byte) 0x55);
        return direct;
    }

    @Test
    public void aFrameHandedOverInPlaceQueuesTheSameBytesAsItsArray() {
        byte[] hdr10Plus = t35Sei(HDR10_PLUS, 20);
        byte[] vivid = t35Sei(VIVID, 300);
        byte[][] frames = {
                concat(AUD, slice()),
                accessUnit(1391),
                concat(AUD, hdr10Plus, vivid, slice()),
                concat(AUD, hdr10Plus, vivid, slice(), rpu(), new byte[1391]),
                concat(vivid, slice(), rpu()),
                concat(AUD, t35Sei(VIVID, 10)),
        };
        for (byte[] frame : frames) {
            for (boolean dolbyVision : new boolean[] {false, true}) {
                for (boolean dropVivid : new boolean[] {false, true}) {
                    java.nio.ByteBuffer direct = direct(frame, 50);
                    int position = direct.position();
                    int limit = direct.limit();

                    int length = HdrBitstream.queuedLength(dolbyVision, frame, frame.length);
                    assertEquals(length, HdrBitstream.queuedLength(dolbyVision, direct, frame.length));
                    assertEquals(HdrBitstream.tail(frame, length, 8), HdrBitstream.tail(direct, length, 8));
                    int[] arrayRange = new int[2];
                    int[] directRange = new int[2];
                    int[] drop = dropVivid && HdrBitstream.findVividSei(frame, length, arrayRange) ? arrayRange : null;
                    assertEquals(drop != null, dropVivid && HdrBitstream.findVividSei(direct, length, directRange));
                    if (drop != null) assertArrayEquals(arrayRange, directRange);

                    java.nio.ByteBuffer fromArray = java.nio.ByteBuffer.allocate(8192);
                    java.nio.ByteBuffer fromDirect = java.nio.ByteBuffer.allocate(8192);
                    fromArray.put(CSD);
                    fromDirect.put(CSD);
                    HdrBitstream.put(fromArray, frame, length, drop);
                    HdrBitstream.put(fromDirect, direct, length, drop);
                    assertEquals(CSD.length + HdrBitstream.putLength(length, drop), fromDirect.position());
                    assertArrayEquals(java.util.Arrays.copyOf(fromArray.array(), fromArray.position()),
                            java.util.Arrays.copyOf(fromDirect.array(), fromDirect.position()));
                    assertEquals(position, direct.position());
                    assertEquals(limit, direct.limit());
                }
            }
        }
    }

    @Test
    public void theLoggedTailEndsAtTheRpuStopByte() {
        byte[] au = accessUnit(5);
        int length = HdrBitstream.queuedLength(true, au, au.length);
        String tail = HdrBitstream.tail(au, length, 8);
        assertEquals(8 * 3 - 1, tail.length());
        assertTrue(tail.endsWith(" 80"));
    }

    /** An AV1 OBU with a single-byte leb128 size field and no extension header. */
    private static byte[] av1Obu(int type, byte[] payload) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write((type << 3) | 0x02);
        int size = payload.length;
        while (size >= 0x80) {
            out.write((size & 0x7F) | 0x80);
            size >>>= 7;
        }
        out.write(size);
        out.write(payload, 0, payload.length);
        return out.toByteArray();
    }

    /** An AV1 ITU-T T.35 metadata OBU matching rust/core/media-policy/src/hdr_dynamic.rs av1_t35_obu. */
    private static byte[] av1T35Obu(byte[] t35Prefix, int extraBytes) {
        ByteArrayOutputStream payload = new ByteArrayOutputStream();
        payload.write(4); // METADATA_TYPE_ITUT_T35
        payload.write(t35Prefix, 0, t35Prefix.length);
        for (int i = 0; i < extraBytes; i++) payload.write(0x11 + (i % 13));
        payload.write(0x80); // trailing_bits
        return av1Obu(5, payload.toByteArray());
    }

    private static final byte[] AV1_TD_SIZED = {0x12, 0x00};
    private static final byte[] AV1_TD_UNSIZED = {0x10};
    private static final byte[] AV1_TD_EXT_SIZED = {0x16, 0x00, 0x00};
    private static final byte[] AV1_TD_EXT_UNSIZED = {0x14, 0x00};
    private static final byte[] AV1_SEQ = av1Obu(1, new byte[] {0x00, 0x00, 0x00, 0x00});
    private static final byte[] AV1_FRAME = av1Obu(6, new byte[] {0x10, 0x20, 0x30, 0x40});
    private static final byte[] AV1_DV_RPU = av1T35Obu(new byte[] {(byte) 0xB5, 0x00, 0x3B, 0x00, 0x00, 0x08, 0x00}, 12);
    private static final byte[] AV1_HDR10_PLUS = av1T35Obu(new byte[] {(byte) 0xB5, 0x00, 0x3C, 0x00, 0x01}, 8);

    @Test
    public void av1TemporalDelimiterEndStripsLeadingTdWithAndWithoutSizeField() {
        byte[][] cases = {
                concat(AV1_TD_SIZED, AV1_SEQ, AV1_FRAME),
                concat(AV1_TD_UNSIZED, AV1_SEQ, AV1_FRAME),
                concat(AV1_TD_EXT_SIZED, AV1_SEQ, AV1_FRAME),
                concat(AV1_TD_EXT_UNSIZED, AV1_SEQ, AV1_FRAME),
                concat(new byte[] {0x12, (byte) 0x80, 0x00}, AV1_SEQ),
                concat(AV1_TD_SIZED, AV1_TD_UNSIZED, AV1_SEQ),
                concat(AV1_SEQ, AV1_FRAME),
                new byte[] {0x12},
                new byte[] {0x14},
                new byte[] {0x12, 0x01, 0x55},
                new byte[] {(byte) 0x92, 0x00, 0x0A, 0x00},
                new byte[0],
        };
        int[] expectedOffsets = {2, 1, 3, 2, 3, 3, 0, 0, 0, 0, 0, 0};
        for (int i = 0; i < cases.length; i++) {
            byte[] frame = cases[i];
            assertEquals("case " + i + " (byte[])", expectedOffsets[i],
                    HdrBitstream.av1TemporalDelimiterEnd(frame, frame.length));
            java.nio.ByteBuffer direct = direct(frame, 16);
            int pos = direct.position();
            int limit = direct.limit();
            assertEquals("case " + i + " (ByteBuffer)", expectedOffsets[i],
                    HdrBitstream.av1TemporalDelimiterEnd(direct, frame.length));
            assertEquals(pos, direct.position());
            assertEquals(limit, direct.limit());
        }

        // Clamps oversized length and ignores <= 0 or null without throwing.
        byte[] tdOnly = AV1_TD_SIZED;
        assertEquals(2, HdrBitstream.av1TemporalDelimiterEnd(tdOnly, 100));
        assertEquals(0, HdrBitstream.av1TemporalDelimiterEnd(tdOnly, 0));
        assertEquals(0, HdrBitstream.av1TemporalDelimiterEnd(tdOnly, -5));
        assertEquals(0, HdrBitstream.av1TemporalDelimiterEnd((byte[]) null, 2));
        java.nio.ByteBuffer directTd = direct(tdOnly, 0);
        assertEquals(2, HdrBitstream.av1TemporalDelimiterEnd(directTd, 100));
        assertEquals(0, HdrBitstream.av1TemporalDelimiterEnd(directTd, 0));
        assertEquals(0, HdrBitstream.av1TemporalDelimiterEnd(directTd, -5));
        assertEquals(0, HdrBitstream.av1TemporalDelimiterEnd((java.nio.ByteBuffer) null, 2));
    }

    @Test
    public void inspectAv1SummarizesLeadingObusAndDetectsDolbyVisionRpu() {
        byte[] dvKeyframe = concat(AV1_TD_SIZED, AV1_SEQ, AV1_HDR10_PLUS, AV1_DV_RPU, AV1_FRAME);
        HdrBitstream.Av1ObuSummary arraySummary = HdrBitstream.inspectAv1(dvKeyframe, dvKeyframe.length);
        assertEquals("TD,SEQ,META(HDR10+),META(DV),FRAME", arraySummary.obuTypes);
        assertTrue(arraySummary.hasDolbyVisionRpu);
        assertEquals(2, arraySummary.leadingTdBytes);

        java.nio.ByteBuffer direct = direct(dvKeyframe, 16);
        int pos = direct.position();
        int limit = direct.limit();
        HdrBitstream.Av1ObuSummary directSummary = HdrBitstream.inspectAv1(direct, dvKeyframe.length);
        assertEquals(arraySummary.obuTypes, directSummary.obuTypes);
        assertEquals(arraySummary.hasDolbyVisionRpu, directSummary.hasDolbyVisionRpu);
        assertEquals(arraySummary.leadingTdBytes, directSummary.leadingTdBytes);
        assertEquals(pos, direct.position());
        assertEquals(limit, direct.limit());

        // Unsized TD (0x10) + unsized trailing FRAME OBU (0x30) still finds the DV RPU OBU.
        byte[] unsizedTdAndFrame = concat(AV1_TD_UNSIZED, AV1_SEQ, AV1_DV_RPU, new byte[] {0x30, 0x01, 0x02});
        HdrBitstream.Av1ObuSummary unsized = HdrBitstream.inspectAv1(unsizedTdAndFrame, unsizedTdAndFrame.length);
        assertEquals("TD,SEQ,META(DV),FRAME", unsized.obuTypes);
        assertTrue(unsized.hasDolbyVisionRpu);
        assertEquals(1, unsized.leadingTdBytes);

        // HDR10+ only (0xB5 0x00 0x3C, not 0xB5 0x00 0x3B) is NOT a Dolby Vision RPU.
        byte[] hdr10Only = concat(AV1_TD_SIZED, AV1_SEQ, AV1_HDR10_PLUS, AV1_FRAME);
        HdrBitstream.Av1ObuSummary noDv = HdrBitstream.inspectAv1(hdr10Only, hdr10Only.length);
        assertEquals("TD,SEQ,META(HDR10+),FRAME", noDv.obuTypes);
        assertFalse(noDv.hasDolbyVisionRpu);
        assertEquals(2, noDv.leadingTdBytes);

        // Trailing DV RPU OBU after FRAME is still detected.
        byte[] trailingRpu = concat(AV1_SEQ, AV1_FRAME, AV1_DV_RPU);
        HdrBitstream.Av1ObuSummary trailing = HdrBitstream.inspectAv1(trailingRpu, trailingRpu.length);
        assertEquals("SEQ,FRAME,META(DV)", trailing.obuTypes);
        assertTrue(trailing.hasDolbyVisionRpu);
        assertEquals(0, trailing.leadingTdBytes);

        // Empty buffer reports "none" and no RPU.
        HdrBitstream.Av1ObuSummary empty = HdrBitstream.inspectAv1(new byte[0], 0);
        assertEquals("none", empty.obuTypes);
        assertFalse(empty.hasDolbyVisionRpu);
        assertEquals(0, empty.leadingTdBytes);
    }
}
