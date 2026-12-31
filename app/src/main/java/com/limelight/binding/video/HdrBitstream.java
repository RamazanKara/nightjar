package com.limelight.binding.video;

import android.os.Build;

import com.limelight.nvstream.jni.MoonBridge;

import java.nio.Buffer;
import java.nio.ByteBuffer;
import java.util.Locale;

/**
 * HDR fixes and bitstream inspections for HEVC access units and AV1 temporal units on their way to
 * the decoder, apart from MediaCodec so they can be tested with made-up bytes.
 */
public final class HdrBitstream {
    private HdrBitstream() {}

    /**
     * The length of a picture data buffer to queue: a Dolby Vision access unit without the zero
     * bytes after its last NAL unit, anything else as it came.
     * <p>
     * The Rubylight host puts the RPU (NAL unit type 62) last, and the zero padding of the last
     * FEC shard follows it: moonlight-common-c and nightjar-core trim that padding only for codecs
     * other than H.264 and HEVC, where it is legal trailing_zero_8bits. MediaTek's Dolby Vision
     * parser reads those zeros as RPU extension data and rejects every RPU ("level 0 extension with
     * length 2147483647"), so the decoder shows only the base layer. Every NAL unit ends with a
     * nonzero byte (rbsp_stop_one_bit, or the 0x03 that follows a cabac_zero_word), so nothing of
     * the picture or the RPU is lost.
     */
    public static int queuedLength(boolean dolbyVision, byte[] data, int length) {
        if (!dolbyVision) return length;
        int end = length;
        while (end > 0 && data[end - 1] == 0) {
            end--;
        }
        return end;
    }

    /**
     * {@link #queuedLength(boolean, byte[], int)} for a frame handed over in place: offsets count from
     * the buffer's start, and its position and limit stay as they are (as in every method here).
     */
    public static int queuedLength(boolean dolbyVision, ByteBuffer data, int length) {
        if (!dolbyVision) return length;
        int end = length;
        while (end >= 8 && data.getLong(end - 8) == 0) end -= 8;
        while (end > 0 && data.get(end - 1) == 0) {
            end--;
        }
        return end;
    }

    // An RPU is at most about 500 bytes; a slice this near the end means there is none.
    private static final int RPU_SEARCH_BYTES = 4096;
    private static final int HEVC_RPU = 62;

    /**
     * Whether the last NAL unit of an HEVC access unit is a Dolby Vision RPU, whatever zero bytes
     * follow it. An NVIDIA Shield's Dolby Vision decoder takes the device's hardware composer down,
     * and Android with it, on frames without one (nightjar#193).
     */
    public static boolean endsInRpu(byte[] data, int length) {
        return rpuQueuedLength(data, length) >= 0;
    }

    /** {@link #endsInRpu(byte[], int)} for a frame handed over in place. */
    public static boolean endsInRpu(ByteBuffer data, int length) {
        return rpuQueuedLength(data, length) >= 0;
    }

    /**
     * Trims trailing zero bytes and verifies the last NAL unit is an HEVC Dolby Vision RPU in one
     * pass. Returns the trimmed length if an RPU is found, or -1 if not.
     */
    public static int rpuQueuedLength(byte[] data, int length) {
        int end = queuedLength(true, data, length);
        for (int i = end - 4; i >= Math.max(0, end - RPU_SEARCH_BYTES); i--) {
            if (data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1) return isRpu(data[i + 3]) ? end : -1;
        }
        return -1;
    }

    /** {@link #rpuQueuedLength(byte[], int)} for a frame handed over in place. */
    public static int rpuQueuedLength(ByteBuffer data, int length) {
        int end = queuedLength(true, data, length);
        int first = Math.max(0, end - RPU_SEARCH_BYTES);
        int i = end - 4;
        while (i >= first) {
            if (i - first >= 7 && !containsZero(data.getLong(i - 7))) {
                i -= 8;
                continue;
            }
            int stop = Math.max(i - 7, first);
            for (; i >= stop; i--) {
                if (data.get(i) == 0 && data.get(i + 1) == 0 && data.get(i + 2) == 1) {
                    return isRpu(data.get(i + 3)) ? end : -1;
                }
            }
        }
        return -1;
    }

