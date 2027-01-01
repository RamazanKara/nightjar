/** A View belongs to a look. A trial shadows only its own look's choices until Keep. */
package com.limelight.console;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.ui.PluginSession;
import com.limelight.ui.PluginStore;

import java.util.Locale;

public final class PluginViews {
    private static HomeView pending;
    private static boolean layout, group;

    private PluginViews() {}

    private static SharedPreferences prefs(Context context, String id) {
        return id.isEmpty() ? PreferenceManager.getDefaultSharedPreferences(context)
                : context.getSharedPreferences(PluginStore.VIEW_PREFIX + id, Context.MODE_PRIVATE);
    }

    public static HomeView read(Context context, boolean tv) {
        return pending != null ? pending : HomeView.read(prefs(context, PluginSession.id()), tv);
    }

    public static String layout(Context context) {
        String id = PluginSession.id();
        if (id.isEmpty()) return null;
        if (pending != null && layout) return pending.layout.name().toLowerCase(Locale.ROOT);
        SharedPreferences store = prefs(context, id);
        return store.contains(HomeView.KEY_LAYOUT)
                ? HomeView.read(store, false).layout.name().toLowerCase(Locale.ROOT) : null;
    }

    static boolean grouped(Context context) {
        return group || prefs(context, PluginSession.id()).contains(HomeView.KEY_GROUP);
    }

    /** Whether the player chose an order of the games for this look. */
    static boolean sorted(Context context) {
        return pending != null || prefs(context, PluginSession.id()).contains(HomeView.KEY_SORT);
    }

    public static void save(Context context, HomeView before, HomeView value) {
        boolean layoutChanged = before.layout != value.layout;
        boolean groupChanged = before.group != value.group;
        if (PluginSession.trial()) {
            pending = value;
            layout |= layoutChanged;
            group |= groupChanged;
        } else {
            String id = PluginSession.id();
            SharedPreferences store = prefs(context, id);
            if (id.isEmpty()) value.save(store);
            else value.save(store, layoutChanged, groupChanged);
        }
    }

    public static void finish(Context context, String kept) {
        if (pending != null && !kept.isEmpty()) pending.save(prefs(context, kept), layout, group);
        pending = null;
        layout = group = false;
    }
}
