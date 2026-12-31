/** A name that is too long for its lines ends at a word. */
package com.limelight.ui;

import android.text.StaticLayout;
import android.text.TextPaint;
import android.widget.TextView;

import java.text.BreakIterator;
import java.util.Locale;
import java.util.function.DoubleUnaryOperator;

public final class NameFit {
    /** Letters this much narrower still look like the others. */
    private static final double NARROWEST = 0.9;
    private static final String HYPHENS = "-\u2010\u2013";

    private NameFit() { }

    /**
     * {@code name} as it fits {@code lines} lines of {@code width} pixels: whole, or up to a word with an ellipsis. A name of one long
     * word, or in a script without spaces, comes back whole and the view cuts it.
     */
    public static CharSequence of(CharSequence name, TextPaint paint, int width, int lines) {
        if (name == null || width <= 0 || paint.measureText(name, 0, name.length()) <= width) return name;
        StaticLayout all = lay(name, paint, width);
        if (all.getLineCount() <= lines) return name;
        int end = all.getLineEnd(lines - 1);
        while (end > 0) {
            end = wordEnd(name, end);
            if (end <= 0) return name;
            CharSequence cut = name.subSequence(0, end) + "…";
            if (lay(cut, paint, width).getLineCount() <= lines) return cut;
            end--;
        }
        return name;
    }

    /**
     * Whether each word of {@code name} fits into {@code width} pixels of {@code line}, with letters up to a tenth narrower for one that
     * misses by a hair.
     */
    public static boolean words(TextView line, String name, int width) {
        Locale language = line.getResources().getConfiguration().getLocales().get(0);
        return width <= 0 || narrow(scale -> {
            line.setTextScaleX((float) scale);
            return line.getPaint().measureText(name) <= width ? 1 : width / longest(name, line.getPaint(), language);
        });
    }

    /**
     * Whether letters up to a tenth narrower make everything fit. {@code share} sets the letters to a scale and gives how much room they
     * have then, 1 and more is enough. Asked again each time: a font may keep its letters on whole pixels and shrink less than told.
     */
    public static boolean narrow(DoubleUnaryOperator share) {
        double fits = share.applyAsDouble(1);
        if (fits >= 1) return true;
        for (int scale = (int) (fits * 100); scale >= NARROWEST * 100; scale--) if (share.applyAsDouble(scale / 100.0) >= 1) return true;
        share.applyAsDouble(1);
        return false;
    }

    /** The width of the longest piece of {@code text} that a line does not break. Without hyphenation, Android keeps "Role-playing" whole. */
    public static float longest(String text, TextPaint paint, Locale language) {
        BreakIterator lines = BreakIterator.getLineInstance(language);
        lines.setText(text);
        float most = 0;
        for (int from = lines.first(), to = lines.next(); to != BreakIterator.DONE; to = lines.next()) {
            if (to < text.length() && HYPHENS.indexOf(text.charAt(to - 1)) >= 0) continue;
            most = Math.max(most, paint.measureText(text.substring(from, to).trim()));
            from = to;
        }
        return most;
    }

    /** Has a short line that misses {@code width} by a hair stand whole with letters up to a tenth narrower, instead of losing its end. */
    public static void squeeze(TextView line, int width) {
        float room = Math.max(1, width - line.getCompoundPaddingLeft() - line.getCompoundPaddingRight());
        narrow(scale -> {
            line.setTextScaleX((float) scale);
            return room / Math.max(1, line.getPaint().measureText(line.getText(), 0, line.length()));
        });
    }

    private static StaticLayout lay(CharSequence text, TextPaint paint, int width) {
        return StaticLayout.Builder.obtain(text, 0, text.length(), paint, width).build();
    }

    /** Where the last whole word at or before {@code end} ends, without the marks after it; 0 without one. */
    static int wordEnd(CharSequence name, int end) {
        int at = Math.min(end, name.length());
        // Inside a word: back to the space before it.
        if (at < name.length() && !Character.isWhitespace(name.charAt(at))) {
            while (at > 0 && !Character.isWhitespace(name.charAt(at - 1))) at--;
        }
        while (at > 0 && !Character.isLetterOrDigit(Character.codePointBefore(name, at)) && ")]!?+".indexOf(name.charAt(at - 1)) < 0) at--;
        return at;
    }
}
