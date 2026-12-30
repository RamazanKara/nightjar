package com.limelight.preferences;

import android.content.Context;
import android.view.Display;

import com.limelight.R;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.nvstream.http.HostCapabilities;

/**
 * What the Screen row of Quick settings says: the size and rate the next stream asks for, read the way a stream start
 * reads them (nightjar#522). It says Custom where they are not this screen's own.
 */
final class ScreenRow {
    private ScreenRow() { }

    /** Null when Android names no screen. */
    static String value(Context context) {
        Display display = PreferenceConfiguration.activeDisplay(context);
        String screen = PreferenceConfiguration.nativeResolution(display);
        if (screen == null) return null;
        // The page is for all PCs and games: their own values are on their own pages.
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context, null, HostCapabilities.UNKNOWN,
                null, 0, null);
        int chosenRate = config.fps;
        StreamRate.apply(config, display, chosenRate);
        // A rate nobody chose is no choice of the player's, even on another screen than the one it was set for.
        boolean ownRate = config.vrr || TipSettings.followsFrameRate(context, config)
                || chosenRate == DisplayFrameRatePolicy.streamFrameRate(DisplayFrameRatePolicy.maxRefreshRate(display));
        boolean ownSize = config.resolutionFollowsScreen
                || screen.equals(PreferenceConfiguration.getResolutionText(config.width, config.height));
        if (ownSize && ownRate) {
            return context.getString(R.string.simple_screen_value, config.width, config.height, config.fps);
        }
        String value = context.getString(R.string.settings_joined, context.getString(R.string.settings_custom),
                context.getString(R.string.native_info_resolution_value, config.width, config.height, config.fps));
        // Video holds other values than these where a profile sets them.
        boolean fromProfile = config.layers.source(HostStreamProfile.Field.RESOLUTION) == StreamLayers.Source.PROFILE
                || config.layers.source(HostStreamProfile.Field.REFRESH) == StreamLayers.Source.PROFILE;
        return fromProfile
                ? context.getString(R.string.settings_joined, value, StreamLayersText.profile(context, config.layers)) : value;
    }
}
