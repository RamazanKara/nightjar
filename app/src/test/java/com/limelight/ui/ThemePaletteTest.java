package com.limelight.ui;

import android.app.Application;
import android.content.Context;
import android.util.TypedValue;

import androidx.appcompat.view.ContextThemeWrapper;
import androidx.core.graphics.ColorUtils;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.w3c.dom.Document;
import org.w3c.dom.Element;
import org.w3c.dom.NodeList;

import java.io.File;
import java.util.Map;
import java.util.TreeMap;

import javax.xml.parsers.DocumentBuilderFactory;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
@Config(sdk = 30, application = Application.class)
public class ThemePaletteTest {
    private static final double TEXT = 4.5;
    private static final double NON_TEXT = 3.0;

    private static int color(Context context, int attr) {
        TypedValue value = new TypedValue();
        assertTrue(context.getTheme().resolveAttribute(attr, value, true));
        return value.data;
    }

    private static Context themed(int theme) {
        return new ContextThemeWrapper(RuntimeEnvironment.getApplication(), theme);
    }

    private static void assertReadable(Context theme) {
        int primary = color(theme, androidx.appcompat.R.attr.colorPrimary);
        int surface = color(theme, com.google.android.material.R.attr.colorSurface);
        int onSurface = color(theme, com.google.android.material.R.attr.colorOnSurface);
        int container = color(theme, com.google.android.material.R.attr.colorSurfaceContainerHigh);
        assertTrue("text on amber", ColorUtils.calculateContrast(
                color(theme, com.google.android.material.R.attr.colorOnPrimary), primary) >= TEXT);
        assertTrue("amber text and icons on the surface", ColorUtils.calculateContrast(primary, surface) >= TEXT);
        assertTrue("amber text in dialogs", ColorUtils.calculateContrast(primary, container) >= TEXT);
        assertTrue("body text", ColorUtils.calculateContrast(onSurface, surface) >= TEXT);
        assertTrue("secondary text", ColorUtils.calculateContrast(
                color(theme, com.google.android.material.R.attr.colorOnSurfaceVariant), container) >= TEXT);
        assertTrue("outlines", ColorUtils.calculateContrast(
                color(theme, com.google.android.material.R.attr.colorOutline), surface) >= NON_TEXT);
        assertTrue("tonal buttons", ColorUtils.calculateContrast(
                color(theme, com.google.android.material.R.attr.colorOnSecondaryContainer),
                color(theme, com.google.android.material.R.attr.colorSecondaryContainer)) >= TEXT);
        assertTrue("errors", ColorUtils.calculateContrast(
                color(theme, androidx.appcompat.R.attr.colorError), surface) >= TEXT);
        // Real preference rows and state selectors must use this context's palette too.
        android.view.View row = android.view.LayoutInflater.from(theme).inflate(R.layout.settings_preference, null);
        assertEquals(onSurface, ((android.widget.TextView) row.findViewById(android.R.id.title)).getCurrentTextColor());
        assertEquals(color(theme, com.google.android.material.R.attr.colorOnSurfaceVariant),
                ((android.widget.TextView) row.findViewById(android.R.id.summary)).getCurrentTextColor());
        assertEquals(color(theme, R.attr.glassRing), androidx.appcompat.content.res.AppCompatResources.getColorStateList(theme, R.color.card_stroke)
                .getColorForState(new int[] {android.R.attr.state_focused}, 0));
        assertEquals(color(theme, com.google.android.material.R.attr.colorOnPrimaryContainer),
                androidx.appcompat.content.res.AppCompatResources.getColorStateList(theme, R.color.chip_text)
                        .getColorForState(new int[] {android.R.attr.state_checked}, 0));
        android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(64, 64, android.graphics.Bitmap.Config.ARGB_8888);
        android.graphics.drawable.Drawable icon = androidx.appcompat.content.res.AppCompatResources.getDrawable(theme, R.drawable.ic_gamepad);
        icon.setBounds(0, 0, 64, 64);
        icon.draw(new android.graphics.Canvas(bitmap));
        double iconContrast = 0;
        for (int y = 0; y < 64; y++) for (int x = 0; x < 64; x++) {
            int pixel = bitmap.getPixel(x, y);
            if (android.graphics.Color.alpha(pixel) == 255) {
                iconContrast = Math.max(iconContrast, ColorUtils.calculateContrast(pixel, surface));
            }
        }
        assertTrue("untinted icons", iconContrast >= NON_TEXT);
    }