    private static boolean isRpu(byte nalHeader) {
        return (nalHeader >> 1 & 0x3f) == HEVC_RPU;
    }

    /**
     * Whether a Dolby Vision access unit in {@code videoFormat} ends at its RPU, so that
     * {@link #queuedLength} trims it: HEVC (profile 8), whose RPU NAL unit comes last. An AV1 frame
     * (profile 10) carries its RPU in a metadata OBU before the frame, and the bridge trims the
     * padding of AV1 itself.
     */
    public static boolean endsAtRpu(int videoFormat) {
        return (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0;
    }

    /**
     * Whether the host's HDR Vivid SEI is kept from this decoder. MediaTek's HEVC and Dolby Vision
     * decoders prefer HDR Vivid to the HDR10 and HDR10+ the stream also carries, and a display
     * without Vivid (Android has no HDR type for it) then shows the picture as SDR: a TCL C6K logs
     * "oriInFmt[Hdr HDRVIVID -> SDR]". With no dynamic metadata at all (hdr_dynamic_metadata off)
     * its Dolby Vision decoder showed the same stream as HDR10, and its AV1 decoder shows HDR10+.
     * Only HEVC streams ({@code videoFormat}), through the HEVC or the Dolby Vision profile 8
     * decoder: AV1 has no Vivid carriage, and a profile 10 decoder gets AV1 OBUs. Dolby's own
     * decoder name says nothing of the chip under it, so the chip decides there: its maker (Android 12),
     * or MediaTek's own decoders beside Dolby's (older Android, and TVs that name no chip maker).
     */
    public static boolean dropsVivid(String decoderName, int videoFormat) {
        String name = decoderName.toLowerCase(java.util.Locale.ROOT);
        boolean hevc = (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0;
        return hevc && (name.startsWith("c2.mtk.") || name.startsWith("omx.mtk.") ||
                (name.startsWith("c2.dolby.") || name.startsWith("omx.dolby.")) &&
                        (isMediaTekChip() || MediaCodecCapabilities.hasMediaTekDecoder()));
    }

    private static boolean isMediaTekChip() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || Build.SOC_MANUFACTURER == null) return false;
        String maker = Build.SOC_MANUFACTURER.trim().toLowerCase(java.util.Locale.ROOT);
        return maker.startsWith("mediatek") || maker.equals("mtk");
    }

    private static final int HEVC_LAST_VCL = 31;
    private static final int HEVC_PREFIX_SEI = 39;
    private static final int SEI_USER_DATA_REGISTERED_ITU_T_T35 = 4;
    /** The T.35 header of an HDR10+ message: USA, provider Samsung (0x003C), provider-oriented code 0x0001. */
    private static final byte[] HDR10_PLUS_T35 = {(byte) 0xB5, 0x00, 0x3C, 0x00, 0x01};
    /** The T.35 header of an HDR Vivid message: China, provider CUVA (0x0004), provider-oriented code 0x0005. */
    private static final byte[] VIVID_T35 = {0x26, 0x00, 0x04, 0x00, 0x05};

    /**
     * Finds the first HDR Vivid SEI NAL unit before the first slice of an HEVC access unit:
     * {@code range} gets the offset of its start code (with a leading zero_byte) and the offset of
     * the next NAL unit's, or {@code length}. Returns false, with {@code range} untouched, when there
     * is none.
     * <p>
     * The Rubylight host sends HDR10+ and HDR Vivid with every HDR frame, each message in its own
     * prefix SEI NAL unit (hdr_dynamic::hevc_t35_sei), before the first slice.
     * <p>
     * With {@code hdr10Plus} the range is the first run of HDR10+ and HDR Vivid units, for a Dolby
     * Vision decoder: beside the frame's Dolby Vision data the HDR10+ SEI leaves the picture black
     * on MediaTek's (Fire TV 4K sticks, Google TV Streamer and TCL TVs, androidx/media issue 1895).
     * Kodi and a Media3 proposal (pull request 3085) leave it out there too.
     */
    public static boolean findVividSei(byte[] data, int length, boolean hdr10Plus, int[] range) {
        boolean found = false;
        int code = startCode(data, 0, length);
        while (code >= 0) {
            int header = code + 3;
            if (header + 1 >= length) return found;
            int type = (data[header] >> 1) & 0x3F;
            if (type <= HEVC_LAST_VCL) return found;
            int next = startCode(data, header, length);
            int end = next < 0 ? length : unitStart(data, next);
            if (type == HEVC_PREFIX_SEI && (isT35(data, header + 2, end, VIVID_T35) ||
                    hdr10Plus && isT35(data, header + 2, end, HDR10_PLUS_T35))) {
                if (!found) range[0] = unitStart(data, code);
                range[1] = end;
                if (!hdr10Plus) return true;
                found = true;
            } else if (found) {
                return true;
            }
            code = next;
        }
        return found;
    }

