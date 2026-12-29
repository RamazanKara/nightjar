package com.limelight.ui;

import android.text.TextPaint;
import android.widget.TextView;

import java.util.regex.Pattern;

/**
 * Where a word too wide for its line ends it. Android breaks such a word at any letter, which left "Living" over "-room PC" as the name
 * of a PC. One with a hyphen breaks behind that instead; read aloud it stays one word.
 */
final class HyphenBreaks {
    /** The sign without a width after which a line may end. */
    static final String BREAK = "\u200B";
    /** A hyphen inside a word. */
    private static final Pattern HYPHEN = Pattern.compile("(?<=\\p{L})-(?=\\p{L})");

    private HyphenBreaks() { }

    /** Fits what {@code view} says into lines this wide at this size, or gives it back its plain words once they fit. */
    static void fit(TextView view, float textSize, int width) {
        String plain = view.getText().toString().replace(BREAK, "");
        TextPaint paint = new TextPaint(view.getPaint());
        paint.setTextSize(textSize);
        boolean fits = true;
        for (String word : plain.split("\\s+")) fits &= paint.measureText(word) <= width;
        String shown = fits ? plain : HYPHEN.matcher(plain).replaceAll("-" + BREAK);
        if (shown.contentEquals(view.getText())) return;
        view.setText(shown);
        view.setContentDescription(fits ? null : plain);
    }
}
