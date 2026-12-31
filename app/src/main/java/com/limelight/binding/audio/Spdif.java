/**
 * Dolby Digital for optical and older ARC receivers: each AC3 frame goes out as one IEC 61937 burst, inside what looks
 * like 16-bit stereo PCM at 48 kHz. Some devices take that and turn plain AC3 into stereo.
 *
 * <p>Adapted from Moonlight V+ (https://github.com/qiin2333/moonlight-vplus), ghjkllasdf-fake, commit 0ff7da58 (#617),
 * GPL-3.0.
 */
package com.limelight.binding.audio;

import java.util.Arrays;

final class Spdif {
    /** One frame's 1536 samples in both channels. */
    static final int BURST_WORDS = 1536 * 2;
    static final int BURST_BYTES = BURST_WORDS * 2;
    private static final int[] KBPS = {32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640};

    private Spdif() {
    }

    /** Fills {@code burst} from one whole AC3 frame; false for anything that is not one at 48 kHz. */
    static boolean pack(byte[] frame, int length, short[] burst) {
        if (length < 6 || word(frame, 0) != 0x0B77) return false;
        int rate = (frame[4] & 0xFF) >> 6, size = frame[4] & 0x3F, version = (frame[5] & 0xFF) >> 3;
        // Version 9 and up is AC3 at half rates or E-AC3, which has bursts of its own.
        if (rate != 0 || size >= KBPS.length * 2 || version > 8 || length != KBPS[size / 2] * 4) return false;
        Arrays.fill(burst, (short) 0);
        burst[0] = (short) 0xF872;
        burst[1] = 0x4E1F;
        burst[2] = (short) ((frame[5] & 7) << 8 | 1);
        burst[3] = (short) (length * 8);
        for (int i = 0; i < length; i += 2) burst[4 + i / 2] = (short) word(frame, i);
        return true;
    }

    private static int word(byte[] frame, int at) {
        return (frame[at] & 0xFF) << 8 | frame[at + 1] & 0xFF;
    }
}
