package com.limelight.console;

import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RadialGradient;
import android.graphics.RectF;
import android.graphics.Shader;
import android.graphics.Typeface;
import android.os.Build;
import android.os.Looper;
import android.preference.PreferenceManager;
import android.view.View;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.MemoryAssetLoader;
import com.limelight.grid.assets.ScaledBitmap;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.StreamSettings;
import com.limelight.ui.BackdropView;
import com.limelight.ui.HeroStageView;
import com.limelight.ui.InputSource;
import com.limelight.ui.ScreenShots;
import com.limelight.ui.ShellBar;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.After;
import org.junit.Assume;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Random;
import java.util.concurrent.AbstractExecutorService;
import java.util.concurrent.Executor;
import java.util.concurrent.TimeUnit;

/**
 * Renders native Skia PNG previews of the upgraded Obsidian Ruby Android screens into {@code NIGHTJAR_PREVIEW_OUTPUT}:
 * Portrait Home, Landscape Home, Library with inverted-white Platform popover, Search stage, Game Detail with compact
 * horizontal IGDB rating rows, and Settings with liquid-glass Search pill.
 */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w412dp-h915dp-port-night-xhdpi")
public class ObsidianShowcaseScreenshotTest {
    private static final String[][] SAMPLE_GAMES = {
            {"Cyberpunk 2077", "steam", "CYBERPUNK\n2077"},
            {"Hades II", "steam", "HADES II"},
            {"Alan Wake 2", "epic", "ALAN WAKE II"},
            {"Forza Horizon 5", "microsoft", "FORZA\nHORIZON 5"},
            {"Ghost of Tsushima", "playstation", "GHOST OF\nTSUSHIMA"},
            {"Baldur's Gate 3", "gog", "BALDUR'S\nGATE III"},
            {"Hollow Knight", "steam", "HOLLOW\nKNIGHT"},
            {"Star Wars Jedi: Survivor", "ea", "JEDI\nSURVIVOR"},
            {"Assassin's Creed Mirage", "ubisoft", "AC MIRAGE"},
            {"Diablo IV", "battlenet", "DIABLO IV"},
            {"Elden Ring", "steam", "ELDEN RING"},
            {"Celeste", "playnite", "CELESTE"},
    };

    private static final class Direct extends AbstractExecutorService {
        private boolean shut;
        @Override public void shutdown() { shut = true; }
        @Override public List<Runnable> shutdownNow() { shut = true; return new ArrayList<>(); }
        @Override public boolean isShutdown() { return shut; }
        @Override public boolean isTerminated() { return shut; }
        @Override public boolean awaitTermination(long timeout, TimeUnit unit) { return true; }
        @Override public void execute(Runnable command) { command.run(); }
    }

    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private Context context;
    private ConsoleRig rig;
    private CoverLoaders covers;

    @Before
    public void setUp() throws Exception {
        InputSource.remember(InputSource.NONE);
        context = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(context);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Skia Showcase";
        gl.writePreferences();
        rig = new ConsoleRig(temporary.newFolder());
    }

    @After
    public void tearDown() {
        InputSource.remember(null);
        if (covers != null) covers.release();
        new MemoryAssetLoader().clearCache();
        HeroArtLoader.clearMemoryCache();
        AllGamesScreenTest.repository = null;
        rig.close();
        PreferenceManager.getDefaultSharedPreferences(context).edit().clear().commit();
    }

    private static File outputDir() {
        String output = System.getenv("NIGHTJAR_PREVIEW_OUTPUT");
        Assume.assumeTrue("set NIGHTJAR_PREVIEW_OUTPUT to capture showcase PNGs", output != null && !output.isBlank());
        File dir = new File(output);
        assertTrue(dir.isDirectory() || dir.mkdirs());
        return dir;
    }

