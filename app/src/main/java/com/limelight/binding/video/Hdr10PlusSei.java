package com.limelight.binding.video;

import java.nio.ByteBuffer;
import java.util.Arrays;

/**
 * The HDR10+ metadata of a frame on its way to the decoder, for "Render through Vulkan", which
 * hands it to the output window itself (jni/vulkan/hdr10plus_window.h): the T.35 payload of an
 * ST 2094-40 message from itu_t_t35_country_code on, the form the window takes. Apart from
 * MediaCodec so it can be tested with the host's own bytes.
 * <ul>
 * <li>HEVC: a user_data_registered_itu_t_t35 message (SEI payload type 4) in a prefix SEI NAL unit
 * before the first slice.</li>
 * <li>AV1: a metadata OBU of type ITU-T T.35 (4) before the first frame, frame header or tile
 * group OBU.</li>
 * </ul>
 * Only HDR10+ is taken: country US (0xB5), provider 0x003C, provider-oriented code 0x0001,
 * application identifier 4. Other T.35 messages (HDR Vivid, Dolby Vision) are passed over.
 */
public final class Hdr10PlusSei {
    private Hdr10PlusSei() {}

    /** Pass as previous to detect any HDR10+ payload without comparing or copying its bytes. */
    static final byte[] PRESENCE_ONLY = new byte[0];

    /** The first bytes of every HDR10+ T.35 payload. */
    static final byte[] HEADER = {(byte) 0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04};

    private static final int HEVC_LAST_VCL = 31;
    private static final int HEVC_PREFIX_SEI = 39;
    private static final int SEI_USER_DATA_REGISTERED_ITU_T_T35 = 4;
    private static final int OBU_FRAME_HEADER = 3;
    private static final int OBU_TILE_GROUP = 4;
    private static final int OBU_METADATA = 5;
    private static final int OBU_FRAME = 6;
    private static final int OBU_REDUNDANT_FRAME_HEADER = 7;
    private static final int METADATA_TYPE_ITUT_T35 = 4;

    /** Reusable scratch space so unchanged HDR10+ metadata allocates zero objects per frame. */
    public static final class Scratch {
        byte[] rbsp = new byte[256];
        int pos;
        /** Where the NAL unit or OBU of the payload found last begins (start code included) and ends. */
        final int[] unit = new int[2];

        byte[] ensure(int size) {
            if (rbsp.length < size) rbsp = new byte[size];
            return rbsp;
        }
    }

    /** The HDR10+ payload of an HEVC access unit in Annex B, or null when it has none before its first slice. */
    public static byte[] hevc(byte[] data, int length) {
        return hevcIfChanged(data, length, null, new Scratch());
    }

    /** {@link #hevc(byte[], int)} for a frame handed over in place; its position and limit stay as they are. */
    public static byte[] hevc(ByteBuffer data, int length) {
        return hevcIfChanged(data, length, null, new Scratch());
    }

    /**
     * Zero-allocation HEVC HDR10+ scan when unchanged: returns {@code previous} (same reference) if
     * the frame carries identical metadata, a fresh copy if changed, or {@code null} if absent.
     */
    public static byte[] hevcIfChanged(byte[] data, int length, byte[] previous, Scratch scratch) {
        int code = HdrBitstream.startCode(data, 0, length);
        while (code >= 0) {
            int header = code + 3;
            if (header + 1 >= length) return null;
            int type = (data[header] >> 1) & 0x3F;
            if (type <= HEVC_LAST_VCL) return null;
            int next = HdrBitstream.startCode(data, header, length);
            if (type == HEVC_PREFIX_SEI) {
                byte[] t35 = seiT35(data, header + 2, next < 0 ? length : next, previous, scratch);
                if (t35 != null) {
                    scratch.unit[0] = HdrBitstream.unitStart(data, code);
                    scratch.unit[1] = next < 0 ? length : HdrBitstream.unitStart(data, next);
                    return t35;
                }
            }
            code = next;
        }
        return null;
    }

    public static byte[] hevcIfChanged(ByteBuffer data, int length, byte[] previous, Scratch scratch) {
        int code = HdrBitstream.startCode(data, 0, length);
        while (code >= 0) {
            int header = code + 3;
            if (header + 1 >= length) return null;
            int type = (data.get(header) >> 1) & 0x3F;
            if (type <= HEVC_LAST_VCL) return null;
            int next = HdrBitstream.startCode(data, header, length);
            if (type == HEVC_PREFIX_SEI) {
                byte[] t35 = seiT35(data, header + 2, next < 0 ? length : next, previous, scratch);
                if (t35 != null) {
                    scratch.unit[0] = HdrBitstream.unitStart(data, code);
                    scratch.unit[1] = next < 0 ? length : HdrBitstream.unitStart(data, next);
                    return t35;
                }
            }
            code = next;
        }
        return null;
    }

