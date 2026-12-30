/** Exercise the same View persistence path as the two library screens with isolated preferences. */
package com.limelight.console;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.ui.PluginSession;

public final class PluginViewsProbe {
    private PluginViewsProbe() {}

    public static void verify(Context c) {
        SharedPreferences own = PreferenceManager.getDefaultSharedPreferences(c);
        SharedPreferences pebble = c.getSharedPreferences("NightjarView.pebble", 0);
        pebble.edit().clear().commit();
        HomeView original = HomeView.defaults(false).with(HomeView.Size.LARGE).with(HomeView.Layout.LIST);
        original.save(own);
        PluginSession.choose(c, "try", "pebble", "");
        HomeView first = PluginViews.read(c, false);
        if (first.size != HomeView.Size.MEDIUM || PluginViews.layout(c) != null || PluginViews.grouped(c)) {
            throw new AssertionError("Inherited the original View");
        }
        HomeView edited = first.with(HomeView.Layout.GRID).with(HomeView.Group.NONE).with(HomeView.Size.SMALL)
                .with(HomeView.Sort.LAST_PLAYED);
        PluginViews.save(c, first, edited);
        if (!pebble.getAll().isEmpty() || !PluginViews.read(c, false).equals(edited)) throw new AssertionError("Trial write");
        PluginSession.choose(c, "back", "", "");
        PluginSession.choose(c, "try", "pebble", "");
        if (!PluginViews.read(c, false).equals(first)) throw new AssertionError("Leaked draft");
        PluginViews.save(c, first, edited);
        PluginSession.choose(c, "keep", "", "");
        if (!HomeView.read(pebble, false).equals(edited)) throw new AssertionError("Keep");
        PluginSession.choose(c, "use", "ledger", "");
        if (!PluginViews.read(c, false).equals(first)) throw new AssertionError("Shared another plugin's View");
        PluginSession.choose(c, "own", "", "");
        if (!PluginViews.read(c, false).equals(original)) throw new AssertionError("Changed original View");
        pebble.edit().clear().commit();
        own.edit().clear().commit();
    }
}