    public static boolean findVividSei(byte[] data, int length, int[] range) {
        return findVividSei(data, length, false, range);
    }

    public static boolean findVividSei(ByteBuffer data, int length, int[] range) {
        return findVividSei(data, length, false, range);
    }

    public static boolean findVividSei(ByteBuffer data, int length, boolean hdr10Plus, int[] range) {
        boolean found = false;
        int code = startCode(data, 0, length);
        while (code >= 0) {
            int header = code + 3;
            if (header + 1 >= length) return found;
            int type = (data.get(header) >> 1) & 0x3F;
            if (type <= HEVC_LAST_VCL) return found;
            int next = startCode(data, header, length);
            int end = next < 0 ? length : unitStart(data, next);
            if (type == HEVC_PREFIX_SEI && (isT35(data, header + 2, end, VIVID_T35) ||
                    hdr10Plus && isT35(data, header + 2, end, HDR10_PLUS_T35))) {
                if (!found) range[0] = unitStart(data, code);
                range[1] = end;
                if (!hdr10Plus) return true;
                found = true;
            } else if (found) {
                return true;
            }
            code = next;
        }
        return found;
    }

    /** The number of bytes {@link #put} queues: {@code length} without the range {@code drop}, if any. */
    public static int putLength(int length, int[] drop) {
        return drop == null ? length : length - (drop[1] - drop[0]);
    }

    /**
     * Puts the first {@code length} bytes of {@code data} into a decoder input buffer after what it
     * already holds (the parameter sets of a fused IDR frame), without the bytes from
     * {@code drop[0]} to {@code drop[1]} unless {@code drop} is null.
     */
    public static void put(ByteBuffer buffer, byte[] data, int length, int[] drop) {
        if (drop == null) {
            buffer.put(data, 0, length);
        } else {
            buffer.put(data, 0, drop[0]);
            buffer.put(data, drop[1], length - drop[1]);
        }
    }

    /** {@link #put(ByteBuffer, byte[], int, int[])} from a frame handed over in place, in bulk without allocating a view. */
    public static void put(ByteBuffer buffer, ByteBuffer data, int length, int[] drop) {
        if (drop == null) {
            putSlice(buffer, data, 0, length);
        } else {
            putSlice(buffer, data, 0, drop[0]);
            putSlice(buffer, data, drop[1], length);
        }
    }

    private static void putSlice(ByteBuffer dst, ByteBuffer src, int from, int end) {
        if (from >= end) return;
        int origPos = src.position();
        int origLimit = src.limit();
        int cap = src.capacity();
        // Buffer's own position and limit: old Android lacks ByteBuffer's covariant ones.
        Buffer view = src;
        view.limit(cap);
        view.position(from);
        view.limit(end);
        try {
            dst.put(src);
        } finally {
            view.limit(cap);
            view.position(origPos);
            view.limit(origLimit);
        }
    }

    /** The bytes of {@code data} from {@code from} to {@code end}, in a view that leaves its position and limit alone. */
    static ByteBuffer range(ByteBuffer data, int from, int end) {
        ByteBuffer view = data.duplicate();
        // Buffer's own position and limit: old Android lacks ByteBuffer's covariant ones.
        ((Buffer) view).limit(end);
        ((Buffer) view).position(from);
        return view;
    }

