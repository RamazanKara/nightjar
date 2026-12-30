/** In-memory Android resource table for existing, unqualified application resource IDs. */
package com.limelight.ui;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.SortedMap;
import java.util.TreeMap;

/**
 * The caller alone knows resource IDs. Plugins cannot supply IDs, file paths or strings.
 * One default ResTable_config per type, no assets or references outside the app.
 */
public final class PluginTable {
    private static final int PACKAGE_HEADER = 288;
    private static final int CONFIG = 64;
    private static final int TYPE_HEADER = 20 + CONFIG;
    private static final int ENTRY_BYTES = 16;
    private static final int APP = 0x7f;

    private PluginTable() {}

    /** Android complex dimension, 16.7 fixed point with unit DIP. */
    public static int dp(float value) {
        if (!(value >= -65536 && value < 65536) || Math.round(value * 128) > 0x7fffff) {
            throw new IllegalArgumentException("Dimension out of range");
        }
        return (Math.round(value * 128) << 8) | 0x11;
    }

    /** Values are pairs of TypedValue data type and data, e.g. {TYPE_REFERENCE, R.font.plugin_mono}. */
    public static byte[] of(String packageName, SortedMap<Integer, int[]> values) {
        if (packageName.isEmpty() || packageName.length() > 127 || values.isEmpty() || values.size() > 4096) {
            throw new IllegalArgumentException("Invalid package or table size");
        }
        TreeMap<Integer, TreeMap<Integer, int[]>> types = new TreeMap<>();
        for (Map.Entry<Integer, int[]> entry : values.entrySet()) {
            int id = entry.getKey();
            int type = (id >>> 16) & 255;
            int[] pair = entry.getValue();
            if ((id >>> 24) != APP || type == 0 || pair == null || pair.length != 2
                    || !valid(pair[0], pair[1])) {
                throw new IllegalArgumentException("Invalid resource entry");
            }
            types.computeIfAbsent(type, ignored -> new TreeMap<>()).put(id & 0xffff, pair);
        }
        List<String> names = new ArrayList<>();
        for (int type = 1; type <= types.lastKey(); type++) names.add("t" + type);
        byte[] empty = pool(Collections.emptyList());
        byte[] typeNames = pool(names);
        byte[] keys = pool(Collections.singletonList("v"));
        int pkgSize = PACKAGE_HEADER + typeNames.length + keys.length;
        for (TreeMap<Integer, int[]> entries : types.values()) {
            pkgSize += 16 + TYPE_HEADER + 8 * (entries.lastKey() + 1) + ENTRY_BYTES * entries.size();
        }
        if (pkgSize > 4 * 1024 * 1024) throw new IllegalArgumentException("Table too sparse");
        int total = 12 + empty.length + pkgSize;
        ByteBuffer b = ByteBuffer.allocate(total).order(ByteOrder.LITTLE_ENDIAN);
        header(b, 2, 12, total).putInt(1).put(empty);
        header(b, 0x0200, PACKAGE_HEADER, pkgSize).putInt(APP);
        for (int i = 0; i < 128; i++) b.putChar(i < packageName.length() ? packageName.charAt(i) : 0);
        b.putInt(PACKAGE_HEADER).putInt(0).putInt(PACKAGE_HEADER + typeNames.length)
                .putInt(0).putInt(0).put(typeNames).put(keys);
        types.forEach((type, entries) -> writeType(b, type, entries));
        return b.array();
    }

    private static boolean valid(int type, int data) {
        // TYPE_REFERENCE, TYPE_FLOAT, TYPE_DIMENSION, TYPE_INT_DEC and color ints.
        return (type == 1 && (data >>> 24) == APP && ((data >>> 16) & 255) != 0)
                || type == 4 || type == 5 || type == 16 || (type >= 28 && type <= 31);
    }

    private static void writeType(ByteBuffer b, int type, TreeMap<Integer, int[]> entries) {
        int count = entries.lastKey() + 1;
        header(b, 0x0202, 16, 16 + count * 4).putInt(type).putInt(count);
        b.position(b.position() + count * 4); // no configuration flags
        int start = TYPE_HEADER + count * 4;
        header(b, 0x0201, TYPE_HEADER, start + ENTRY_BYTES * entries.size())
                .putInt(type).putInt(count).putInt(start).putInt(CONFIG);
        b.position(b.position() + CONFIG - 4);
        int offsets = b.position();
        for (int i = 0; i < count; i++) b.putInt(-1);
        int index = 0;
        for (Map.Entry<Integer, int[]> entry : entries.entrySet()) {
            b.putInt(offsets + 4 * entry.getKey(), ENTRY_BYTES * index++);
            int[] value = entry.getValue();
            b.putShort((short) 8).putShort((short) 2).putInt(0); // public entry, key 0
            b.putShort((short) 8).put((byte) 0).put((byte) value[0]).putInt(value[1]);
        }
    }

    private static ByteBuffer header(ByteBuffer b, int type, int header, int size) {
        return b.putShort((short) type).putShort((short) header).putInt(size);
    }

    /** Only internal short ASCII names. Resource resolution is by numeric ID. */
    private static byte[] pool(List<String> strings) {
        int start = 28 + strings.size() * 4;
        int size = start;
        for (String s : strings) size += 3 + s.length();
        size = (size + 3) & ~3;
        ByteBuffer b = ByteBuffer.allocate(size).order(ByteOrder.LITTLE_ENDIAN);
        header(b, 1, 28, size).putInt(strings.size()).putInt(0).putInt(256).putInt(start).putInt(0);
        b.position(start);
        int offset = 28;
        for (String s : strings) {
            b.putInt(offset, b.position() - start);
            offset += 4;
            b.put((byte) s.length()).put((byte) s.length()).put(s.getBytes(StandardCharsets.US_ASCII))
                    .put((byte) 0);
        }
        return b.array();
    }
}
