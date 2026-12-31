package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.media.MediaCodecInfo;
import android.os.Build;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.preference.SwitchPreference;
import android.util.DisplayMetrics;
import android.util.Range;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.WindowInsets;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.audio.Surround714;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.HdrPolicy;
import com.limelight.binding.video.MediaCodecHelper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Display mode, cutout, decoder capability, frame rate, audio channel, VRR, HDR, and bitrate
 * helpers for {@link StreamSettings.SettingsFragment}.
 */
final class StreamSettingsDisplayOptions {
    private StreamSettingsDisplayOptions() { }

    /** Display-mode, cutout, HDR, and audio capabilities cached at Activity scope per display/panel geometry. */
    static final class DisplayCapabilities {
        final int displayId;
        final int pixelCount;
        final String panelResolution;
        final int maxSupportedResW;
        final float maxSupportedFps;
        final int cutoutWidth;
        final int cutoutHeight;
        final List<int[]> modeSizes;
        final boolean foundHdr10;
        final boolean hasDolbyVision;
        final boolean hasHdr10Plus;
        final boolean surround714Playable;

        DisplayCapabilities(int displayId, int pixelCount, String panelResolution, int maxSupportedResW,
                            float maxSupportedFps, int cutoutWidth, int cutoutHeight, List<int[]> modeSizes,
                            boolean foundHdr10, boolean hasDolbyVision, boolean hasHdr10Plus,
                            boolean surround714Playable) {
            this.displayId = displayId;
            this.pixelCount = pixelCount;
            this.panelResolution = panelResolution;
            this.maxSupportedResW = maxSupportedResW;
            this.maxSupportedFps = maxSupportedFps;
            this.cutoutWidth = cutoutWidth;
            this.cutoutHeight = cutoutHeight;
            this.modeSizes = modeSizes;
            this.foundHdr10 = foundHdr10;
            this.hasDolbyVision = hasDolbyVision;
            this.hasHdr10Plus = hasHdr10Plus;
            this.surround714Playable = surround714Playable;
        }
    }

    private static DisplayCapabilities probeDisplayCapabilities(Activity activity) {
        Display display = PreferenceConfiguration.activeDisplay(activity);
        if (display == null) display = activity.getWindowManager().getDefaultDisplay();
        int displayId = display != null ? display.getDisplayId() : Display.INVALID_DISPLAY;
        Display.Mode activeMode = display != null ? display.getMode() : null;
        int pixelCount = activeMode != null ? activeMode.getPhysicalWidth() * activeMode.getPhysicalHeight() : 0;

        float maxSupportedFps = display != null ? display.getRefreshRate() : 60f;
        int maxSupportedResW = 0;
        int cutoutWidth = 0;
        int cutoutHeight = 0;
        if (display != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            DisplayCutout cutout;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                cutout = display.getCutout();
            } else {
                WindowInsets insets = activity.getWindow().getDecorView().getRootWindowInsets();
                cutout = insets == null ? null : insets.getDisplayCutout();
            }
            if (cutout != null) {
                int widthInsets = cutout.getSafeInsetLeft() + cutout.getSafeInsetRight();
                int heightInsets = cutout.getSafeInsetBottom() + cutout.getSafeInsetTop();
                if (widthInsets != 0 || heightInsets != 0) {
                    DisplayMetrics metrics = new DisplayMetrics();
                    display.getRealMetrics(metrics);
                    cutoutWidth = Math.max(metrics.widthPixels - widthInsets, metrics.heightPixels - heightInsets);
                    cutoutHeight = Math.min(metrics.widthPixels - widthInsets, metrics.heightPixels - heightInsets);
                }
            }
        }