    /** Whether the SEI payload at {@code at} is a T.35 message with this header. */
    private static boolean isT35(byte[] data, int at, int end, byte[] t35) {
        int payloadType = 0;
        while (at < end && data[at] == (byte) 0xFF) {
            payloadType += 255;
            at++;
        }
        if (at >= end || payloadType + (data[at++] & 0xFF) != SEI_USER_DATA_REGISTERED_ITU_T_T35) return false;
        while (at < end && data[at] == (byte) 0xFF) at++;
        at++;
        if (at + t35.length > end) return false;
        for (int i = 0; i < t35.length; i++) {
            if (data[at + i] != t35[i]) return false;
        }
        return true;
    }

    private static boolean isT35(ByteBuffer data, int at, int end, byte[] t35) {
        int payloadType = 0;
        while (at < end && data.get(at) == (byte) 0xFF) {
            payloadType += 255;
            at++;
        }
        if (at >= end || payloadType + (data.get(at++) & 0xFF) != SEI_USER_DATA_REGISTERED_ITU_T_T35) return false;
        // The size, whose value does not matter here.
        while (at < end && data.get(at) == (byte) 0xFF) at++;
        at++;
        if (at + t35.length > end) return false;
        for (int i = 0; i < t35.length; i++) {
            if (data.get(at + i) != t35[i]) return false;
        }
        return true;
    }

    /** The offset of the next 00 00 01 at or after {@code from}, or -1. */
    static int startCode(byte[] data, int from, int length) {
        for (int i = from; i + 2 < length; i++) {
            if (data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1) return i;
        }
        return -1;
    }

    // Subtraction sets a high bit in a previously low byte iff the word has a
    // zero byte, in either byte order. Check candidate start positions in groups
    // of eight, allowing the rest of the start code to cross the word boundary.
    private static boolean containsZero(long word) {
        return ((word - 0x0101010101010101L) & ~word & 0x8080808080808080L) != 0;
    }

    static int startCode(ByteBuffer data, int from, int length) {
        // The common case is a three- or four-byte start code at the buffer head.
        int i = from;
        int end = length - 2;
        if (i < end && data.get(i) == 0 && data.get(i + 1) == 0) {
            if (data.get(i + 2) == 1) return i;
            if (i + 1 < end && data.get(i + 2) == 0 && data.get(i + 3) == 1) return i + 1;
        }
        while (i < end) {
            if (end - i >= 8 && !containsZero(data.getLong(i))) {
                i += 8;
                continue;
            }
            int stop = i + Math.min(8, end - i);
            for (; i < stop; i++) {
                if (data.get(i) == 0 && data.get(i + 1) == 0 && data.get(i + 2) == 1) return i;
            }
        }
        return -1;
    }

    /** A start code's offset, with the zero_byte of a four-byte start code. */
    static int unitStart(byte[] data, int code) {
        return code > 0 && data[code - 1] == 0 ? code - 1 : code;
    }

    static int unitStart(ByteBuffer data, int code) {
        return code > 0 && data.get(code - 1) == 0 ? code - 1 : code;
    }

    /** The bytes before {@code end}, at most {@code count}, as hex for a log line. */
    static String tail(byte[] data, int end, int count) {
        return tail(ByteBuffer.wrap(data), end, count);
    }

    static String tail(ByteBuffer data, int end, int count) {
        StringBuilder hex = new StringBuilder();
        for (int i = Math.max(0, end - count); i < end; i++) {
            if (hex.length() != 0) hex.append(' ');
            hex.append(String.format("%02x", data.get(i) & 0xff));
        }
        return hex.toString();
    }

    private static final int OBU_SEQUENCE_HEADER = 1;
    private static final int OBU_TEMPORAL_DELIMITER = 2;
    private static final int OBU_FRAME_HEADER = 3;
    private static final int OBU_TILE_GROUP = 4;
    private static final int OBU_METADATA = 5;
    private static final int OBU_FRAME = 6;
    private static final int OBU_REDUNDANT_FRAME_HEADER = 7;
    private static final int OBU_TILE_LIST = 8;
    private static final int OBU_PADDING = 15;
    private static final int METADATA_TYPE_ITUT_T35 = 4;
    private static final int MAX_INSPECTED_OBUS = 64;
    private static final int MAX_SUMMARY_OBUS = 8;