    @Test
    @Config(qualifiers = "night")
    public void nightThemeIsRubyOnObsidianAndReadable() {
        Context app = themed(R.style.AppTheme);
        assertEquals(0xFF090A0D, color(app, com.google.android.material.R.attr.colorSurface));
        assertEquals(0xFFFF7596, color(app, androidx.appcompat.R.attr.colorPrimary));
        assertEquals(0xFFF5F7FA, color(app, R.attr.glassRing));
        assertContrast("ruby CTA white ink", res(app, R.color.nj_color_on_moon), res(app, R.color.nj_color_moon), TEXT);
        assertContrast("outlined soft danger", res(app, R.color.nj_color_danger_text), res(app, R.color.nj_color_danger_soft_fill), TEXT);
        assertReadable(app);
    }

    @Test
    @Config(qualifiers = "notnight")
    public void dayThemeUsesDeepRubyThatStaysReadable() {
        Context app = themed(R.style.AppTheme);
        assertEquals(0xFFC81942, color(app, androidx.appcompat.R.attr.colorPrimary));
        assertEquals(0xFF111318, color(app, R.attr.glassRing));
        assertReadable(app);
    }

    @Test
    @Config(qualifiers = "notnight")
    public void streamThemeStaysDarkWhenTheSystemThemeIsLight() {
        Context stream = themed(R.style.StreamTheme);
        Context app = themed(R.style.AppTheme);
        assertEquals(0xFF090A0D, color(stream, com.google.android.material.R.attr.colorSurface));
        assertEquals(0xFFFF7596, color(stream, androidx.appcompat.R.attr.colorPrimary));
        assertNotEquals(color(app, com.google.android.material.R.attr.colorSurface),
                color(stream, com.google.android.material.R.attr.colorSurface));
        TypedValue light = new TypedValue();
        assertTrue(stream.getTheme().resolveAttribute(androidx.appcompat.R.attr.isLightTheme, light, true));
        assertEquals("sheets and dialogs over a game must be dark", 0, light.data);
        assertReadable(stream);
    }

    @Test
    @Config(qualifiers = "notnight")
    public void oledThemeMakesEverySurfaceBlackWithReadableNightColours() {
        Context oled = themed(R.style.OledBlackTheme);
        for (int attr : new int[] {android.R.attr.windowBackground, android.R.attr.colorBackground,
                com.google.android.material.R.attr.colorSurface,
                com.google.android.material.R.attr.colorSurfaceDim,
                com.google.android.material.R.attr.colorSurfaceBright,
                com.google.android.material.R.attr.colorSurfaceContainerLowest,
                com.google.android.material.R.attr.colorSurfaceContainerLow,
                com.google.android.material.R.attr.colorSurfaceContainer,
                com.google.android.material.R.attr.colorSurfaceContainerHigh,
                com.google.android.material.R.attr.colorSurfaceContainerHighest,
                com.google.android.material.R.attr.colorSurfaceVariant,
                com.google.android.material.R.attr.colorSurfaceInverse}) {
            assertEquals("surface " + attr, 0xff000000, color(oled, attr));
        }
        android.content.res.ColorStateList card = androidx.appcompat.content.res.AppCompatResources
                .getColorStateList(oled, R.color.card_surface);
        assertEquals(0xff000000, card.getDefaultColor());
        assertEquals(0xff000000, card.getColorForState(new int[] {android.R.attr.state_hovered}, 0));
        assertEquals(0xff000000, card.getColorForState(new int[] {android.R.attr.state_activated}, 0));
        assertTrue(ColorUtils.calculateContrast(color(oled, com.google.android.material.R.attr.colorOnSurfaceInverse),
                color(oled, com.google.android.material.R.attr.colorSurfaceInverse)) >= TEXT);
        assertReadable(oled);
    }

    private static int res(Context context, int id) {
        return androidx.core.content.ContextCompat.getColor(context, id);
    }

    private static void assertContrast(String pair, int foreground, int background, double floor) {
        double ratio = ColorUtils.calculateContrast(foreground, background);
        assertTrue(pair + " is " + ratio + ":1, needs " + floor, ratio >= floor);
    }

