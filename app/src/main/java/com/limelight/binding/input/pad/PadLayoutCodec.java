package com.limelight.binding.input.pad;

import java.util.Locale;

/**
 * Forward- and backward-compatible text serialization and parsing for {@link PadLayout} (v1 format,
 * plus reading the short-lived v2 prefix).
 */
final class PadLayoutCodec {
    /**
     * Layouts are written as v1, which an older build still reads: it skips the controls, glyphs and pointer mode it
     * does not know instead of dropping the whole layout, so a downgrade keeps every control it has. The short-lived
     * v2 prefix this version used is still read.
     */
    private static final String VERSION = "v1";
    private static final String VERSION_V2 = "v2";
    /**
     * Written with a pointer touchpad that shows at its default place, which moved below the microphone and menu
     * buttons: a layout without it was saved when that place was the middle of the surface, and keeps it there.
     */
    private static final String POINTER_PAD_BELOW = "pad=below";
    /**
     * Written when the face cluster's buttons stand in the Nintendo arrangement ({@link PadLayout#facesSwapped}).
     * A token with no comma: older builds skip it as an entry with too few fields and show the standard arrangement.
     */
    private static final String FACES_SWAPPED = "faces=swapped";

    private PadLayoutCodec() {
    }

    /**
     * "v1|glyph=playstation|mode=camera|pad=below|ID,cx,cy,scale,opacity,hidden[,widthScale,heightScale]|..." for
     * edits; "v1" alone for none. A control whose width and height scales differ adds them after the six fields every version
     * reads, and writes the larger as its one scale, which an older build shows (up to its own limit of 2).
     */
    static String serialize(PadLayout layout) {
        StringBuilder out = new StringBuilder(VERSION);
        if (layout.glyph() != PadLayout.Glyph.XBOX) {
            out.append("|glyph=").append(layout.glyph().name().toLowerCase(Locale.ROOT));
        }
        if (layout.pointerMode() != PadLayout.PointerMode.MOUSE) {
            out.append("|mode=").append(layout.pointerMode().name().toLowerCase(Locale.ROOT));
        }
        if (layout.facesSwapped()) out.append('|').append(FACES_SWAPPED);
        PadLayout.Spec pad = layout.spec(PadLayout.Control.POINTER_PAD);
        if (!pad.hidden && !pad.placed()) out.append('|').append(POINTER_PAD_BELOW);
        for (PadLayout.Control control : PadLayout.Control.values()) {
            PadLayout.Spec spec = layout.spec(control);
            if (spec.isDefault()) continue;
            out.append('|').append(control.name()).append(',')
                    .append(spec.placed() ? String.format(Locale.ROOT, "%.4f", spec.cx) : "-").append(',')
                    .append(spec.placed() ? String.format(Locale.ROOT, "%.4f", spec.cy) : "-").append(',')
                    .append(String.format(Locale.ROOT, "%.3f", spec.scale())).append(',')
                    .append(spec.opacity).append(',')
                    .append(spec.hidden ? '1' : '0');
            // The touch area is the ninth field, per-control haptics the tenth, and drag-aim the eleventh.
            boolean reach = spec.reach != PadLayout.MIN_REACH;
            boolean hasHaptic = spec.haptic != null && !spec.haptic.isDefault();
            boolean hasDragAim = control.supportsDragAim() && spec.dragAim;
            if (spec.widthScale != spec.heightScale || reach || hasHaptic || hasDragAim) {
                out.append(',').append(String.format(Locale.ROOT, "%.3f", spec.widthScale))
                        .append(',').append(String.format(Locale.ROOT, "%.3f", spec.heightScale));
            }
            if (reach || hasHaptic || hasDragAim) out.append(',').append(String.format(Locale.ROOT, "%.2f", spec.reach));
            if (hasHaptic || hasDragAim) out.append(',').append(spec.haptic == null ? "" : spec.haptic.format());
            if (hasDragAim) out.append(",1");
        }
        // A separate token lets older readers keep every zone, including its gyro settings.
        if (!layout.legacyMouseAim && layout.usesMouseAim()) out.append("|aim=relative");
        PadCustomButtonCodec.appendTokens(layout, out);
        return out.toString();
    }

