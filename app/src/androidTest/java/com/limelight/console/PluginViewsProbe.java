/** Exercise the same View persistence path as the two library screens with isolated preferences. */
package com.limelight.console;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;

import com.limelight.ui.PluginSession;

public final class PluginViewsProbe {
    private PluginViewsProbe() {}

    /** The page's height under its bar, and where the stage's half of a folded screen ends; 0 for a flat page. */
    public static void room(GameStage stage, int height, int paneFoot) {
        stage.setRoom(height, paneFoot);
    }

    public static void verifyBanners(Context c) throws IOException {
        File file = File.createTempFile("wide", ".png", c.getCacheDir());
        try {
            Bitmap full = Bitmap.createBitmap(1920, 620, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(full);
            canvas.drawColor(Color.RED);
            Paint paint = new Paint();
            paint.setColor(Color.GREEN);
            canvas.drawRect(650, 0, 1270, 620, paint);
            // Four-pixel stripes survive 2x sampling. A wide image subsampled by 8x and enlarged
            // again loses every other stripe, even though its final dimensions are correct.
            for (int x = 660; x < 1260; x += 4) {
                paint.setColor((x & 4) == 0 ? Color.WHITE : Color.BLACK);
                canvas.drawRect(x, 245, x + 4, 375, paint);
            }
            try (FileOutputStream stream = new FileOutputStream(file)) {
                if (!full.compress(Bitmap.CompressFormat.PNG, 100, stream)) throw new AssertionError("wide fixture");
            }
            full.recycle();
            for (int[] size : new int[][]{{300, 300}, {252, 252}, {408, 230}}) {
                Bitmap tile = BannerTile.crop(file, size[0], size[1]);
                if (tile == null || tile.getWidth() != size[0] || tile.getHeight() != size[1]
                        || tile.getPixel(size[0] / 2, 0) != Color.GREEN
                        || tile.getPixel(4, 4) != (size[0] == size[1] ? Color.GREEN : Color.RED)) {
                    throw new AssertionError("1920x620 crop " + size[0]);
                }
                int changes = 0;
                boolean high = false;
                for (int x = 0; x < tile.getWidth(); x++) {
                    int value = Color.red(tile.getPixel(x, tile.getHeight() / 2));
                    if (high ? value < 80 : value > 175) {
                        high = !high;
                        changes++;
                    }
                }
                if (changes < 115) throw new AssertionError("Lost fine detail " + changes + " at " + size[0]);
                tile.recycle();
            }
        } finally {
            file.delete();
        }
    }

    public static void verify(Context c) {
        SharedPreferences own = PreferenceManager.getDefaultSharedPreferences(c);
        SharedPreferences panorama = c.getSharedPreferences("NightjarView.panorama", 0);
        panorama.edit().clear().commit();
        HomeView original = HomeView.defaults(false).with(HomeView.Size.LARGE).with(HomeView.Layout.LIST);
        original.save(own);
        PluginSession.choose(c, "try", "panorama", "");
        HomeView first = PluginViews.read(c, false);
        if (first.size != HomeView.Size.MEDIUM || PluginViews.layout(c) != null || PluginViews.grouped(c)) {
            throw new AssertionError("Inherited the original View");
        }
        HomeView edited = first.with(HomeView.Layout.GRID).with(HomeView.Group.NONE).with(HomeView.Size.SMALL)
                .with(HomeView.Sort.LAST_PLAYED);
        PluginViews.save(c, first, edited);
        if (!panorama.getAll().isEmpty() || !PluginViews.read(c, false).equals(edited)) throw new AssertionError("Trial write");
        PluginSession.choose(c, "back", "", "");
        PluginSession.choose(c, "try", "panorama", "");
        if (!PluginViews.read(c, false).equals(first)) throw new AssertionError("Leaked draft");
        PluginViews.save(c, first, edited);
        PluginSession.choose(c, "keep", "", "");
        if (!HomeView.read(panorama, false).equals(edited)) throw new AssertionError("Keep");
        PluginSession.choose(c, "use", "ledger", "");
        if (!PluginViews.read(c, false).equals(first)) throw new AssertionError("Shared another plugin's View");
        PluginSession.choose(c, "own", "", "");
        if (!PluginViews.read(c, false).equals(original)) throw new AssertionError("Changed original View");
        panorama.edit().clear().commit();
        own.edit().clear().commit();
    }
}