    /** Multi-layered, distinct illustrated game artwork per title (wide hero or stylized vertical box art). */
    private static Bitmap illustratedArt(int index, int w, int h, boolean withTitleLockup) {
        Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas c = new Canvas(bmp);
        Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
        Random rng = new Random(1337L + index * 97L);

        switch (index % 12) {
            case 0: // Cyberpunk 2077: Night City neon skyline, acid yellow + cyan/magenta holographic rain
                drawGradient(c, p, w, h, 0xFF14112E, 0xFF3E1850, 0xFF0A0C18);
                drawGlow(c, p, w * 0.72f, h * 0.28f, w * 0.62f, 0xDDFCE44D, 0x00FCE44D);
                drawGlow(c, p, w * 0.22f, h * 0.45f, w * 0.55f, 0xAA00E5FF, 0x0000E5FF);
                drawGlow(c, p, w * 0.60f, h * 0.58f, w * 0.50f, 0xBBFF2A6D, 0x00FF2A6D);
                drawSkyline(c, p, w, h, 0xFF0C0E1A, 0xFFFF2A6D, 0xFF05D9E8, 0xFFFCE44D, rng);
                drawRain(c, p, w, h, 0x40A6F6FF, rng, 65);
                break;
            case 1: // Hades II: Underworld glowing emerald-gold flame temple & marble columns
                drawGradient(c, p, w, h, 0xFF120B1C, 0xFF2E1228, 0xFF0B1F1B);
                drawGlow(c, p, w * 0.52f, h * 0.36f, w * 0.58f, 0xDD40E8A0, 0x0040E8A0);
                drawGlow(c, p, w * 0.50f, h * 0.62f, w * 0.45f, 0xBBFF6B35, 0x00FF6B35);
                drawColumns(c, p, w, h, 0xFF160E20, 0x80F6C453);
                drawEmbers(c, p, w, h, 0xDDFFE082, 0xCC40E8A0, rng, 55);
                break;
            case 2: // Alan Wake 2: Misty twilight Pacific Northwest pine forest + bright flashlight cone
                drawGradient(c, p, w, h, 0xFF0B141E, 0xFF1D303B, 0xFF070B10);
                drawGlow(c, p, w * 0.56f, h * 0.30f, w * 0.52f, 0xCC9AD2E8, 0x009AD2E8);
                // Flashlight beam cutting through fog
                Path beam = new Path();
                beam.moveTo(w * 0.42f, h * 0.72f);
                beam.lineTo(w * 0.88f, h * 0.14f);
                beam.lineTo(w * 0.96f, h * 0.44f);
                beam.close();
                p.setShader(new LinearGradient(w * 0.42f, h * 0.72f, w * 0.92f, h * 0.25f,
                        new int[] {0xBBFFF9D6, 0x10FFF9D6}, null, Shader.TileMode.CLAMP));
                c.drawPath(beam, p);
                p.setShader(null);
                drawPineForest(c, p, w, h, 0xFF080E14, 0xFF0F1B24, rng);
                break;
            case 3: // Forza Horizon 5: Warm Mexican desert sunset, glowing volcanic mesa & asphalt highway
                drawGradient(c, p, w, h, 0xFF28194E, 0xFFE85D3F, 0xFFF7B267);
                drawGlow(c, p, w * 0.55f, h * 0.46f, w * 0.45f, 0xEEFFF0B8, 0x00FFF0B8);
                drawDesertMesas(c, p, w, h, 0xFF3E1C2D, 0xFF1E101B);
                // Highway with twin ruby taillight streaks
                Path road = new Path();
                road.moveTo(w * 0.44f, h * 0.56f);
                road.lineTo(w * 0.56f, h * 0.56f);
                road.lineTo(w * 0.88f, h);
                road.lineTo(w * 0.12f, h);
                road.close();
                p.setColor(0xFF18141E);
                c.drawPath(road, p);
                p.setStyle(Paint.Style.STROKE);
                p.setStrokeWidth(Math.max(2f, w * 0.012f));
                p.setColor(0xFFEE2E58);
                c.drawLine(w * 0.42f, h * 0.76f, w * 0.30f, h * 0.96f, p);
                c.drawLine(w * 0.58f, h * 0.76f, w * 0.70f, h * 0.96f, p);
                p.setStyle(Paint.Style.FILL);
                break;
            case 4: // Ghost of Tsushima: Giant silver moon, crimson maple leaves, Torii shrine gate
                drawGradient(c, p, w, h, 0xFF151828, 0xFF3D1622, 0xFF120A10);
                drawGlow(c, p, w * 0.50f, h * 0.34f, w * 0.46f, 0x99FFE7D0, 0x00FFE7D0);
                p.setColor(0xFFF6EFE6);
                c.drawCircle(w * 0.50f, h * 0.33f, Math.min(w, h) * 0.19f, p);
                drawToriiGate(c, p, w, h, 0xFF180C12, 0xFF8C1D2C);
                drawEmbers(c, p, w, h, 0xDDE53935, 0xCCFF7043, rng, 42);
                break;
            case 5: // Baldur's Gate 3: Gothic arcane spires + luminous violet/gold portal
                drawGradient(c, p, w, h, 0xFF160E2A, 0xFF3A1C54, 0xFF0E0B16);
                drawGlow(c, p, w * 0.50f, h * 0.38f, w * 0.50f, 0xDDC77DFF, 0x00C77DFF);
                drawGlow(c, p, w * 0.50f, h * 0.42f, w * 0.28f, 0xCCFFD166, 0x00FFD166);
                drawGothicSpires(c, p, w, h, 0xFF100B1C, 0xFF1E1432);
                drawEmbers(c, p, w, h, 0xDDFFD166, 0xCCB388FF, rng, 48);
                break;
            case 6: // Hollow Knight: Deep indigo crystal cavern + pale luminescent soul glow
                drawGradient(c, p, w, h, 0xFF0B1328, 0xFF1C2E52, 0xFF080D1B);
                drawGlow(c, p, w * 0.50f, h * 0.40f, w * 0.48f, 0xCC90E0EF, 0x0090E0EF);
                drawCrystals(c, p, w, h, 0xFF111C38, 0x8064DFDF, rng);
                drawEmbers(c, p, w, h, 0xDDF0F9FF, 0xAA90E0EF, rng, 45);
                break;
            case 7: // Star Wars Jedi: Twin desert suns over red canyon spires + cobalt saber light
                drawGradient(c, p, w, h, 0xFF1D243C, 0xFF8F3A2B, 0xFF1B1218);
                p.setColor(0xFFFFE5B4);
                c.drawCircle(w * 0.36f, h * 0.28f, Math.min(w, h) * 0.11f, p);
                p.setColor(0xFFFF9F68);
                c.drawCircle(w * 0.54f, h * 0.36f, Math.min(w, h) * 0.07f, p);
                drawDesertMesas(c, p, w, h, 0xFF321818, 0xFF140D12);
                p.setStyle(Paint.Style.STROKE);
                p.setStrokeWidth(Math.max(3f, w * 0.015f));
                p.setColor(0xEE5CE1E6);
                c.drawLine(w * 0.46f, h * 0.72f, w * 0.74f, h * 0.34f, p);
                p.setStyle(Paint.Style.FILL);
                break;
            case 8: // AC Mirage: Turquoise twilight + golden sandstone domes & crescent moon
                drawGradient(c, p, w, h, 0xFF0D2E3B, 0xFF1D626E, 0xFF2A1D15);
                drawGlow(c, p, w * 0.60f, h * 0.32f, w * 0.52f, 0xCCF4C467, 0x00F4C467);
                drawGoldenDomes(c, p, w, h, 0xFF1F1614, 0xFFB88438);
                break;
            case 9: // Diablo IV: Crimson blood eclipse + blackened cathedral horns
                drawGradient(c, p, w, h, 0xFF1C0508, 0xFF6B0F1A, 0xFF0D0406);
                drawGlow(c, p, w * 0.50f, h * 0.34f, w * 0.50f, 0xDDFF2A3C, 0x00FF2A3C);
                p.setColor(0xFF120406);
                c.drawCircle(w * 0.50f, h * 0.34f, Math.min(w, h) * 0.16f, p);
                drawGothicSpires(c, p, w, h, 0xFF120608, 0xFF26090D);
                drawEmbers(c, p, w, h, 0xDDFF5252, 0xCCFFAB40, rng, 50);
                break;
            case 10: // Elden Ring: Luminous golden Erdtree canopy rays over shadowed crags
                drawGradient(c, p, w, h, 0xFF1A1812, 0xFF473A18, 0xFF0D0E12);
                drawGlow(c, p, w * 0.54f, h * 0.28f, w * 0.62f, 0xEEF5C542, 0x00F5C542);
                drawGlow(c, p, w * 0.54f, h * 0.42f, w * 0.32f, 0xCCFFF4C4, 0x00FFF4C4);
                drawDesertMesas(c, p, w, h, 0xFF201D18, 0xFF0F1014);
                drawEmbers(c, p, w, h, 0xEEFFE082, 0xBBF5C542, rng, 60);
                break;
            default: // Celeste: Starry indigo-rose aurora over snowy alpine ridge
                drawGradient(c, p, w, h, 0xFF141838, 0xFF4D235C, 0xFF1B1932);
                drawGlow(c, p, w * 0.35f, h * 0.26f, w * 0.56f, 0xBBFF6EA8, 0x00FF6EA8);
                drawGlow(c, p, w * 0.72f, h * 0.34f, w * 0.48f, 0xAA4FE3C1, 0x004FE3C1);
                drawDesertMesas(c, p, w, h, 0xFF232548, 0xFF12152E);
                drawEmbers(c, p, w, h, 0xEEFFFFFF, 0xBB9BF6FF, rng, 55);
                break;
        }

        // Subtle atmospheric film vignette.
        p.setShader(new RadialGradient(w * 0.5f, h * 0.42f, Math.max(w, h) * 0.72f,
                new int[] {0x00000000, 0x55000000}, new float[] {0.55f, 1f}, Shader.TileMode.CLAMP));
        c.drawRect(0, 0, w, h, p);
        p.setShader(null);

        if (withTitleLockup) {
            drawCoverLockup(c, w, h, SAMPLE_GAMES[index % SAMPLE_GAMES.length][2]);
        }
        return bmp;
    }

