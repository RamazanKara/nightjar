/** The stats' own font files: Figtree as it is, but with figures of one width without a font feature (StatsPanel.face). */
package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.io.File;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.TreeSet;

public class HudFontTest {
    @Test
    public void figuresHaveOneWidthAndEverythingElseIsFigtree() throws IOException {
        for (String weight : new String[] {"400", "600", "700"}) {
            Map<Integer, Integer> hud = widths("figtree_hud_" + weight), figtree = widths("figtree_" + weight);
            assertEquals(weight + ": the same characters", figtree.keySet(), hud.keySet());
            assertTrue(weight + ": Figtree's own figures differ in width", !figtree.get((int) '0').equals(figtree.get((int) '1')));
            for (Map.Entry<Integer, Integer> character : figtree.entrySet()) {
                int code = character.getKey();
                boolean figure = code >= '0' && code <= '9';
                assertEquals(weight + ": width of " + new String(Character.toChars(code)),
                        figure ? hud.get((int) '0') : character.getValue(), hud.get(code));
            }
            assertEquals(weight + ": kerning and marks", features("figtree_" + weight, "GPOS"), features("figtree_hud_" + weight, "GPOS"));
            Set<String> swaps = features("figtree_hud_" + weight, "GSUB");
            assertTrue(weight + ": nothing swaps the figures again " + swaps, !swaps.contains("tnum") && !swaps.contains("pnum"));
        }
    }

    private static ByteBuffer read(String font) throws IOException {
        return ByteBuffer.wrap(Files.readAllBytes(new File("src/main/res/font", font + ".ttf").toPath()));
    }

    /** The features a GPOS or GSUB table offers. */
    private static Set<String> features(String font, String table) throws IOException {
        ByteBuffer file = read(font);
        int list = table(file, table);
        list += file.getShort(list + 6) & 0xFFFF;
        Set<String> tags = new TreeSet<>();
        for (int i = 0; i < file.getShort(list); i++) {
            byte[] tag = new byte[4];
            for (int j = 0; j < 4; j++) tag[j] = file.get(list + 2 + 6 * i + j);
            tags.add(new String(tag, StandardCharsets.US_ASCII));
        }
        return tags;
    }

    /** Each character's width, from the file's cmap (format 4) and hmtx tables. */
    private static Map<Integer, Integer> widths(String font) throws IOException {
        ByteBuffer file = read(font);
        int cmap = table(file, "cmap"), hmtx = table(file, "hmtx");
        int wide = file.getShort(table(file, "hhea") + 34) & 0xFFFF;
        int map = 0;
        for (int i = 0; i < file.getShort(cmap + 2); i++) {
            int at = cmap + file.getInt(cmap + 4 + 8 * i + 4);
            if (file.getShort(at) == 4) map = at;
        }
        assertTrue(font + " has a format 4 map", map != 0);
        int segments = (file.getShort(map + 6) & 0xFFFF) / 2, ends = map + 14, starts = ends + 2 * segments + 2;
        Map<Integer, Integer> widths = new TreeMap<>();
        for (int i = 0; i < segments; i++) {
            int first = file.getShort(starts + 2 * i) & 0xFFFF, last = file.getShort(ends + 2 * i) & 0xFFFF;
            int delta = file.getShort(starts + 2 * segments + 2 * i), offsetAt = starts + 4 * segments + 2 * i;
            int offset = file.getShort(offsetAt) & 0xFFFF;
            for (int code = first; code <= last && code != 0xFFFF; code++) {
                int glyph = offset == 0 ? code : file.getShort(offsetAt + offset + 2 * (code - first)) & 0xFFFF;
                if (offset == 0 || glyph != 0) glyph = glyph + delta & 0xFFFF;
                if (glyph != 0) widths.put(code, file.getShort(hmtx + 4 * Math.min(glyph, wide - 1)) & 0xFFFF);
            }
        }
        return widths;
    }

    private static int table(ByteBuffer file, String tag) {
        for (int i = 0; i < file.getShort(4); i++) {
            int at = 12 + 16 * i;
            if (file.getInt(at) == ByteBuffer.wrap(tag.getBytes(StandardCharsets.US_ASCII)).getInt()) return file.getInt(at + 8);
        }
        throw new AssertionError("no table " + tag);
    }
}
