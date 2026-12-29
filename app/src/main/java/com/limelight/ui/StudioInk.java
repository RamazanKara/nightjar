/**
 * The colours the controller settings' pictures are drawn with, read from the theme once per change of it.
 */
package com.limelight.ui;

import android.content.Context;
import android.view.View;

import androidx.core.content.ContextCompat;
import androidx.core.graphics.ColorUtils;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

final class StudioInk {
    final boolean highContrast;
    final int ink, muted, moon, onMoon, rim, card, accent;

    StudioInk(View view) {
        Context context = view.getContext();
        highContrast = AppTheme.isHighContrast(context);
        ink = highContrast ? 0xFFFFFFFF
                : MaterialColors.getColor(view, com.google.android.material.R.attr.colorOnSurface, 0xFFF5F7FA);
        muted = highContrast ? 0xFFFFFFFF
                : MaterialColors.getColor(view, com.google.android.material.R.attr.colorOnSurfaceVariant, 0xFFB8C0CC);
        moon = highContrast ? ContextCompat.getColor(context, R.color.nj_hc_color_moon)
                : MaterialColors.getColor(view, androidx.appcompat.R.attr.colorPrimary,
                        ContextCompat.getColor(context, R.color.nj_color_moon));
        onMoon = ControllerStudioCardView.resolvePrimaryButtonInk(
                MaterialColors.getColor(view, com.google.android.material.R.attr.colorOnPrimary, 0xFF111318), moon);
        int surface = MaterialColors.getColor(view, com.google.android.material.R.attr.colorSurfaceContainerHigh, 0xFF171B24);
        rim = highContrast ? ContextCompat.getColor(context, R.color.nj_hc_color_rim)
                : MaterialColors.getColor(view, R.attr.glassGroupRim, faint(ink, 0x24));
        card = highContrast ? 0xFF000000 : faint(surface, 0xEB);
        accent = ControllerStudioCardView.resolveAccentInk(moon, card, ink, highContrast);
    }

    static int faint(int color, int alpha) {
        return ColorUtils.setAlphaComponent(color, alpha);
    }

    /** A line or fill of the ink that recedes, except in high contrast, where nothing does. */
    int soft(int alpha) {
        return highContrast ? ink : faint(ink, alpha);
    }

    /** The fill behind a picture's shape. */
    int well() {
        return highContrast ? 0xFF000000 : faint(ink, 0x14);
    }

    /** What the game gets, as an area; high contrast draws outlines only. */
    int glow(int alpha) {
        return highContrast ? 0 : faint(moon, alpha);
    }
}