    /**
     * The HDR10+ payload of an AV1 temporal unit (OBUs with size fields, the last one may go without),
     * or null when it has none before its first frame.
     */
    public static byte[] av1(byte[] data, int length) {
        return av1IfChanged(data, length, null, new Scratch());
    }

    /** {@link #av1(byte[], int)} for a frame handed over in place; its position and limit stay as they are. */
    public static byte[] av1(ByteBuffer data, int length) {
        return av1IfChanged(data, length, null, new Scratch());
    }

    /**
     * Zero-allocation AV1 HDR10+ scan when unchanged: returns {@code previous} (same reference) if
     * the frame carries identical metadata, a fresh copy if changed, or {@code null} if absent.
     */
    public static byte[] av1IfChanged(byte[] data, int length, byte[] previous, Scratch scratch) {
        scratch.pos = 0;
        while (scratch.pos < length) {
            int header = data[scratch.pos] & 0xFF;
            if ((header & 0x80) != 0) return null;
            int type = (header >> 3) & 0x0F;
            int start = scratch.pos;
            scratch.pos += (header & 0x04) != 0 ? 2 : 1;
            int end = length;
            if ((header & 0x02) != 0) {
                long size = leb128(data, scratch, length);
                if (size < 0 || size > length - scratch.pos) return null;
                end = scratch.pos + (int) size;
            }
            if (scratch.pos > end) return null;
            if (type == OBU_FRAME_HEADER || type == OBU_TILE_GROUP || type == OBU_FRAME ||
                    type == OBU_REDUNDANT_FRAME_HEADER) {
                return null;
            }
            if (type == OBU_METADATA && leb128(data, scratch, end) == METADATA_TYPE_ITUT_T35) {
                int last = end;
                while (last > scratch.pos && data[last - 1] == 0) last--;
                if (last > scratch.pos && data[last - 1] == (byte) 0x80 && isHdr10Plus(data, scratch.pos, last - 1)) {
                    int len = last - 1 - scratch.pos;
                    scratch.unit[0] = start;
                    scratch.unit[1] = end;
                    if (matches(previous, data, scratch.pos, len)) return previous;
                    return Arrays.copyOfRange(data, scratch.pos, last - 1);
                }
            }
            scratch.pos = end;
        }
        return null;
    }

    public static byte[] av1IfChanged(ByteBuffer data, int length, byte[] previous, Scratch scratch) {
        scratch.pos = 0;
        while (scratch.pos < length) {
            int header = data.get(scratch.pos) & 0xFF;
            if ((header & 0x80) != 0) return null;
            int type = (header >> 3) & 0x0F;
            int start = scratch.pos;
            scratch.pos += (header & 0x04) != 0 ? 2 : 1;
            int end = length;
            if ((header & 0x02) != 0) {
                long size = leb128(data, scratch, length);
                if (size < 0 || size > length - scratch.pos) return null;
                end = scratch.pos + (int) size;
            }
            if (scratch.pos > end) return null;
            if (type == OBU_FRAME_HEADER || type == OBU_TILE_GROUP || type == OBU_FRAME ||
                    type == OBU_REDUNDANT_FRAME_HEADER) {
                return null;
            }
            if (type == OBU_METADATA && leb128(data, scratch, end) == METADATA_TYPE_ITUT_T35) {
                // The payload ends with trailing_bits: a one bit, then zeros to the end of the OBU.
                int last = end;
                while (last > scratch.pos && data.get(last - 1) == 0) last--;
                if (last > scratch.pos && data.get(last - 1) == (byte) 0x80 && isHdr10Plus(data, scratch.pos, last - 1)) {
                    int len = last - 1 - scratch.pos;
                    scratch.unit[0] = start;
                    scratch.unit[1] = end;
                    if (matches(previous, data, scratch.pos, len)) return previous;
                    byte[] t35 = new byte[len];
                    for (int i = 0; i < len; i++) t35[i] = data.get(scratch.pos + i);
                    return t35;
                }
            }
            scratch.pos = end;
        }
        return null;
    }

    /** The HDR10+ payload among the SEI messages of the NAL unit body from {@code from} to {@code end}, or null. */
    private static byte[] seiT35(byte[] data, int from, int end, byte[] previous, Scratch scratch) {
        byte[] rbsp = scratch.ensure(end - from);
        int length = unescapeInto(data, from, end, rbsp);
        return seiT35FromRbsp(rbsp, length, previous);
    }