        Display.Mode[] supportedModes = display != null ? display.getSupportedModes() : new Display.Mode[0];
        List<int[]> modeSizes = new ArrayList<>(supportedModes.length);
        int[][] rawModes = new int[supportedModes.length][];
        for (int i = 0; i < supportedModes.length; i++) {
            Display.Mode candidate = supportedModes[i];
            int pw = candidate.getPhysicalWidth();
            int ph = candidate.getPhysicalHeight();
            rawModes[i] = new int[] {pw, ph};
            int width = Math.max(pw, ph);
            int height = Math.min(pw, ph);
            modeSizes.add(new int[] {width, height});

            if ((width >= 3840 || height >= 2160) && maxSupportedResW < 3840) {
                maxSupportedResW = 3840;
            } else if ((width >= 2560 || height >= 1440) && maxSupportedResW < 2560) {
                maxSupportedResW = 2560;
            } else if ((width >= 1920 || height >= 1080) && maxSupportedResW < 1920) {
                maxSupportedResW = 1920;
            }
            if (candidate.getRefreshRate() > maxSupportedFps) {
                maxSupportedFps = candidate.getRefreshRate();
            }
        }

        String panel = null;
        if (display != null) {
            android.graphics.Point real = new android.graphics.Point();
            display.getRealSize(real);
            int[] size = PreferenceResolution.panelSize(real.x, real.y, rawModes);
            if (size != null && size[0] > 0 && size[1] > 0) {
                panel = Math.max(size[0], size[1]) + "x" + Math.min(size[0], size[1]);
            }
        }

