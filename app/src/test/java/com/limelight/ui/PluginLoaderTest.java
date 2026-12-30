/** A loader must work through a fresh app theme as well as a direct resource lookup. */
package com.limelight.ui;

import android.app.Application;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.content.res.loader.ResourcesLoader;
import android.content.res.loader.ResourcesProvider;
import android.os.ParcelFileDescriptor;
import android.util.TypedValue;
import android.view.ContextThemeWrapper;
import android.view.LayoutInflater;

import com.google.android.material.appbar.MaterialToolbar;
import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.File;
import java.nio.file.Files;
import java.util.TreeMap;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = {30, 35, 36}, application = Application.class)
public final class PluginLoaderTest {
    @Test public void toolbarUsesTheLoadedThemeWithoutChangingTheApplication() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        int original = app.getColor(R.color.nj_color_moon);
        ContextThemeWrapper wrapper = new ContextThemeWrapper(app, 0);
        Configuration night = new Configuration();
        night.uiMode = Configuration.UI_MODE_TYPE_NORMAL | Configuration.UI_MODE_NIGHT_YES;
        wrapper.applyOverrideConfiguration(night);
        Resources resources = wrapper.getResources();

        TreeMap<Integer, int[]> colors = new TreeMap<>();
        colors.put(R.color.nj_color_moon, new int[]{TypedValue.TYPE_INT_COLOR_ARGB8, 0xff00ffff});
        colors.put(R.color.nj_tint_fade, new int[]{TypedValue.TYPE_INT_COLOR_ARGB8, 0xff102030});
        File table = File.createTempFile("plugin", ".arsc", app.getCacheDir());
        try {
            Files.write(table.toPath(), PluginTable.of(app.getPackageName(), colors));
            try (ParcelFileDescriptor fd = ParcelFileDescriptor.open(table, ParcelFileDescriptor.MODE_READ_ONLY);
                 ResourcesProvider provider = ResourcesProvider.loadFromTable(fd, null)) {
                ResourcesLoader loader = new ResourcesLoader();
                loader.addProvider(provider);
                resources.addLoaders(loader);
                try {
                    // Copying a theme between AssetManagers can leave homeAsUpIndicator unresolved.
                    Resources.Theme theme = resources.newTheme();
                    theme.applyStyle(R.style.DarkTheme, true);
                    wrapper.setTheme(theme);
                    assertEquals(0xff00ffff, wrapper.getColor(R.color.nj_color_moon));
                    TypedValue canvas = new TypedValue();
                    assertTrue(wrapper.getTheme().resolveAttribute(R.attr.glassCanvas, canvas, true));
                    assertEquals(0xff102030, canvas.data);
                    assertTrue(LayoutInflater.from(wrapper).inflate(R.layout.view_top_app_bar, null)
                            instanceof MaterialToolbar);
                    assertEquals(original, app.getColor(R.color.nj_color_moon));
                } finally {
                    resources.removeLoaders(loader);
                    loader.clearProviders();
                }
            }
        } finally {
            Files.deleteIfExists(table.toPath());
        }
    }
}