    private static byte[] seiT35(ByteBuffer data, int from, int end, byte[] previous, Scratch scratch) {
        byte[] rbsp = scratch.ensure(end - from);
        int length = unescapeInto(data, from, end, rbsp);
        return seiT35FromRbsp(rbsp, length, previous);
    }

    private static byte[] seiT35FromRbsp(byte[] rbsp, int length, byte[] previous) {
        int at = 0;
        while (at < length && rbsp[at] != (byte) 0x80) {
            int payloadType = 0;
            while (at < length && rbsp[at] == (byte) 0xFF) {
                payloadType += 255;
                at++;
            }
            if (at >= length) return null;
            payloadType += rbsp[at++] & 0xFF;
            int payloadSize = 0;
            while (at < length && rbsp[at] == (byte) 0xFF) {
                payloadSize += 255;
                at++;
            }
            if (at >= length) return null;
            payloadSize += rbsp[at++] & 0xFF;
            if (payloadSize > length - at) return null;
            if (payloadType == SEI_USER_DATA_REGISTERED_ITU_T_T35 && isHdr10Plus(rbsp, at, at + payloadSize)) {
                if (matches(previous, rbsp, at, payloadSize)) return previous;
                return Arrays.copyOfRange(rbsp, at, at + payloadSize);
            }
            at += payloadSize;
        }
        return null;
    }

    private static boolean matches(byte[] previous, byte[] data, int from, int len) {
        if (previous == PRESENCE_ONLY) return true;
        if (previous == null || previous.length != len) return false;
        for (int i = 0; i < len; i++) if (previous[i] != data[from + i]) return false;
        return true;
    }

    private static boolean matches(byte[] previous, ByteBuffer data, int from, int len) {
        if (previous == PRESENCE_ONLY) return true;
        if (previous == null || previous.length != len) return false;
        for (int i = 0; i < len; i++) if (previous[i] != data.get(from + i)) return false;
        return true;
    }

    private static boolean isHdr10Plus(byte[] data, int from, int end) {
        if (end - from < HEADER.length) return false;
        for (int i = 0; i < HEADER.length; i++) {
            if (data[from + i] != HEADER[i]) return false;
        }
        return true;
    }

    private static boolean isHdr10Plus(ByteBuffer data, int from, int end) {
        if (end - from < HEADER.length) return false;
        for (int i = 0; i < HEADER.length; i++) {
            if (data.get(from + i) != HEADER[i]) return false;
        }
        return true;
    }

    /** The bytes from {@code from} to {@code end} without the emulation prevention bytes (the 03 of 00 00 03). */
    static byte[] unescape(byte[] data, int from, int end) {
        byte[] out = new byte[end - from];
        int n = unescapeInto(data, from, end, out);
        return n == out.length ? out : Arrays.copyOf(out, n);
    }

    static byte[] unescape(ByteBuffer data, int from, int end) {
        byte[] out = new byte[end - from];
        int n = unescapeInto(data, from, end, out);
        return n == out.length ? out : Arrays.copyOf(out, n);
    }

    private static int unescapeInto(byte[] data, int from, int end, byte[] out) {
        int n = 0;
        int zeros = 0;
        for (int i = from; i < end; i++) {
            byte b = data[i];
            if (zeros >= 2 && b == 3) {
                zeros = 0;
                continue;
            }
            out[n++] = b;
            zeros = b == 0 ? zeros + 1 : 0;
        }
        return n;
    }

    private static int unescapeInto(ByteBuffer data, int from, int end, byte[] out) {
        int n = 0;
        int zeros = 0;
        for (int i = from; i < end; i++) {
            byte b = data.get(i);
            if (zeros >= 2 && b == 3) {
                zeros = 0;
                continue;
            }
            out[n++] = b;
            zeros = b == 0 ? zeros + 1 : 0;
        }
        return n;
    }

    /** A leb128 value at {@code scratch.pos}, which moves past it, or -1 when it runs past {@code end} or 8 bytes. */
    private static long leb128(byte[] data, Scratch scratch, int end) {
        long value = 0;
        for (int i = 0; i < 8; i++) {
            if (scratch.pos >= end) return -1;
            int b = data[scratch.pos++] & 0xFF;
            value |= (long) (b & 0x7F) << (7 * i);
            if ((b & 0x80) == 0) return value;
        }
        return -1;
    }

    private static long leb128(ByteBuffer data, Scratch scratch, int end) {
        long value = 0;
        for (int i = 0; i < 8; i++) {
            if (scratch.pos >= end) return -1;
            int b = data.get(scratch.pos++) & 0xFF;
            value |= (long) (b & 0x7F) << (7 * i);
            if ((b & 0x80) == 0) return value;
        }
        return -1;
    }
}