    /** Leading AV1 OBU summary and Dolby Vision T.35 RPU presence check. */
    public static final class Av1ObuSummary {
        public final String obuTypes;
        public final boolean hasDolbyVisionRpu;
        public final int leadingTdBytes;

        Av1ObuSummary(String obuTypes, boolean hasDolbyVisionRpu, int leadingTdBytes) {
            this.obuTypes = obuTypes;
            this.hasDolbyVisionRpu = hasDolbyVisionRpu;
            this.leadingTdBytes = leadingTdBytes;
        }
    }

    /**
     * Byte offset past any leading AV1 {@code OBU_TEMPORAL_DELIMITER} OBUs ({@code obu_type == 2},
     * with or without {@code obu_has_size_field}), or 0 when the frame does not start with one.
     * <p>
     * AV1-ISOBMFF and Dolby's Media3 {@code c2.dolby.vision.decoder} sample framing forbid
     * temporal delimiter OBUs inside submitted samples (nightjar#249).
     */
    public static int av1TemporalDelimiterEnd(byte[] data, int length) {
        if (data == null || length <= 0) return 0;
        int end = Math.min(length, data.length);
        int pos = 0;
        while (pos < end) {
            int next = skipAv1TemporalDelimiter(data, pos, end);
            if (next <= pos) break;
            pos = next;
        }
        return pos;
    }

    /** {@link #av1TemporalDelimiterEnd(byte[], int)} for a frame handed over in place. */
    public static int av1TemporalDelimiterEnd(ByteBuffer data, int length) {
        if (data == null || length <= 0) return 0;
        int end = Math.min(length, data.capacity());
        int pos = 0;
        while (pos < end) {
            int next = skipAv1TemporalDelimiter(data, pos, end);
            if (next <= pos) break;
            pos = next;
        }
        return pos;
    }

    private static int skipAv1TemporalDelimiter(byte[] data, int pos, int length) {
        int header = data[pos] & 0xFF;
        if ((header & 0x80) != 0) return pos;
        if (((header >> 3) & 0x0F) != OBU_TEMPORAL_DELIMITER) return pos;
        int next = pos + ((header & 0x04) != 0 ? 2 : 1);
        if (next > length) return pos;
        if ((header & 0x02) == 0) {
            // Per AV1 §5.6, temporal_delimiter_obu() has an empty payload (0 bytes).
            return next;
        }
        long size = 0;
        for (int i = 0; i < 8; i++) {
            if (next >= length) return pos;
            int b = data[next++] & 0xFF;
            size |= (long) (b & 0x7F) << (7 * i);
            if ((b & 0x80) == 0) {
                return size == 0 ? next : pos;
            }
        }
        return pos;
    }

    private static int skipAv1TemporalDelimiter(ByteBuffer data, int pos, int length) {
        int header = data.get(pos) & 0xFF;
        if ((header & 0x80) != 0) return pos;
        if (((header >> 3) & 0x0F) != OBU_TEMPORAL_DELIMITER) return pos;
        int next = pos + ((header & 0x04) != 0 ? 2 : 1);
        if (next > length) return pos;
        if ((header & 0x02) == 0) {
            return next;
        }
        long size = 0;
        for (int i = 0; i < 8; i++) {
            if (next >= length) return pos;
            int b = data.get(next++) & 0xFF;
            size |= (long) (b & 0x7F) << (7 * i);
            if ((b & 0x80) == 0) {
                return size == 0 ? next : pos;
            }
        }
        return pos;
    }

    /**
     * Inspects an AV1 temporal unit's OBUs, returning a compact summary of leading OBU types,
     * whether a Dolby Vision T.35 RPU metadata OBU ({@code 0xB5 0x00 0x3B}) is present, and the
     * byte count of any leading {@code OBU_TEMPORAL_DELIMITER} OBUs.
     */
    public static Av1ObuSummary inspectAv1(byte[] data, int length) {
        int clamped = Math.max(0, Math.min(length, data.length));
        return inspectAv1(ByteBuffer.wrap(data, 0, clamped), clamped);
    }