    // The shared token pairs (design-tokens-nightjar.md, colour roles), measured against the theme's worst
    // surface, surface_container_highest: text at 4.5:1, rings and borders at 3:1.
    private static void assertTokenPairs(Context theme) {
        int worst = color(theme, com.google.android.material.R.attr.colorSurfaceContainerHighest);
        int primary = color(theme, androidx.appcompat.R.attr.colorPrimary);
        assertContrast("ink", color(theme, com.google.android.material.R.attr.colorOnSurface), worst, TEXT);
        assertContrast("ink-2", color(theme, com.google.android.material.R.attr.colorOnSurfaceVariant), worst, TEXT);
        assertContrast("accent text", primary, worst, TEXT);
        assertContrast("accent ink", color(theme, com.google.android.material.R.attr.colorOnPrimary), primary, TEXT);
        assertContrast("danger", color(theme, androidx.appcompat.R.attr.colorError), worst, TEXT);
        assertContrast("danger-soft", color(theme, com.google.android.material.R.attr.colorOnErrorContainer),
                color(theme, com.google.android.material.R.attr.colorErrorContainer), TEXT);
        assertContrast("info", color(theme, com.google.android.material.R.attr.colorTertiary), worst, TEXT);
        assertContrast("ok", res(theme, R.color.status_ok), worst, TEXT);
        assertContrast("ok-soft", res(theme, R.color.on_status_ok_container), res(theme, R.color.status_ok_container), TEXT);
        assertContrast("warn", res(theme, R.color.status_warn), worst, TEXT);
        assertContrast("warn-soft", res(theme, R.color.on_status_warn_container),
                res(theme, R.color.status_warn_container), TEXT);
        assertContrast("focus ring", color(theme, R.attr.glassRing), worst, NON_TEXT);
        assertContrast("line-strong", color(theme, com.google.android.material.R.attr.colorOutline), worst, NON_TEXT);
        // Text over art or video sits on the scrim; check it over a white frame, the worst case.
        int scrimOnWhite = ColorUtils.compositeColors(res(theme, R.color.tv_chip_scrim), 0xffffffff);
        assertContrast("media ink", 0xffffffff, scrimOnWhite, TEXT);
        assertContrast("media ok", res(theme, R.color.tv_status_live), scrimOnWhite, TEXT);
        assertContrast("media warn", res(theme, R.color.night_status_warn), scrimOnWhite, TEXT);
        assertContrast("media danger", res(theme, R.color.night_error), scrimOnWhite, TEXT);
        // Live dots sit on dark scrims in both themes, so they keep the night ok tone.
        assertEquals(res(theme, R.color.night_status_ok), res(theme, R.color.status_live));
        assertEquals(res(theme, R.color.night_status_ok), res(theme, R.color.tv_status_live));
    }

    @Test
    @Config(qualifiers = "night")
    public void nightTokenPairsMeetTheirContrastFloors() {
        Context app = themed(R.style.AppTheme);
        assertEquals(0xFF5FD38D, res(app, R.color.status_ok));
        assertEquals(0xFFF5D06B, res(app, R.color.status_warn));
        assertTokenPairs(app);
    }

    @Test
    @Config(qualifiers = "notnight")
    public void dayTokenPairsMeetTheirContrastFloors() {
        Context app = themed(R.style.AppTheme);
        assertEquals(0xFF1D6B39, res(app, R.color.status_ok));
        assertEquals(0xFF7A5200, res(app, R.color.status_warn));
        assertTokenPairs(app);
    }

    @Test
    public void everyTextRoleKeepsZeroLetterSpacing() {
        Context app = themed(R.style.AppTheme);
        int[] roles = {R.style.TextAppearance_Nightjar_ScreenTitle, R.style.TextAppearance_Nightjar_Title,
                R.style.TextAppearance_Nightjar_Body, R.style.TextAppearance_Nightjar_Supporting,
                R.style.TextAppearance_Nightjar_Label, R.style.TextAppearance_Nightjar_Caption,
                R.style.TextAppearance_Nightjar_Mono};
        for (int role : roles) {
            android.content.res.TypedArray a = app.obtainStyledAttributes(role, new int[] {android.R.attr.letterSpacing});
            assertEquals(app.getResources().getResourceEntryName(role), 0f, a.getFloat(0, -1f), 0f);
            a.recycle();
        }
    }

    @Test
    @Config(qualifiers = "notnight")
    public void streamNoticesStayReadableOnTheirScrimOverAWhiteFrame() {
        Context stream = themed(R.style.StreamTheme);
        // What StreamGlass.dressHud draws behind the notices and the statistics: the HUD glass, and the menu's solid in high
        // contrast.
        for (int fill : new int[] {GlassSpec.hud(stream).fill, GlassSpec.of(stream, "menu", GlassTier.SOLID, false).fill}) {
            int onWhite = ColorUtils.compositeColors(fill, 0xffffffff);
            assertContrast("notice text", 0xffffffff, onWhite, TEXT);
            assertContrast("notice warn icon", res(stream, R.color.night_status_warn), onWhite, NON_TEXT);
        }
    }

