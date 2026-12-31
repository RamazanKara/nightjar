package com.limelight.preferences;

import android.content.Context;

import com.limelight.R;
import com.limelight.nvstream.http.HostCapabilities;

/**
 * What the profile in use sets at the rows of Video (nightjar#525). The rows keep the main settings' values, which is
 * what a change there changes; the note says the value the next stream takes instead and where to change it.
 */
final class ProfileNotes {
    private final Context context;
    private final PreferenceConfiguration config;

    private ProfileNotes(Context context, PreferenceConfiguration config) {
        this.context = context;
        this.config = config;
    }

    /** Null while the next stream uses no profile. */
    static ProfileNotes of(Context context) {
        if (StreamProfiles.load(context).names.isEmpty()) return null;
        // The page is for all PCs and games: their own values are on their own pages.
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context, null, HostCapabilities.UNKNOWN,
                null, 0, null);
        return config.layers.profileName == null ? null : new ProfileNotes(context, config);
    }

    /** The note at the setting {@code key}, or null when the profile leaves it to the main settings. */
    String at(String key) {
        if (key == null) return null;
        switch (key) {
            case SettingsCatalogGen.RESOLUTION_PREF_STRING:
                return note(HostStreamProfile.Field.RESOLUTION, config.width + " × " + config.height);
            case SettingsCatalogGen.FPS_PREF_STRING:
                return note(HostStreamProfile.Field.REFRESH, HostStreamProfile.formatRefreshRate(
                        HostStreamProfileSummary.refreshRate(config)) + " " + context.getString(R.string.fps_suffix_fps));
            case SettingsCatalogGen.BITRATE_PREF_STRING:
                return note(HostStreamProfile.Field.BITRATE, HostStreamProfile.formatBitrateMbps(config.bitrate) + " Mbps");
            case SettingsCatalogGen.VIDEO_FORMAT_PREF_STRING:
                return note(HostStreamProfile.Field.CODEC,
                        context.getResources().getStringArray(R.array.host_profile_codecs)[config.videoFormat.ordinal()]);
            case SettingsCatalogGen.ENABLE_HDR_PREF_STRING:
                return note(HostStreamProfile.Field.HDR,
                        context.getString(config.enableHdr ? R.string.host_profile_on : R.string.host_profile_off));
            default:
                return null;
        }
    }

    private String note(HostStreamProfile.Field field, String value) {
        if (config.layers.source(field) != StreamLayers.Source.PROFILE) return null;
        return context.getString(R.string.profiles_row_uses, config.layers.profileName, value);
    }
}