    private static void drawGradient(Canvas c, Paint p, int w, int h, int top, int mid, int bot) {
        p.setShader(new LinearGradient(0, 0, w * 0.35f, h, new int[] {top, mid, bot},
                new float[] {0f, 0.52f, 1f}, Shader.TileMode.CLAMP));
        c.drawRect(0, 0, w, h, p);
        p.setShader(null);
    }

    private static void drawGlow(Canvas c, Paint p, float cx, float cy, float r, int inner, int outer) {
        p.setShader(new RadialGradient(cx, cy, Math.max(1f, r), new int[] {inner, outer}, null, Shader.TileMode.CLAMP));
        c.drawRect(0, 0, c.getWidth(), c.getHeight(), p);
        p.setShader(null);
    }

    private static void drawSkyline(Canvas c, Paint p, int w, int h, int body, int accent1, int accent2, int accent3, Random rng) {
        int[] accents = {accent1, accent2, accent3};
        // Midground towers
        int cols = 14;
        float bw = w / (float) cols;
        for (int i = 0; i < cols; i++) {
            float bh = h * (0.30f + rng.nextFloat() * 0.40f);
            float x = i * bw;
            float y = h - bh;
            p.setColor(i % 2 == 0 ? 0xFF15182B : body);
            c.drawRect(x - 2, y, x + bw + 2, h, p);
            // Glowing neon billboard band
            if (rng.nextFloat() > 0.35f) {
                p.setColor(accents[i % accents.length]);
                p.setAlpha(210);
                c.drawRect(x + bw * 0.18f, y + bh * 0.14f, x + bw * 0.82f, y + bh * 0.22f, p);
                p.setAlpha(255);
            }
            // Crisp lit windows
            p.setColor(0x99FFF8DC);
            for (int r = 0; r < 6; r++) {
                float wy = y + bh * (0.28f + r * 0.10f);
                if (wy < h - 8) {
                    c.drawRect(x + bw * 0.22f, wy, x + bw * 0.45f, wy + Math.max(2f, h * 0.008f), p);
                    c.drawRect(x + bw * 0.56f, wy, x + bw * 0.78f, wy + Math.max(2f, h * 0.008f), p);
                }
            }
        }
    }