        int[] hdrTypes = display != null ? HdrPolicy.displayHdrTypes(display) : null;
        boolean foundHdr10 = display != null && HdrPolicy.offersHdr10(display);
        boolean hasDolbyVision = foundHdr10 && HdrPolicy.hasDolbyVision(hdrTypes);
        boolean surround714Playable = Surround714.playable(activity);
        return new DisplayCapabilities(displayId, pixelCount, panel, maxSupportedResW, maxSupportedFps,
                cutoutWidth, cutoutHeight, modeSizes, foundHdr10, hasDolbyVision, HdrPolicy.hasHdr10Plus(hdrTypes), surround714Playable);
    }

    /** Lists "HDR10+ (adds delay)" only where that is so. Asking the decoder can take a while, so not on this thread. */
    private static void offerHdr10Plus(StreamSettingsFragment fragment, Activity activity, boolean screenHasHdr10Plus) {
        ListPreference formats = (ListPreference) fragment.findPreference(HdrFormatChoice.PREF_KEY);
        CharSequence[] names = formats.getEntries();
        CharSequence[] values = formats.getEntryValues();
        removeValue(fragment, HdrFormatChoice.PREF_KEY, HdrFormatChoice.HDR10_PLUS.value, () -> { });
        if (!screenHasHdr10Plus) return;
        new Thread(() -> {
            if (!MediaCodecHelper.hdr10PlusAddsDelay()) return;
            activity.runOnUiThread(() -> {
                formats.setEntries(names);
                formats.setEntryValues(values);
            });
        }, "HDR10+ decoder probe").start();
    }

    static void configureDisplayAndMediaCapabilities(StreamSettingsFragment fragment, SwitchPreference hdr) {
        Activity activity = fragment.getActivity();
        boolean television = activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TELEVISION);
        StreamSettingsNavigation nav = activity instanceof StreamSettings ? ((StreamSettings) activity).nav : null;
        DisplayCapabilities caps = nav != null ? nav.displayCapabilities : null;
        if (caps == null) {
            caps = probeDisplayCapabilities(activity);
            if (nav != null) {
                nav.displayCapabilities = caps;
            }
        }

        int maxSupportedResW = caps.maxSupportedResW;
        float maxSupportedFps = caps.maxSupportedFps;
        String panel = caps.panelResolution;

        applyResolutionAndFpsOptions(fragment, caps, television, false);

        // 7.1.4 only where this device plays it. A 7.1.4 choice made on another route (spatial
        // headphones) stays picked; the stream asks for 7.1 while it isn't playable.
        ListPreference audioConfig = (ListPreference) fragment.findPreference(PreferenceConfiguration.AUDIO_CONFIG_PREF_STRING);
        if (audioConfig != null && !PreferenceConfiguration.AUDIO_CONFIG_714.equals(audioConfig.getValue())
                && !caps.surround714Playable) {
            LimeLog.info("Excluding 7.1.4 audio: no output plays 12 channels");
            removeValue(fragment, PreferenceConfiguration.AUDIO_CONFIG_PREF_STRING, PreferenceConfiguration.AUDIO_CONFIG_714, () -> { });
        }

        // Variable refresh rate is gated by vrrOffered: where it is false it can't be turned on, and a
        // choice saved before reads as off (PreferenceConfiguration and SettingRules do the same).
        // The row shows off without saving that, so the choice returns on a newer Android.
        Preference vrr = fragment.findPreference(PreferenceConfiguration.VRR_PREF_STRING);
        if (vrr != null && !DisplayFrameRatePolicy.vrrOffered(activity)) {
            LimeLog.info("Hiding variable refresh rate: not offered");
            vrr.setPersistent(false);
            fragment.removeSetting(PreferenceConfiguration.VRR_PREF_STRING);
        }

        // We must now ensure our display is compatible with HDR10 (the capabilities are
        // null on some devices, e.g. Lenovo Mirage Solo, Android 8.0)
        boolean foundHdr10 = caps.foundHdr10;

        if (!foundHdr10) {
            LimeLog.info("Excluding HDR toggle based on display capabilities");
            fragment.removeSetting("checkbox_enable_hdr");
            fragment.removeSetting(HdrFormatChoice.PREF_KEY);
            fragment.removeSetting(PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING);
            fragment.removeSetting(PreferenceConfiguration.HDR_WINDOW_COLOR_MODE_PREF_STRING);
        } else if (PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr()) {
            LimeLog.info("Disabling HDR toggle on old broken SHIELD TV firmware");
            hdr.setEnabled(false);
            hdr.setChecked(false);
            hdr.setSummary(R.string.summary_hdr_shield_firmware_update);
        }

        if (foundHdr10) {
            // A stored choice stays, listed: No Dolby Vision counts again on a Dolby Vision screen.
            String stored = ((ListPreference) fragment.findPreference(HdrFormatChoice.PREF_KEY)).getValue();
            if (!caps.hasDolbyVision && !HdrFormatChoice.NO_DOLBY_VISION.value.equals(stored)) {
                removeValue(fragment, HdrFormatChoice.PREF_KEY, HdrFormatChoice.NO_DOLBY_VISION.value, () -> { });
            }
            if (!HdrFormatChoice.HDR10_PLUS.value.equals(stored)) offerHdr10Plus(fragment, activity, caps.hasHdr10Plus);
        }

        // Add a listener to the FPS and resolution preference
        // so the bitrate can be auto-adjusted
        fragment.findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING).setOnPreferenceChangeListener(new Preference.OnPreferenceChangeListener() {
            @Override
            public boolean onPreferenceChange(Preference preference, Object newValue) {
                SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                String valueStr = (String) newValue;
                String currentPanel = panel != null ? panel : PreferenceConfiguration.nativeResolution(fragment.getActivity());

                // Picking this screen's native size keeps following the screen; any other size stays fixed.
                prefs.edit().putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING,
                        !((ResolutionPreference) preference).isChoosingCustomResolution() &&
                                valueStr.equals(currentPanel)).apply();

                // Write the new bitrate value
                resetBitrateToDefault(prefs, valueStr, null);

                // Allow the original preference change to take place
                return true;
            }
        });
        fragment.findPreference(PreferenceConfiguration.FPS_PREF_STRING).setOnPreferenceChangeListener(new Preference.OnPreferenceChangeListener() {
            @Override
            public boolean onPreferenceChange(Preference preference, Object newValue) {
                SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                String valueStr = (String) newValue;

                // Write the new bitrate value
                resetBitrateToDefault(prefs, null, valueStr);

                // Allow the original preference change to take place
                return true;
            }
        });
    }

    /** Rebuilds resolution and frame rate picker options in-memory using Activity-cached display/decoder capabilities. */
    static void refreshDynamicOptions(StreamSettingsFragment fragment) {
        Activity activity = fragment.getActivity();
        if (activity == null) return;
        boolean television = activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TELEVISION);
        StreamSettingsNavigation nav = activity instanceof StreamSettings ? ((StreamSettings) activity).nav : null;
        DisplayCapabilities caps = nav != null ? nav.displayCapabilities : null;
        if (caps == null) {
            caps = probeDisplayCapabilities(activity);
            if (nav != null) {
                nav.displayCapabilities = caps;
            }
        }
        applyResolutionAndFpsOptions(fragment, caps, television, true);
    }

    private static void applyResolutionAndFpsOptions(StreamSettingsFragment fragment, DisplayCapabilities caps,
                                                     boolean television, boolean refreshing) {
        Activity activity = fragment.getActivity();
        if (activity == null) return;
        StreamSettingsNavigation nav = activity instanceof StreamSettings ? ((StreamSettings) activity).nav : null;
        String panel = caps.panelResolution;
        int maxSupportedResW = caps.maxSupportedResW;
        float maxSupportedFps = caps.maxSupportedFps;

        ResolutionPreference resPref = (ResolutionPreference) fragment.findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING);
        if (refreshing && resPref != null && fragment.baseResolutionEntries != null && fragment.baseResolutionEntryValues != null) {
            resPref.setEntries(fragment.baseResolutionEntries.clone());
            resPref.setEntryValues(fragment.baseResolutionEntryValues.clone());
        }
        FpsPreference fpsPref = (FpsPreference) fragment.findPreference(PreferenceConfiguration.FPS_PREF_STRING);
        if (refreshing && fpsPref != null && fragment.baseFpsEntries != null && fragment.baseFpsEntryValues != null) {
            fpsPref.setEntries(fragment.baseFpsEntries.clone());
            fpsPref.setEntryValues(fragment.baseFpsEntryValues.clone());
        }

        if (caps.cutoutWidth > 0 && caps.cutoutHeight > 0) {
            addNativeResolutionEntries(fragment, caps.cutoutWidth, caps.cutoutHeight, true, panel);
        }
        for (int[] size : caps.modeSizes) {
            int width = size[0];
            int height = size[1];
            if (!television || (width > 3840 || height > 2160)) {
                addNativeResolutionEntries(fragment, width, height, false, panel);
            }
        }
        if (!television || (panel != null && PreferenceConfiguration.getWidthFromResolutionString(panel) > 3840)) {
            ResolutionSteps.addTo(activity, resPref, panel);
        }

        final int displayResW = maxSupportedResW;
        final Context appContext = activity.getApplicationContext();
        final StreamSettings.SettingsFragment.DecoderWidthProbe probe = StreamSettings.SettingsFragment.decoderWidthProbe;
        Integer cachedDecoderResW = nav != null ? nav.cachedDecoderWidth(probe) : null;
        if (cachedDecoderResW != null) {
            removeUndecodableResolutions(fragment, Math.max(displayResW, cachedDecoderResW));
        } else if (!refreshing || fragment.decoderProbe == null) {
            fragment.decoderProbe = new Thread(() -> {
                int decoderResW;
                try {
                    decoderResW = probe.probe(appContext);
                } catch (RuntimeException e) {
                    LimeLog.warning("Decoder resolution probe failed: " + e.getMessage());
                    return;
                }
                if (nav != null) {
                    nav.cacheDecoderWidth(probe, decoderResW);
                }
                activity.runOnUiThread(() -> {
                    if (fragment.isAdded() && fragment.getActivity() == activity && !activity.isFinishing()) {
                        removeUndecodableResolutions(fragment, Math.max(displayResW, decoderResW));
                    }
                });
            }, "Decoder resolution probe");
            fragment.decoderProbe.start();
        }
        if (resPref != null) {
            resPref.ensureSelectedResolutionEntry();
            if (SettingDevices.of(activity).folds()) {
                resPref.setDialogMessage(activity.getString(R.string.summary_resolution_list) + "\n\n"
                        + activity.getString(R.string.resolution_foldable_help));
            }
        }
        sortResolutionEntries(fragment, !television, panel);

        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        if (!prefs.getBoolean(PreferenceConfiguration.UNLOCK_FPS_STRING, PreferenceConfiguration.DEFAULT_UNLOCK_FPS)) {
            if (maxSupportedFps < 118) {
                removeValue(fragment, PreferenceConfiguration.FPS_PREF_STRING, "120", new Runnable() {
                    @Override
                    public void run() {
                        SharedPreferences p = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                        setValue(fragment, PreferenceConfiguration.FPS_PREF_STRING, "90");
                        resetBitrateToDefault(p, null, null);
                    }
                });
            }
            if (maxSupportedFps < 88) {
                removeValue(fragment, PreferenceConfiguration.FPS_PREF_STRING, "90", new Runnable() {
                    @Override
                    public void run() {
                        SharedPreferences p = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                        setValue(fragment, PreferenceConfiguration.FPS_PREF_STRING, "60");
                        resetBitrateToDefault(p, null, null);
                    }
                });
            }
        }
        addNativeFrameRateEntry(fragment, maxSupportedFps);
        if (fpsPref != null) {
            fpsPref.ensureSelectedFpsEntry();
        }
    }

    static void setValue(StreamSettingsFragment fragment, String preferenceKey, String value) {
        ListPreference pref = (ListPreference) fragment.findPreference(preferenceKey);
        pref.setValue(value);
    }

    static void appendPreferenceEntry(ListPreference pref, String newEntryName, String newEntryValue) {
        CharSequence[] newEntries = Arrays.copyOf(pref.getEntries(), pref.getEntries().length + 1);
        CharSequence[] newValues = Arrays.copyOf(pref.getEntryValues(), pref.getEntryValues().length + 1);

        // Add the new option
        newEntries[newEntries.length - 1] = newEntryName;
        newValues[newValues.length - 1] = newEntryValue;

        pref.setEntries(newEntries);
        pref.setEntryValues(newValues);
    }

    // A size taken from this screen: the panel itself, or the area beside its camera cutout.
    static void addNativeResolutionEntry(StreamSettingsFragment fragment, int nativeWidth, int nativeHeight,
            boolean avoidsCutout, boolean portrait, String panel) {
        ListPreference pref = (ListPreference) fragment.findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING);
        String newValue = nativeWidth + "x" + nativeHeight;

        // Check if the native resolution is already present
        for (CharSequence value : pref.getEntryValues()) {
            if (newValue.equals(value.toString())) {
                // It is present in the default list, so don't add it again
                return;
            }
        }

        String size = nativeWidth + " × " + nativeHeight;
        String landscape = Math.max(nativeWidth, nativeHeight) + "x" + Math.min(nativeWidth, nativeHeight);
        String newName;
        if (avoidsCutout) {
            newName = fragment.getString(portrait ? R.string.resolution_screen_cutout_portrait : R.string.resolution_screen_cutout, size);
        } else if (panel == null || panel.equals(landscape)) {
            newName = fragment.getString(portrait ? R.string.resolution_screen_portrait : R.string.resolution_screen, size);
        } else {
            // Another mode the panel can switch to
            newName = size;
        }
        appendPreferenceEntry(pref, newName, newValue);
    }

    static void addNativeResolutionEntries(StreamSettingsFragment fragment, int nativeWidth, int nativeHeight,
            boolean avoidsCutout, String panel) {
        if (PreferenceConfiguration.isSquarishScreen(nativeWidth, nativeHeight)) {
            addNativeResolutionEntry(fragment, nativeHeight, nativeWidth, avoidsCutout, true, panel);
        }
        addNativeResolutionEntry(fragment, nativeWidth, nativeHeight, avoidsCutout, false, panel);
    }

    // Fixed sizes larger than the panel would only be scaled down again; they stay listed while chosen.
    static boolean fitsPanel(String size, String panel) {
        if (panel == null) return true;
        return PreferenceConfiguration.getWidthFromResolutionString(size) <= PreferenceConfiguration.getWidthFromResolutionString(panel) &&
                PreferenceConfiguration.getHeightFromResolutionString(size) <= PreferenceConfiguration.getHeightFromResolutionString(panel);
    }

    // Largest first, so this screen's own size leads the list.
    static void sortResolutionEntries(StreamSettingsFragment fragment, boolean hideLargerThanPanel, String panel) {
        ListPreference pref = (ListPreference) fragment.findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING);
        List<String[]> entries = new ArrayList<>();
        List<CharSequence> presets = Arrays.asList(fragment.getResources().getStringArray(R.array.resolution_values));
        for (int i = 0; i < pref.getEntryValues().length; i++) {
            String value = pref.getEntryValues()[i].toString();
            if (hideLargerThanPanel && presets.contains(value) && !fitsPanel(value, panel) && !value.equals(pref.getValue())) {
                continue;
            }
            entries.add(new String[] {pref.getEntries()[i].toString(), value});
        }
        java.util.Collections.sort(entries, (a, b) -> Long.compare(pixels(b[1]), pixels(a[1])));
        CharSequence[] names = new CharSequence[entries.size()];
        CharSequence[] values = new CharSequence[entries.size()];
        for (int i = 0; i < entries.size(); i++) {
            names[i] = entries.get(i)[0];
            values[i] = entries.get(i)[1];
        }
        pref.setEntries(names);
        pref.setEntryValues(values);
    }

    private static long pixels(String size) {
        return (long) PreferenceConfiguration.getWidthFromResolutionString(size) *
                PreferenceConfiguration.getHeightFromResolutionString(size);
    }

    static void addNativeFrameRateEntry(StreamSettingsFragment fragment, float framerate) {
        int frameRateRounded = Math.round(framerate);
        if (frameRateRounded == 0) {
            return;
        }

        ListPreference pref = (ListPreference) fragment.findPreference(PreferenceConfiguration.FPS_PREF_STRING);
        String fpsValue = Integer.toString(frameRateRounded);

        // Check if the native frame rate is already present
        for (CharSequence value : pref.getEntryValues()) {
            if (fpsValue.equals(value.toString())) {
                // It is present in the default list, so don't add it again
                return;
            }
        }

        appendPreferenceEntry(pref, fragment.getString(R.string.fps_screen, frameRateRounded), fpsValue);
    }

    static void labelEntry(ListPreference pref, String value, String label) {
        CharSequence[] entries = pref.getEntries().clone();
        for (int i = 0; i < entries.length; i++) {
            if (value.equals(pref.getEntryValues()[i].toString())) entries[i] = entries[i] + " · " + label;
        }
        pref.setEntries(entries);
    }

    static void removeValue(StreamSettingsFragment fragment, String preferenceKey, String value, Runnable onMatched) {
        int matchingCount = 0;

        ListPreference pref = (ListPreference) fragment.findPreference(preferenceKey);

        // Explicit dimensions stay fixed even when they match a preset outside the reported
        // decoder range. Custom dimensions already allow the same sizes; don't reset them here.
        if (PreferenceConfiguration.RESOLUTION_PREF_STRING.equals(preferenceKey) && value.equals(pref.getValue())) {
            return;
        }

        // Count the number of matching entries we'll be removing
        for (CharSequence seq : pref.getEntryValues()) {
            if (seq.toString().equalsIgnoreCase(value)) {
                matchingCount++;
            }
        }

        // Create the new arrays
        CharSequence[] entries = new CharSequence[pref.getEntries().length - matchingCount];
        CharSequence[] entryValues = new CharSequence[pref.getEntryValues().length - matchingCount];
        int outIndex = 0;
        for (int i = 0; i < pref.getEntryValues().length; i++) {
            if (pref.getEntryValues()[i].toString().equalsIgnoreCase(value)) {
                // Skip matching values
                continue;
            }

            entries[outIndex] = pref.getEntries()[i];
            entryValues[outIndex] = pref.getEntryValues()[i];
            outIndex++;
        }

        if (pref.getValue().equalsIgnoreCase(value)) {
            onMatched.run();
        }

        // Update the preference with the new list
        pref.setEntries(entries);
        pref.setEntryValues(entryValues);
    }

    // Drops the fixed sizes above the largest width the display or the decoders take.
    static void removeUndecodableResolutions(StreamSettingsFragment fragment, int maxSupportedResW) {
        LimeLog.info("Maximum resolution slot: " + maxSupportedResW);
        if (maxSupportedResW == 0) {
            return;
        }
        if (maxSupportedResW < 3840) {
            // 4K is unsupported
            removeValue(fragment, PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_4K, new Runnable() {
                @Override
                public void run() {
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                    setValue(fragment, PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_1440P);
                    resetBitrateToDefault(prefs, null, null);
                }
            });
        }
        if (maxSupportedResW < 2560) {
            // 1440p is unsupported
            removeValue(fragment, PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_1440P, new Runnable() {
                @Override
                public void run() {
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                    setValue(fragment, PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_1080P);
                    resetBitrateToDefault(prefs, null, null);
                }
            });
        }
        if (maxSupportedResW < 1920) {
            // 1080p is unsupported
            removeValue(fragment, PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_1080P, new Runnable() {
                @Override
                public void run() {
                    SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(fragment.getActivity());
                    setValue(fragment, PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.RES_720P);
                    resetBitrateToDefault(prefs, null, null);
                }
            });
        }
        // Never remove 720p
    }

    // The widest fixed size the AVC or HEVC decoder takes, or 0 when neither tells.
    static int probeDecoderWidths(Context context) {
        // This must be called to do runtime initialization before calling functions that evaluate
        // decoder lists.
        MediaCodecHelper.initialize(context, GlPreferences.readPreferences(context).glRenderer);
        return Math.max(
                decoderWidthSlot(MediaCodecHelper.findProbableSafeDecoder("video/avc", -1), "video/avc", "AVC"),
                decoderWidthSlot(MediaCodecHelper.findProbableSafeDecoder("video/hevc", -1), "video/hevc", "HEVC"));
    }

    private static int decoderWidthSlot(MediaCodecInfo decoder, String mime, String label) {
        if (decoder == null) {
            return 0;
        }
        Range<Integer> widths = decoder.getCapabilitiesForType(mime).getVideoCapabilities().getSupportedWidths();
        LimeLog.info(label + " supported width range: " + widths.getLower() + " - " + widths.getUpper());

        // If 720p is not reported as supported, ignore all results from this API
        if (!widths.contains(1280)) {
            return 0;
        }
        if (widths.contains(3840)) {
            return 3840;
        }
        return widths.contains(1920) ? 1920 : 1280;
    }

    static void resetBitrateToDefault(SharedPreferences prefs, String res, String fps) {
        resetBitrateToDefault(prefs, res, fps, null);
    }

    static void resetBitrateToDefault(SharedPreferences prefs, String res, String fps, String codec) {
        // A bitrate the user picked stays; a default one follows the new resolution, frame rate
        // and codec (PyroWave has its own).
        if (PreferenceConfiguration.isBitrateUserSet(prefs)) {
            return;
        }
        prefs.edit()
                .putInt(PreferenceConfiguration.BITRATE_PREF_STRING,
                        PreferenceConfiguration.getShownDefaultBitrate(prefs, res, fps, codec))
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, false)
                .apply();
    }
}
