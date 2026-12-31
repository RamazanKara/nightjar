package com.limelight.preferences;

import android.content.Context;

import com.limelight.AppView;
import com.limelight.binding.input.TouchLayout;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * Where this device keeps what a player set for one PC or for a game of it, beside the PC list itself. A PC with an
 * entry here is in use, paired or not, so the clean-up of the list keeps it (nightjar#531).
 */
public final class OwnPcSettings {
    /** Stores by PC: each key holds the PC's ID, alone or with a game's. */
    private static final String[] STORES = {
            HostStreamProfile.PREFERENCES, HostDisplayChoice.PREFERENCES, AutoBitrateChoice.PC_STORE,
            AutoBitrateChoice.RETIRED_STORES[0], AutoBitrateChoice.RETIRED_STORES[1],
            ControllerMapLayers.PREFERENCES, AppStreamSettings.PREFERENCES, AppQuitOnLeave.PREFERENCES,
            TouchLayout.PREFS, AppView.HIDDEN_APPS_PREF_FILENAME,
    };

    private OwnPcSettings() {}

    /** The keys of everything set, for the list to look its PCs' IDs up in. */
    public static String[] keys(Context context) {
        List<String> keys = new ArrayList<>();
        for (String store : STORES) {
            for (Map.Entry<String, ?> entry : context.getSharedPreferences(store, Context.MODE_PRIVATE).getAll().entrySet()) {
                // A game's reset leaves an empty value.
                if (!"".equals(entry.getValue())) keys.add(entry.getKey());
            }
        }
        return keys.toArray(new String[0]);
    }
}