    private static void drawRain(Canvas c, Paint p, int w, int h, int color, Random rng, int count) {
        p.setColor(color);
        p.setStrokeWidth(Math.max(1f, w * 0.0022f));
        for (int i = 0; i < count; i++) {
            float x = rng.nextFloat() * w;
            float y = rng.nextFloat() * h;
            float len = h * (0.04f + rng.nextFloat() * 0.08f);
            c.drawLine(x, y, x - len * 0.18f, y + len, p);
        }
    }

    private static void drawColumns(Canvas c, Paint p, int w, int h, int colColor, int rimColor) {
        float[] xs = {0.06f, 0.20f, 0.74f, 0.88f};
        float cw = w * 0.07f;
        for (float xf : xs) {
            float x = w * xf;
            p.setColor(colColor);
            c.drawRect(x, h * 0.18f, x + cw, h, p);
            p.setColor(rimColor);
            c.drawRect(x, h * 0.18f, x + Math.max(2f, cw * 0.16f), h, p);
        }
        // Central underworld arch
        p.setStyle(Paint.Style.STROKE);
        p.setStrokeWidth(Math.max(4f, w * 0.02f));
        p.setColor(rimColor);
        c.drawArc(new RectF(w * 0.26f, h * 0.20f, w * 0.74f, h * 0.84f), 180f, 180f, false, p);
        p.setStyle(Paint.Style.FILL);
    }

    private static void drawPineForest(Canvas c, Paint p, int w, int h, int fg, int mid, Random rng) {
        for (int layer = 0; layer < 2; layer++) {
            p.setColor(layer == 0 ? mid : fg);
            int trees = 11 + layer * 4;
            for (int i = 0; i < trees; i++) {
                float cx = (i + 0.5f) * (w / (float) trees) + (rng.nextFloat() - 0.5f) * w * 0.05f;
                float topY = h * (layer == 0 ? 0.34f : 0.46f) + rng.nextFloat() * h * 0.18f;
                float halfW = w * (0.06f + rng.nextFloat() * 0.04f);
                Path tree = new Path();
                tree.moveTo(cx, topY);
                tree.lineTo(cx + halfW, h);
                tree.lineTo(cx - halfW, h);
                tree.close();
                c.drawPath(tree, p);
            }
        }
    }

