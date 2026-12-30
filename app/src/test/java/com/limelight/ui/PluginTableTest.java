/** Check the Android table format on the JVM without shadows for Android's resource loader. */
package com.limelight.ui;

import org.junit.Test;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.TreeMap;

import static org.junit.Assert.*;

public final class PluginTableTest {
    @Test public void sparseTableHasThreeTypesAndSkipsMissingEntries() {
        TreeMap<Integer, int[]> values = new TreeMap<>();
        values.put(0x7f010001, new int[]{28, 0xff00ffff});
        values.put(0x7f010003, new int[]{28, 0xff1e7f5c});
        values.put(0x7f020000, new int[]{5, PluginTable.dp(2.5f)});
        values.put(0x7f040000, new int[]{1, 0x7f040002});
        ByteBuffer b = ByteBuffer.wrap(PluginTable.of("com.example", values)).order(ByteOrder.LITTLE_ENDIAN);
        assertEquals(2, b.getShort(0));
        assertEquals(b.capacity(), b.getInt(4));
        int pos = 12 + b.getInt(16);
        assertEquals(0x200, b.getShort(pos));
        assertEquals(b.capacity() - pos, b.getInt(pos + 4));
        assertEquals(127, b.getInt(pos + 8));
        pos += 288;
        pos += b.getInt(pos + 4);
        pos += b.getInt(pos + 4);
        for (int type : new int[]{1, 2, 4}) {
            assertEquals(0x202, b.getShort(pos));
            pos += b.getInt(pos + 4);
            assertEquals(0x201, b.getShort(pos));
            assertEquals(type, b.get(pos + 8));
            assertEquals(64, b.getInt(pos + 20));
            int start = pos + b.getInt(pos + 16);
            for (int i = 0; i < b.getInt(pos + 12); i++) {
                int[] entry = values.get(0x7f000000 | (type << 16) | i);
                int offset = b.getInt(pos + 84 + 4 * i);
                if (entry == null) {
                    assertEquals(-1, offset);
                } else {
                    assertEquals(entry[0], b.get(start + offset + 11));
                    assertEquals(entry[1], b.getInt(start + offset + 12));
                }
            }
            pos += b.getInt(pos + 4);
        }
        assertEquals(b.capacity(), pos);
        assertEquals(0x14011, PluginTable.dp(2.5f));
    }

    @Test public void noForeignIdsOrFiles() {
        TreeMap<Integer, int[]> values = new TreeMap<>();
        values.put(0x7f010012, new int[]{1, 0x01000002});
        assertThrows(IllegalArgumentException.class, () -> PluginTable.of("test", values));
        values.put(0x7f010012, new int[]{3, 0});
        assertThrows(IllegalArgumentException.class, () -> PluginTable.of("test", values));
        assertThrows(IllegalArgumentException.class, () -> PluginTable.dp(Float.NaN));
    }
}