    /**
     * Reads {@link #serialize} output; "v2", the prefix a short-lived build wrote, loads too. The glyphs, the
     * pointer touchpad and its mode are optional: a layout saved before them loads as an Xbox layout with a mouse
     * touchpad. Unknown controls, unknown settings and broken entries are skipped and the rest kept, so a layout from
     * a newer version still loads what this one knows; an entry's ninth field is its touch area (an unreadable one
     * keeps the box) and fields past it are ignored, as an older build ignores the ninth. Null or another version
     * gives the default layout.
     */
    static PadLayout parse(String text) {
        PadLayout layout = new PadLayout();
        if (text == null) return layout;
        String[] parts = text.split("\\|");
        if (parts.length == 0 || (!VERSION.equals(parts[0]) && !VERSION_V2.equals(parts[0]))) return layout;
        boolean validCustom = true;
        boolean padBelow = false;
        boolean relativeAim = false;
        for (int i = 1; i < parts.length; i++) {
            String part = parts[i];
            if (part.equals("aim=relative")) {
                relativeAim = true;
                continue;
            }
            if (part.equals(POINTER_PAD_BELOW)) {
                padBelow = true;
                continue;
            }
            if (part.startsWith("glyph=")) {
                try {
                    layout.setGlyph(PadLayout.Glyph.valueOf(part.substring("glyph=".length()).toUpperCase(Locale.ROOT)));
                } catch (IllegalArgumentException ignored) {
                    // A glyph from a newer build: Xbox, what this one shows.
                }
                continue;
            }
            if (part.equals(FACES_SWAPPED)) {
                layout.setFacesSwapped(true);
                continue;
            }
            if (part.startsWith("mode=")) {
                layout.setPointerMode("camera".equalsIgnoreCase(part.substring("mode=".length())) ?
                        PadLayout.PointerMode.CAMERA : PadLayout.PointerMode.MOUSE);
                continue;
            }
            if (PadCustomButtonCodec.isCustom(part)) {
                validCustom &= PadCustomButtonCodec.parseToken(part, layout);
                continue;
            }
            String[] fields = part.split(",", -1);
            if (fields.length < 6) continue;
            PadLayout.Control control = PadLayout.Control.named(fields[0]);
            if (control == null) continue;
            try {
                PadLayout.Spec spec = new PadLayout.Spec();
                if (!"-".equals(fields[1]) && !"-".equals(fields[2])) {
                    spec.cx = PadLayout.clamp(Float.parseFloat(fields[1]), 0, 1);
                    spec.cy = PadLayout.clamp(Float.parseFloat(fields[2]), 0, 1);
                    if (Float.isNaN(spec.cx) || Float.isNaN(spec.cy)) {
                        spec.cx = Float.NaN;
                        spec.cy = Float.NaN;
                    }
                }
                spec.widthScale = spec.heightScale = PadLayout.clampScale(Float.parseFloat(fields[3]));
                spec.opacity = Math.max(PadLayout.MIN_OPACITY, Math.min(PadLayout.MAX_OPACITY, Integer.parseInt(fields[4])));
                spec.hidden = "1".equals(fields[5]);
                // A width and a height of their own, after the six fields; without both, the one scale serves both.
                if (fields.length >= 8) {
                    float w = parseScale(fields[6]), h = parseScale(fields[7]);
                    if (!Float.isNaN(w) && !Float.isNaN(h)) {
                        spec.widthScale = w;
                        spec.heightScale = h;
                    }
                }
                // The touch area (#172), after them; a build before it ignores the field and keeps the box.
                if (fields.length >= 9) spec.reach = parseReach(fields[8]);
                // Per-control haptic style (#294), tenth field; older builds ignore it and inherit global haptics.
                if (fields.length >= 10) spec.haptic = PadHapticStyle.parse(fields[9]);
                // Per-control aim-while-holding (#294), eleventh field; older builds ignore it.
                if (fields.length >= 11) spec.dragAim = control.supportsDragAim() && "1".equals(fields[10]);
                layout.spec(control).copyFrom(spec);
            } catch (NumberFormatException ignored) {
                // Skip this entry and keep the rest.
            }
        }
        PadLayout.Spec pad = layout.spec(PadLayout.Control.POINTER_PAD);
        layout.legacyMouseAim = !relativeAim && layout.usesMouseAim();
        layout.resolveGroups();
        if (!validCustom || PadGyroConfig.owner(layout) == null) PadGyroConfig.select(layout, null, null);
        if (!padBelow && !pad.hidden && !pad.placed()) {
            // Added before its default place moved and never dragged: it stays in the middle, where it was.
            pad.cx = .5f;
            pad.cy = .5f;
        }
        return layout;
    }

    /** A saved width or height scale, clamped; NaN when the field is not a number. */
    private static float parseReach(String field) {
        try {
            return PadLayout.clampReach(Float.parseFloat(field));
        } catch (NumberFormatException e) {
            return PadLayout.MIN_REACH;
        }
    }