    private static void drawDesertMesas(Canvas c, Paint p, int w, int h, int farColor, int nearColor) {
        p.setColor(farColor);
        Path far = new Path();
        far.moveTo(0, h);
        far.lineTo(0, h * 0.58f);
        far.lineTo(w * 0.18f, h * 0.46f);
        far.lineTo(w * 0.38f, h * 0.46f);
        far.lineTo(w * 0.52f, h * 0.56f);
        far.lineTo(w * 0.74f, h * 0.42f);
        far.lineTo(w * 0.90f, h * 0.42f);
        far.lineTo(w, h * 0.52f);
        far.lineTo(w, h);
        far.close();
        c.drawPath(far, p);

        p.setColor(nearColor);
        Path near = new Path();
        near.moveTo(0, h);
        near.lineTo(0, h * 0.70f);
        near.lineTo(w * 0.28f, h * 0.62f);
        near.lineTo(w * 0.55f, h * 0.72f);
        near.lineTo(w * 0.82f, h * 0.60f);
        near.lineTo(w, h * 0.66f);
        near.lineTo(w, h);
        near.close();
        c.drawPath(near, p);
    }

    private static void drawToriiGate(Canvas c, Paint p, int w, int h, int dark, int crimson) {
        p.setColor(crimson);
        c.drawRect(w * 0.24f, h * 0.50f, w * 0.76f, h * 0.54f, p);
        c.drawRect(w * 0.30f, h * 0.58f, w * 0.70f, h * 0.61f, p);
        c.drawRect(w * 0.34f, h * 0.52f, w * 0.38f, h * 0.88f, p);
        c.drawRect(w * 0.62f, h * 0.52f, w * 0.66f, h * 0.88f, p);
        p.setColor(dark);
        c.drawRect(w * 0.22f, h * 0.48f, w * 0.78f, h * 0.51f, p);
    }

    private static void drawGothicSpires(Canvas c, Paint p, int w, int h, int fg, int mid) {
        float[] xs = {0.10f, 0.24f, 0.76f, 0.90f};
        float[] heights = {0.32f, 0.22f, 0.24f, 0.36f};
        for (int i = 0; i < xs.length; i++) {
            p.setColor(i == 1 || i == 2 ? mid : fg);
            float cx = w * xs[i];
            float sw = w * 0.09f;
            Path spire = new Path();
            spire.moveTo(cx, h * heights[i]);
            spire.lineTo(cx + sw, h * 0.60f);
            spire.lineTo(cx + sw, h);
            spire.lineTo(cx - sw, h);
            spire.lineTo(cx - sw, h * 0.60f);
            spire.close();
            c.drawPath(spire, p);
        }
    }

    private static void drawCrystals(Canvas c, Paint p, int w, int h, int dark, int glow, Random rng) {
        for (int i = 0; i < 8; i++) {
            float x = w * (0.08f + i * 0.12f);
            float top = h * (0.48f + rng.nextFloat() * 0.24f);
            float half = w * 0.045f;
            p.setColor(i % 2 == 0 ? dark : glow);
            Path shard = new Path();
            shard.moveTo(x, top);
            shard.lineTo(x + half, top + h * 0.10f);
            shard.lineTo(x + half * 0.8f, h);
            shard.lineTo(x - half * 0.8f, h);
            shard.lineTo(x - half, top + h * 0.10f);
            shard.close();
            c.drawPath(shard, p);
        }
    }

    private static void drawGoldenDomes(Canvas c, Paint p, int w, int h, int shadow, int gold) {
        p.setColor(gold);
        c.drawCircle(w * 0.50f, h * 0.56f, Math.min(w, h) * 0.18f, p);
        c.drawCircle(w * 0.24f, h * 0.64f, Math.min(w, h) * 0.11f, p);
        c.drawCircle(w * 0.78f, h * 0.64f, Math.min(w, h) * 0.12f, p);
        p.setColor(shadow);
        c.drawRect(0, h * 0.62f, w, h, p);
    }

    private static void drawEmbers(Canvas c, Paint p, int w, int h, int c1, int c2, Random rng, int count) {
        for (int i = 0; i < count; i++) {
            p.setColor(i % 2 == 0 ? c1 : c2);
            float r = Math.max(1.5f, w * (0.003f + rng.nextFloat() * 0.006f));
            c.drawCircle(rng.nextFloat() * w, rng.nextFloat() * h * 0.85f, r, p);
        }
    }