    /** Regression (Bug #1): dark, OLED, and High-Contrast themes never inherit white -notnight drawables on light OS. */
    @Test
    @Config(qualifiers = "notnight")
    public void darkOledAndHighContrastDrawablesStayDarkUnderLightSystemTheme() {
        int[] drawables = {R.drawable.bg_detail_card, R.drawable.bg_search_sky, R.drawable.settings_search_background};
        Context dark = themed(R.style.DarkTheme);
        Context oled = themed(R.style.OledBlackTheme);
        Context hc = new ContextThemeWrapper(themed(R.style.DarkTheme), R.style.ThemeOverlay_Nightjar_HighContrast);
        for (Context theme : new Context[] {dark, oled, hc}) {
            int onSurface = color(theme, com.google.android.material.R.attr.colorOnSurface);
            for (int attr : new int[] {R.attr.glassDetailCardFill, R.attr.glassSearchSkyTop,
                    R.attr.glassSearchSkyBottom, R.attr.glassSettingsSearchFill}) {
                int c = color(theme, attr);
                int composited = ColorUtils.compositeColors(c, 0xFF090A0D);
                assertTrue("dark theme attr stays dark under -notnight: " + Integer.toHexString(c),
                        ColorUtils.calculateLuminance(composited) < 0.12);
                assertTrue("white ink readable on dark theme attr",
                        ColorUtils.calculateContrast(onSurface, composited) >= TEXT);
            }
            for (int resId : drawables) {
                android.graphics.drawable.Drawable d = androidx.appcompat.content.res.AppCompatResources.getDrawable(theme, resId);
                assertNotNull(d);
                android.graphics.Bitmap bmp = android.graphics.Bitmap.createBitmap(64, 64, android.graphics.Bitmap.Config.ARGB_8888);
                android.graphics.Canvas canvas = new android.graphics.Canvas(bmp);
                canvas.drawColor(0xFF090A0D);
                d.setBounds(0, 0, 64, 64);
                d.draw(canvas);
                int center = bmp.getPixel(32, 32);
                assertTrue("drawable " + theme.getResources().getResourceEntryName(resId)
                        + " stays dark under -notnight, got #" + Integer.toHexString(center),
                        ColorUtils.calculateLuminance(center) < 0.12);
            }
        }
        // Day AppTheme under -notnight still resolves crisp light day fills.
        Context day = themed(R.style.AppTheme);
        assertTrue("day detail card fill stays bright in day theme",
                ColorUtils.calculateLuminance(ColorUtils.compositeColors(color(day, R.attr.glassDetailCardFill), 0xFFF5F6F8)) > 0.70);
    }

    private static Map<String, String> items(String theme) throws Exception {
        DocumentBuilderFactory factory = DocumentBuilderFactory.newInstance();
        Document styles = factory.newDocumentBuilder().parse(new File("src/main/res/values/styles.xml"));
        NodeList list = styles.getElementsByTagName("style");
        for (int i = 0; i < list.getLength(); i++) {
            Element style = (Element) list.item(i);
            if (!style.getAttribute("name").equals(theme)) continue;
            Map<String, String> result = new TreeMap<>();
            NodeList entries = style.getElementsByTagName("item");
            for (int j = 0; j < entries.getLength(); j++) {
                Element item = (Element) entries.item(j);
                result.put(item.getAttribute("name"), item.getTextContent().trim());
            }
            return result;
        }
        throw new AssertionError("Missing theme " + theme);
    }

    @Test
    public void streamThemeMatchesTheAppThemeExceptForItsFixedNightColours() throws Exception {
        Map<String, String> app = items("Base.Theme.Nightjar");
        Map<String, String> stream = items("Theme.Nightjar.Stream");
        // The app's windows fade and settle on a TV; the stream window keeps the system's own animation.
        app.remove("android:windowAnimationStyle");
        assertEquals(app.keySet(), stream.keySet());
        for (Map.Entry<String, String> entry : app.entrySet()) {
            String name = entry.getKey();
            String appValue = entry.getValue();
            String streamValue = stream.get(name);
            if (name.equals("android:windowBackground")) continue;
            if (appValue.startsWith("@color/") && !appValue.contains("_fixed")) {
                assertEquals(name, "@color/night_" + appValue.substring("@color/".length()), streamValue);
            } else {
                assertEquals(name, appValue, streamValue);
            }
        }
    }
}