    enum WireMatch { SAME, DIFFERENT, MAYBE }

    static WireMatch compareFloat(float a, float b, float eps, WireMatch current) {
        if (Float.floatToIntBits(a) == Float.floatToIntBits(b) || (Float.isNaN(a) && Float.isNaN(b))) {
            return current;
        }
        if (Float.isNaN(a) || Float.isNaN(b) || Math.abs(a - b) > eps) {
            return WireMatch.DIFFERENT;
        }
        return WireMatch.MAYBE;
    }

    /**
     * Zero-allocation equivalence check against {@link #serialize(PadLayout)} used by
     * {@link PadEditor#canUndo()} so slider/pinch/drag ticks do not allocate strings on every poll.
     */
    static WireMatch compareWire(PadLayout a, PadLayout b) {
        if (a == b) return WireMatch.SAME;
        if (a == null || b == null) return WireMatch.DIFFERENT;
        if (a.legacyMouseAim != b.legacyMouseAim && (a.usesMouseAim() || b.usesMouseAim())) {
            return WireMatch.DIFFERENT;
        }
        if (a.glyph() != b.glyph()
                || a.pointerMode() != b.pointerMode()
                || a.facesSwapped() != b.facesSwapped()) {
            return WireMatch.DIFFERENT;
        }
        PadLayout.Spec aPad = a.spec(PadLayout.Control.POINTER_PAD);
        PadLayout.Spec bPad = b.spec(PadLayout.Control.POINTER_PAD);
        if ((!aPad.hidden && !aPad.placed()) != (!bPad.hidden && !bPad.placed())) {
            return WireMatch.DIFFERENT;
        }
        WireMatch match = WireMatch.SAME;
        for (PadLayout.Control control : PadLayout.Control.values()) {
            PadLayout.Spec as = a.spec(control);
            PadLayout.Spec bs = b.spec(control);
            boolean aDef = as.isDefault();
            if (aDef != bs.isDefault()) {
                return WireMatch.DIFFERENT;
            }
            if (aDef) continue;
            boolean aPlaced = as.placed();
            boolean bPlaced = bs.placed();
            if (aPlaced != bPlaced || as.opacity != bs.opacity || as.hidden != bs.hidden) {
                return WireMatch.DIFFERENT;
            }
            boolean aReach = as.reach != PadLayout.MIN_REACH;
            boolean bReach = bs.reach != PadLayout.MIN_REACH;
            if (aReach != bReach) {
                return WireMatch.DIFFERENT;
            }
            boolean aHaptic = as.haptic != null && !as.haptic.isDefault();
            boolean bHaptic = bs.haptic != null && !bs.haptic.isDefault();
            if (aHaptic != bHaptic || (aHaptic && !as.haptic.equals(bs.haptic))) {
                return WireMatch.DIFFERENT;
            }
            boolean aDragAim = control.supportsDragAim() && as.dragAim;
            boolean bDragAim = control.supportsDragAim() && bs.dragAim;
            if (aDragAim != bDragAim) {
                return WireMatch.DIFFERENT;
            }
            boolean aSplit = as.widthScale != as.heightScale || aReach || aHaptic || aDragAim;
            boolean bSplit = bs.widthScale != bs.heightScale || bReach || bHaptic || bDragAim;
            if (aSplit != bSplit) {
                return WireMatch.DIFFERENT;
            }
            if (aPlaced) {
                match = compareFloat(as.cx, bs.cx, 0.0002f, match);
                if (match == WireMatch.DIFFERENT) return match;
                match = compareFloat(as.cy, bs.cy, 0.0002f, match);
                if (match == WireMatch.DIFFERENT) return match;
            }
            match = compareFloat(as.scale(), bs.scale(), 0.002f, match);
            if (match == WireMatch.DIFFERENT) return match;
            if (aSplit) {
                match = compareFloat(as.widthScale, bs.widthScale, 0.002f, match);
                if (match == WireMatch.DIFFERENT) return match;
                match = compareFloat(as.heightScale, bs.heightScale, 0.002f, match);
                if (match == WireMatch.DIFFERENT) return match;
            }
            if (aReach) {
                match = compareFloat(as.reach, bs.reach, 0.02f, match);
                if (match == WireMatch.DIFFERENT) return match;
            }
        }
        return PadCustomButtonCodec.compareTokens(a, b, match);
    }

    private static float parseScale(String field) {
        try {
            float scale = Float.parseFloat(field);
            return Float.isNaN(scale) ? Float.NaN : PadLayout.clampScale(scale);
        } catch (NumberFormatException e) {
            return Float.NaN;
        }
    }
}