    /** Crisp editorial game title lockup on vertical box-art covers. */
    private static void drawCoverLockup(Canvas c, int w, int h, String label) {
        Paint scrim = new Paint(Paint.ANTI_ALIAS_FLAG);
        scrim.setShader(new LinearGradient(0, h * 0.56f, 0, h,
                new int[] {0x00000000, 0xCC06080E}, null, Shader.TileMode.CLAMP));
        c.drawRect(0, h * 0.56f, w, h, scrim);

        Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
        text.setColor(0xF5FFFFFF);
        text.setTypeface(Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD));
        text.setTextAlign(Paint.Align.CENTER);
        text.setLetterSpacing(0.08f);
        text.setShadowLayer(8f, 0f, 2f, 0xCC000000);
        String[] lines = label.split("\n");
        float size = lines.length > 1 ? w * 0.105f : w * 0.115f;
        text.setTextSize(size);
        float baseY = h * (lines.length > 1 ? 0.68f : 0.74f);
        for (int i = 0; i < lines.length; i++) {
            c.drawText(lines[i], w * 0.5f, baseY + i * size * 1.18f, text);
        }
    }

    private static String sampleGameJson(int index, long lastPlayedSec) {
        int appId = index + 1;
        String installId = "tower-g" + index;
        String store = SAMPLE_GAMES[index][1];
        String storeName = "playstation".equals(store) ? ",\"name\":\"PlayStation\"" : "";
        return "{\"install_id\":\"" + installId + "\",\"app_id\":" + appId
                + ",\"title\":\"" + SAMPLE_GAMES[index][0] + "\",\"game_id\":\"g" + appId + "\",\"installed\":true"
                + ",\"hdr_supported\":" + (index < 4)
                + ",\"store\":{\"source\":\"" + store + "\",\"id\":\"" + (1000 + index) + "\"" + storeName + "}"
                + ",\"artwork\":{\"cover\":\"/api/native/v1/cover/" + installId + "\",\"version\":\"v1\"}"
                + (lastPlayedSec > 0 ? ",\"last_played\":" + lastPlayedSec : "")
                + ",\"running\":false}";
    }

    private static int sampleIndexOf(String title) {
        for (int i = 0; i < SAMPLE_GAMES.length; i++) {
            if (SAMPLE_GAMES[i][0].equals(title)) return i;
        }
        return 0;
    }

    private ComputerDetails populateHome(HomeHeroStageTest.Home home) throws Exception {
        BackdropView backdrop = home.findViewById(R.id.home_backdrop);
        HeroStageView stage = (HeroStageView) backdrop.getChildAt(backdrop.getChildCount() - 1);
        stage.setWorker(Runnable::run);
        ReflectionHelpers.setField(backdrop, "executor", (Executor) Runnable::run);

        ComputerDetails tower = nativeHost("tower", "Gaming Rig", true);
        tower.caps = HostCapabilities.UNKNOWN;
        HostFeed feed = ReflectionHelpers.getField(home, "feed");
        ReflectionHelpers.setField(feed, "binder", binderFor(tower, null));
        feed.update(tower);

        long nowSec = System.currentTimeMillis() / 1000L;
        String[] entries = new String[SAMPLE_GAMES.length];
        for (int i = 0; i < SAMPLE_GAMES.length; i++) {
            long played = i < 5 ? nowSec - (i + 1) * 3600L : 0L;
            entries[i] = sampleGameJson(i, played);
        }
        rig.transport.reply("tower", "library", ok(library("r1", entries)));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        ConsoleSnapshot snapshot = rig.repository.refresh(
                Collections.singletonList(nativeHost("tower", "Gaming Rig", true)));
        ReflectionHelpers.setField(home, "shownSnapshot", snapshot);
        HomeModel model = HomeModel.of(snapshot, new HashSet<>(Collections.singletonList("tower")));
        ReflectionHelpers.setField(home, "model", model);

        MemoryAssetLoader memory = new MemoryAssetLoader();
        for (HomeModel.GameCard card : model.allGames) {
            memory.populateCache(
                    new CachedAppAssetLoader.LoaderTuple(tower, CoverLoaders.appOf(card.title, card.appId, card.source)),
                    new ScaledBitmap(300, 450, illustratedArt(sampleIndexOf(card.title), 300, 450, true)));
        }
        covers = new CoverLoaders(home, "unique", 120);
        ReflectionHelpers.setField(home, "covers", covers);
        ShelfAdapter.Env searchEnv = ReflectionHelpers.getField(home, "searchEnv");
        if (searchEnv != null) searchEnv.covers = covers;
        ConsoleHomeAdapter shelves = ReflectionHelpers.getField(home, "shelves");
        shelves.setCovers(covers);
        shelves.submit(model);
        home.findViewById(R.id.console_loading).setVisibility(View.GONE);
        settle(home);
        stage.show(illustratedArt(0, 960, 540, false), false);
        settle(home);
        return tower;
    }

    private static ComputerManagerService.ComputerManagerBinder binderFor(ComputerDetails tower, String uniqueId) {
        return new ComputerManagerService().new ComputerManagerBinder() {
            @Override public boolean isPersistent() { return false; }
            @Override public void startPolling(ComputerManagerListener listener) { }
            @Override public void stopPolling() { }
            @Override public void invalidateStateForComputer(String uuid) { }
            @Override public String getUniqueId() { return uniqueId; }
            @Override public ComputerDetails getComputer(String uuid) { return "tower".equals(uuid) ? tower : null; }
            @Override public void waitForPollingStopped() { }
        };
    }

    private static void settle(android.app.Activity activity) {
        View root = activity.getWindow().getDecorView();
        int w = activity.getResources().getDisplayMetrics().widthPixels;
        int h = activity.getResources().getDisplayMetrics().heightPixels;
        for (int i = 0; i < 3; i++) {
            root.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
            root.getViewTreeObserver().dispatchOnGlobalLayout();
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(250));
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void capturePortraitHome() throws Exception {
        File dir = outputDir();
        ActivityController<HomeHeroStageTest.Home> controller =
                Robolectric.buildActivity(HomeHeroStageTest.Home.class).setup().visible();
        try {
            HomeHeroStageTest.Home home = controller.get();
            populateHome(home);
            ScreenShots.capture(home, home.getResources().getDisplayMetrics().widthPixels,
                    home.getResources().getDisplayMetrics().heightPixels, new File(dir, "portrait_home.png"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w891dp-h411dp-land-night-xxhdpi")
    public void captureLandscapeHome() throws Exception {
        File dir = outputDir();
        ActivityController<HomeHeroStageTest.Home> controller =
                Robolectric.buildActivity(HomeHeroStageTest.Home.class).setup().visible();
        try {
            HomeHeroStageTest.Home home = controller.get();
            populateHome(home);
            ScreenShots.capture(home, home.getResources().getDisplayMetrics().widthPixels,
                    home.getResources().getDisplayMetrics().heightPixels, new File(dir, "landscape_home.png"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void captureSearchStage() throws Exception {
        File dir = outputDir();
        ActivityController<HomeHeroStageTest.Home> controller =
                Robolectric.buildActivity(HomeHeroStageTest.Home.class).setup().visible();
        try {
            HomeHeroStageTest.Home home = controller.get();
            populateHome(home);
            View searchBtn = home.findViewById(R.id.home_search);
            assertTrue("Home search button is present", searchBtn != null);
            searchBtn.performClick();
            settle(home);
            ScreenShots.capture(home, home.getResources().getDisplayMetrics().widthPixels,
                    home.getResources().getDisplayMetrics().heightPixels, new File(dir, "search.png"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void captureLibraryWithInvertedPlatformPopover() throws Exception {
        File dir = outputDir();
        ComputerDetails tower = nativeHost("tower", "Gaming Rig", true);
        rig.transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\"],"
                + "\"permissions\":{\"list\":true,\"view\":true,\"launch\":true}}"));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        String[] entries = new String[SAMPLE_GAMES.length];
        for (int i = 0; i < SAMPLE_GAMES.length; i++) {
            entries[i] = sampleGameJson(i, 0L);
        }
        rig.transport.reply("tower", "library", ok(library("t1", entries)));
        ConsoleSnapshot snapshot = rig.repository.refresh(Collections.singletonList(tower));
        HomeModel model = HomeModel.of(snapshot, new HashSet<>(Collections.singletonList("tower")));
        MemoryAssetLoader memory = new MemoryAssetLoader();
        for (HomeModel.GameCard card : model.allGames) {
            memory.populateCache(
                    new CachedAppAssetLoader.LoaderTuple(tower, CoverLoaders.appOf(card.title, card.appId, card.source)),
                    new ScaledBitmap(300, 450, illustratedArt(sampleIndexOf(card.title), 300, 450, true)));
        }
        AllGamesScreenTest.repository = rig.repository;
        ActivityController<AllGamesScreenTest.Grid> controller =
                Robolectric.buildActivity(AllGamesScreenTest.Grid.class).create();
        try {
            AllGamesScreenTest.Grid grid = controller.get();
            ReflectionHelpers.setField(grid, "worker", new Direct());
            HostFeed feed = ReflectionHelpers.getField(grid, "feed");
            ReflectionHelpers.setField(feed, "binder", binderFor(tower, "unique"));
            feed.update(tower);
            controller.start().resume().visible();
            settle(grid);
            grid.openPlatformPopover();
            settle(grid);
            ScreenShots.capture(grid, grid.getResources().getDisplayMetrics().widthPixels,
                    grid.getResources().getDisplayMetrics().heightPixels, new File(dir, "library_popover.png"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h1180dp-port-night-xhdpi")
    public void captureGameDetailWithIgdbRatingRings() throws Exception {
        File dir = outputDir();
        ComputerDetails tower = nativeHost("tower", "Gaming Rig", true);
        rig.transport.reply("tower", "library", ok(library("d1",
                "{\"install_id\":\"g1\",\"app_id\":11,\"title\":\"Cyberpunk 2077\",\"installed\":true,"
                        + "\"hdr_supported\":true,\"store\":{\"source\":\"steam\",\"id\":\"1091500\"},"
                        + "\"artwork\":{\"cover\":\"/api/native/v1/cover/g1\",\"version\":\"v1\"}}")));
        rig.transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        ConsoleSnapshot snapshot = rig.repository.refresh(Collections.singletonList(tower));
        GameDetailModel model = GameDetailModel.of(snapshot, "tower", 11, "Cyberpunk 2077",
                "Gaming Rig", true, true, true);
        MemoryAssetLoader memory = new MemoryAssetLoader();
        memory.populateCache(
                new CachedAppAssetLoader.LoaderTuple(tower, CoverLoaders.appOf(model.title, model.appId, model.source)),
                new ScaledBitmap(300, 450, illustratedArt(0, 300, 450, true)));

        Intent intent = new Intent(context, GameDetailShellTest.Detail.class)
                .putExtra(GameDetailActivity.EXTRA_HOST_UUID, "tower")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 11)
                .putExtra(GameDetailActivity.EXTRA_TITLE, "Cyberpunk 2077")
                .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "Gaming Rig");
        ActivityController<GameDetailShellTest.Detail> controller =
                Robolectric.buildActivity(GameDetailShellTest.Detail.class, intent).setup().visible();
        try {
            GameDetailShellTest.Detail detail = controller.get();
            covers = new CoverLoaders(detail, "unique", 200);
            ReflectionHelpers.setField(detail, "covers", covers);
            HeroStageView stage = detail.heroStageForTest();
            stage.setWorker(Runnable::run);
            detail.render(model, tower);
            stage.show(illustratedArt(0, 960, 540, false), false);
            JSONObject facts = new JSONObject()
                    .put("summary", "An open-world action-adventure RPG set in Night City, a megalopolis obsessed with power, glamour, and body modification.")
                    .put("rating", 87.6)
                    .put("rating_count", 394200)
                    .put("aggregated_rating", 84.0)
                    .put("aggregated_rating_count", 142)
                    .put("release_year", 2020)
                    .put("publisher", "CD PROJEKT RED")
                    .put("genres", new JSONArray().put("Role-playing (RPG)").put("Shooter"))
                    .put("themes", new JSONArray().put("Action").put("Science fiction"));
            detail.bindFactsForTest(facts);
            settle(detail);
            ScreenShots.capture(detail, detail.getResources().getDisplayMetrics().widthPixels,
                    detail.getResources().getDisplayMetrics().heightPixels, new File(dir, "game_detail.png"));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    @Config(qualifiers = "w412dp-h915dp-port-night-xhdpi")
    public void captureSettingsWithLiquidGlassSearch() throws Exception {
        File dir = outputDir();
        File directory = new File(context.getFilesDir(), "console-library");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        java.nio.file.Files.write(new File(directory, "tower.json").toPath(),
                "{\"fetched_ms\":1,\"library\":{\"revision\":\"r1\",\"games\":[{\"install_id\":\"i1\",\"app_id\":1,\"title\":\"Cyberpunk 2077\"}]}}"
                        .getBytes(java.nio.charset.StandardCharsets.UTF_8));
        Intent intent = new Intent(context, StreamSettings.class)
                .putExtra(ShellBar.EXTRA_FROM_SHELL, true);
        ActivityController<StreamSettings> controller =
                Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            StreamSettings settings = controller.get();
            settle(settings);
            View searchBtn = settings.findViewById(R.id.settings_search_button);
            if (searchBtn != null) searchBtn.performClick();
            settle(settings);
            ScreenShots.capture(settings, settings.getResources().getDisplayMetrics().widthPixels,
                    settings.getResources().getDisplayMetrics().heightPixels, new File(dir, "settings.png"));
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