    /** {@link #inspectAv1(byte[], int)} for a frame handed over in place. */
    public static Av1ObuSummary inspectAv1(ByteBuffer data, int length) {
        int clamped = Math.max(0, Math.min(length, data.capacity()));
        int leadingTdBytes = av1TemporalDelimiterEnd(data, clamped);
        StringBuilder types = new StringBuilder();
        boolean hasDolbyVisionRpu = false;
        int pos = 0;
        int count = 0;
        int extra = 0;
        int[] cursor = new int[1];

        while (pos < clamped && count < MAX_INSPECTED_OBUS) {
            int header = data.get(pos) & 0xFF;
            if ((header & 0x80) != 0) {
                appendObuLabel(types, "BAD", count);
                break;
            }
            int type = (header >> 3) & 0x0F;
            int payloadStart = pos + ((header & 0x04) != 0 ? 2 : 1);
            if (payloadStart > clamped) {
                appendObuLabel(types, "TRUNC", count);
                break;
            }
            int obuEnd;
            if ((header & 0x02) != 0) {
                cursor[0] = payloadStart;
                long size = readLeb128(data, cursor, clamped);
                payloadStart = cursor[0];
                if (size < 0 || size > clamped - payloadStart) {
                    appendObuLabel(types, "TRUNC", count);
                    break;
                }
                obuEnd = payloadStart + (int) size;
            } else if (type == OBU_TEMPORAL_DELIMITER) {
                obuEnd = payloadStart;
            } else {
                obuEnd = clamped;
            }

            String label;
            if (type == OBU_METADATA) {
                cursor[0] = payloadStart;
                long metaType = readLeb128(data, cursor, obuEnd);
                int t35Start = cursor[0];
                if (metaType == METADATA_TYPE_ITUT_T35) {
                    if (obuEnd - t35Start >= 3) {
                        int b0 = data.get(t35Start) & 0xFF;
                        int b1 = data.get(t35Start + 1) & 0xFF;
                        int b2 = data.get(t35Start + 2) & 0xFF;
                        if (b0 == 0xB5 && b1 == 0x00 && b2 == 0x3B) {
                            hasDolbyVisionRpu = true;
                            label = "META(DV)";
                        } else if (b0 == 0xB5 && b1 == 0x00 && b2 == 0x3C) {
                            label = "META(HDR10+)";
                        } else {
                            label = String.format(Locale.ROOT, "META(T35:%02x%02x%02x)", b0, b1, b2);
                        }
                    } else {
                        label = "META(T35)";
                    }
                } else if (metaType >= 0) {
                    label = "META(" + metaType + ")";
                } else {
                    label = "META(BAD)";
                }
            } else {
                label = av1ObuTypeName(type);
            }

            if (count < MAX_SUMMARY_OBUS) {
                appendObuLabel(types, label, count);
            } else {
                extra++;
            }
            count++;
            pos = obuEnd;
        }
        if (extra > 0) {
            types.append(",+").append(extra);
        }
        return new Av1ObuSummary(types.length() == 0 ? "none" : types.toString(), hasDolbyVisionRpu, leadingTdBytes);
    }

    private static void appendObuLabel(StringBuilder types, String label, int count) {
        if (count >= MAX_SUMMARY_OBUS) return;
        if (types.length() != 0) types.append(',');
        types.append(label);
    }

    private static String av1ObuTypeName(int type) {
        switch (type) {
            case OBU_SEQUENCE_HEADER: return "SEQ";
            case OBU_TEMPORAL_DELIMITER: return "TD";
            case OBU_FRAME_HEADER: return "FH";
            case OBU_TILE_GROUP: return "TG";
            case OBU_METADATA: return "META";
            case OBU_FRAME: return "FRAME";
            case OBU_REDUNDANT_FRAME_HEADER: return "RFH";
            case OBU_TILE_LIST: return "TL";
            case OBU_PADDING: return "PAD";
            default: return "OBU" + type;
        }
    }

    private static long readLeb128(ByteBuffer data, int[] cursor, int end) {
        long value = 0;
        int pos = cursor[0];
        for (int i = 0; i < 8; i++) {
            if (pos >= end) return -1;
            int b = data.get(pos++) & 0xFF;
            value |= (long) (b & 0x7F) << (7 * i);
            if ((b & 0x80) == 0) {
                cursor[0] = pos;
                return value;
            }
        }
        return -1;
    }
}
