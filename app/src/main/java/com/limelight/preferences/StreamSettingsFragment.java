package com.limelight.preferences;

import android.Manifest;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceFragment;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.preference.SwitchPreference;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ListView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;
import androidx.lifecycle.Observer;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.computers.PrivateNetworks;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Base preference fragment for {@link StreamSettings} sections and search results, coordinating
 * visibility rules, folding, live summaries, and fragment lifecycle. Subclassed by
 * {@link StreamSettings.SettingsFragment} to preserve the nested fragment class name.
 */
public abstract class StreamSettingsFragment extends PreferenceFragment {
    static final String ARG_SECTION = "section";
    static final int MIC_PERMISSION_REQUEST = 2;

    final Map<PreferenceCategory, List<Preference>> searchCategories = new LinkedHashMap<>();
    final Map<String, Preference> allPreferences = new HashMap<>();
    /** The category each setting belongs to, so a setting taken out of it can go back to its place. */
    final Map<String, PreferenceGroup> homes = new HashMap<>();
    private final Map<String, Integer> orders = new HashMap<>();
    private List<PreferenceCategory> essentialGroups;
    /** Unavailable features are absent from browsing, search and Customized. */
    final Set<String> hidden = new HashSet<>();
    /** The key of the group that holds the rows of the chosen part of the controller. */
    static final String PART_GROUP = "controller_part";
    private static final String[] TUNED_ON_CARD = {"seekbar_deadzone", "seekbar_stick_outer_deadzone", "seekbar_trigger_deadzone"};
    /** Settings behind Customize or their section's More row while it is closed: out of the list, still found by search. */
    final Set<String> folded = new HashSet<>();
    /**
     * Inactive rows and automatic compatibility controls at their defaults leave the list and its More
     * count, found by search with the reason.
     */
    final Set<String> idle = new HashSet<>();
    /** Inactive rows share their reason and parent across browsing, search and Customized. */
    final Map<String, SettingRules.Block> blocked = new HashMap<>();
    /** Each section's main rows (settings_tiers.xml), read once. */
    private final Map<String, Set<String>> mainKeys = new HashMap<>();
    // Explanations that search matches besides the visible title and value
    final Map<String, CharSequence> descriptions = new HashMap<>();
    // A row's regular summary can differ from its dialog text or be empty.
    final Map<String, CharSequence> originalSummaries = new HashMap<>();
    int displayedResultCount;
    int codecSummaryGeneration;
    Thread decoderProbe;
    boolean dualSenseConsentShowing;
    boolean searchSummariesStale = true;
    private boolean initialized;
    private boolean initialStateApplied;
    private com.limelight.binding.audio.MicProcessing.Availability micEffects;
    private com.limelight.ui.ControllerStudioCardView studioCard;
    private boolean studioCardAdded;
    /** The rows of the chosen part of the controller, right below the card. */
    private PreferenceCategory partGroup;
    private AlertDialog recommendedReset;
    CharSequence[] baseResolutionEntries;
    CharSequence[] baseResolutionEntryValues;
    CharSequence[] baseFpsEntries;
    CharSequence[] baseFpsEntryValues;

    /** Attaching or removing a mouse, keyboard or touchpad shows or hides their rows at once. */
    private final android.hardware.input.InputManager.InputDeviceListener deviceListener =
            new android.hardware.input.InputManager.InputDeviceListener() {
                @Override public void onInputDeviceAdded(int deviceId) {
                    if (studioCard != null) studioCard.refreshRumbleButtonState();
                    devicesChanged();
                }
                @Override public void onInputDeviceRemoved(int deviceId) {
                    if (studioCard != null) studioCard.deviceRemoved(deviceId);
                    devicesChanged();
                }
                @Override public void onInputDeviceChanged(int deviceId) {
                    if (studioCard != null) studioCard.refreshRumbleButtonState();
                    devicesChanged();
                }
            };

    // The native loader may still be reading memberships when Android restores Settings.
    private final Observer<Boolean> privateNetworksChanged = offered -> {
        if (!setShown("private_networks", offered)) return;
        placeRows();
        if (!((StreamSettings) getActivity()).searchQuery.isEmpty()) filterPreferences();
    };

    private final SharedPreferences.OnSharedPreferenceChangeListener summaryUpdater =
            (prefs, key) -> {
                // Only the VRR keys change what the capability scan reads; a simple choice
                // clears the cache itself (SimpleProfile.apply).
                if (PreferenceConfiguration.VRR_PREF_STRING.equals(key)
                        || SimpleProfile.VRR_OPT_IN.equals(key) || SimpleProfile.VRR_LAST.equals(key)) {
                    SimpleProfile.forgetCapabilities();
                }
                StreamSettings screen = (StreamSettings) getActivity();
                // A row set back to its default while it does nothing or sits behind a closed
                // More fold stays for this visit, so the edit does not lose its row and focus.
                String rowKey = SettingRules.rowKeyFor(key);
                if (screen != null && !idle.contains(rowKey) && !folded.contains(rowKey) &&
                        !SettingRules.changed(screen, rowKey, prefs)) {
                    boolean idleRow = SettingRules.idle(screen, rowKey, prefs, screen.devices());
                    String rowSection = StreamSettings.sectionOfKey(screen, rowKey);
                    boolean foldedRow = rowSection != null && !inPart(rowKey) &&
                            StreamSettings.foldsInSection(screen, rowSection, rowKey) &&
                            !screen.moreOpen.contains(rowSection);
                    if (idleRow || foldedRow) {
                        screen.revealed.add(rowKey);
                    }
                }
                searchSummariesStale = true;
                refreshState();
                if (PreferenceConfiguration.USB_FORWARDING_PREF_STRING.equals(key) ||
                        PreferenceConfiguration.USB_DRIVER_PREF_SRING.equals(key) ||
                        PreferenceConfiguration.USB_SWITCH_PRO_PREF_STRING.equals(key)) {
                    com.limelight.binding.usb.UsbForwarding.syncPersistentPermission(getActivity());
                }
            };

    void devicesChanged() {
        StreamSettings activity = (StreamSettings) getActivity();
        if (!isAdded() || activity == null || activity.isFinishing()) return;
        searchSummariesStale = true;
        refreshState();
        if (!activity.searchQuery.isEmpty()) filterPreferences();
    }

    boolean isInitialized() {
        return initialized;
    }

    /** Swaps the active section or search results on an already-created fragment without re-inflating XML or probing hardware. */
    void switchSectionInPlace(String newSection, boolean refreshOptions) {
        Bundle args = getArguments();
        if (args != null) {
            args.putString(ARG_SECTION, newSection);
        }
        StreamSettings activity = (StreamSettings) getActivity();
        if (activity == null) return;
        // The same list shows another page now.
        activity.listedPage = activity.shownPage();
        if (!SettingsEssentials.SECTION.equals(newSection) || !activity.searchQuery.isEmpty()) dismissRecommendedReset();
        SharedPreferences prefs = getPreferenceManager().getSharedPreferences();
        if (refreshOptions) {
            StreamSettingsDisplayOptions.refreshDynamicOptions(this);
            searchSummariesStale = true;
        }
        if (!activity.searchQuery.isEmpty()) {
            applySettingRules(prefs, false);
            for (PreferenceCategory category : searchCategories.keySet()) {
                StreamSettingsSearchAndSummaries.updateValueSummaries(this, category);
            }
            StreamSettingsSearchAndSummaries.showWhenReasons(this, prefs, null);
            searchSummariesStale = false;
            filterPreferences();
        } else {
            applySettingRules(prefs, false);
            filterPreferences();
            updateSimpleScreenSummary();
            StreamSettingsSearchAndSummaries.updateValueSummaries(this, getPreferenceScreen());
            StreamSettingsSearchAndSummaries.showWhenReasons(this, prefs, getPreferenceScreen());
        }
        applyListNavigationAndFocus(true);
    }

    @Override
    public Preference findPreference(CharSequence key) {
        Preference preference = super.findPreference(key);
        return preference != null ? preference : allPreferences.get(key.toString());
    }

    void filterPreferences() {
        StreamSettingsSearchAndSummaries.filterPreferences(this);
    }

    /** Prepares all preference summaries before building search result entries. */
    void prepareSearchSummaries() {
        if (!searchSummariesStale) return;
        SharedPreferences prefs = getPreferenceManager().getSharedPreferences();
        applySettingRules(prefs);
        for (PreferenceCategory category : searchCategories.keySet()) {
            StreamSettingsSearchAndSummaries.updateValueSummaries(this, category);
        }
        StreamSettingsSearchAndSummaries.showWhenReasons(this, prefs, null);
        searchSummariesStale = false;
    }

    /** Values and summaries follow the stored settings; so do the settings that apply only given the others. */
    void refreshState() {
        // Rules first: a setting that comes back shows the stored value.
        SharedPreferences prefs = getPreferenceManager().getSharedPreferences();
        if (SettingsCustomized.showing((StreamSettings) getActivity())) {
            // Which settings are listed follows the stored ones too.
            searchSummariesStale = true;
            filterPreferences();
            return;
        }
        applySettingRules(prefs);
        StreamSettingsSearchAndSummaries.updateValueSummaries(this, getPreferenceScreen());
        StreamSettingsSearchAndSummaries.showWhenReasons(this, prefs, getPreferenceScreen());
        syncStudioCard();
    }

    /** Whether a row stands with the chosen part of the controller now, instead of in its own group. */
    private boolean inPart(String key) {
        return showsParts() && ((StreamSettings) getActivity()).controllerPart.keys.contains(key);
    }

    /** Made once, with a screen's preference manager as {@link #essentialGroups} are. */
    PreferenceCategory partGroup() {
        if (partGroup == null) {
            partGroup = new PreferenceCategory(getActivity());
            partGroup.setKey(PART_GROUP);
            // Before the section's own groups, which count from 0.
            partGroup.setOrder(-1);
            getPreferenceManager().createPreferenceScreen(getActivity()).addPreference(partGroup);
        }
        return partGroup;
    }

    /** The first row below the card that can be selected, or -1. */
    static int firstRow(ListView list) {
        for (int i = 1; i < list.getCount(); i++) if (list.getAdapter().isEnabled(i)) return i;
        return -1;
    }

    /** From the card to the first row below it, which stays where it is unless it does not fit. */
    private boolean focusBelowCard() {
        ListView list = getView() == null ? null : getView().findViewById(android.R.id.list);
        int first = list == null ? -1 : firstRow(list);
        if (first < 0) return false;
        int most = lowest(list, first);
        View row = list.getChildAt(first - list.getFirstVisiblePosition());
        list.requestFocus();
        list.setSelectionFromTop(first, row == null ? most : Math.min(row.getTop() - list.getListPaddingTop(), most));
        return true;
    }

    /** How far down a row can stand and still show whole. */
    static int lowest(ListView list, int position) {
        int room = list.getHeight() - list.getListPaddingTop() - list.getListPaddingBottom();
        return Math.max(list.getVerticalFadingEdgeLength(), room - rowHeight(list, position));
    }

    /** From the first row below the card up to the chosen part, bringing the card back where it was scrolled away. */
    private boolean focusCard(ListView list) {
        com.limelight.ui.ControllerStudioCardView card = visibleHeader();
        int first = firstRow(list);
        if (card == null || first < 0 || list.getSelectedItemPosition() != first) return false;
        if (card.getParent() == list && card.getBottom() > list.getListPaddingTop() + list.getVerticalFadingEdgeLength()) {
            return card.focusChosenPart();
        }
        list.setSelectionFromTop(first, lowest(list, first));
        androidx.core.view.OneShotPreDrawListener.add(list, card::focusChosenPart);
        return true;
    }

    private com.limelight.ui.ControllerStudioCardView visibleHeader() {
        return studioCardAdded && showsParts() ? studioCard : null;
    }

    /** Whether the Controller page is shown, with the card and the rows of its chosen part. */
    boolean showsParts() {
        if (!(getActivity() instanceof StreamSettings)) return false;
        StreamSettings activity = (StreamSettings) getActivity();
        if (!activity.searchQuery.isEmpty()) return false;
        String raw = getArguments() == null ? null : getArguments().getString(ARG_SECTION);
        return StreamSettings.CONTROLLER_SECTION.equals(raw);
    }

    com.limelight.ui.ControllerStudioCardView visibleStudio() {
        return studioCard != null && isResumed() && studioCard.isShown() ? studioCard : null;
    }

    private com.limelight.ui.ControllerStudioCardView newStudioCard() {
        com.limelight.ui.ControllerStudioCardView card = new com.limelight.ui.ControllerStudioCardView(
                com.limelight.ui.NightjarActivity.launcherContext(getActivity()));
        StreamSettings activity = (StreamSettings) getActivity();
        card.showParts(activity.controllerPart, new com.limelight.ui.ControllerStudioCardView.Parts() {
            @Override public void onPart(com.limelight.ui.ControllerPart part) {
                activity.controllerPart = part;
                refreshState();
            }

            @Override public void onTune(String key, int value, boolean done) {
                SeekBarPreference row = (SeekBarPreference) allPreferences.get(key);
                if (done && row.isEnabled()) row.acceptValue(value);
            }

            @Override public void onStrength(String value) {
                ListPreference vibration = (ListPreference) allPreferences.get(FoldedChoice.VIBRATION.listKey);
                if (!vibration.isEnabled()) return;
                Preference.OnPreferenceChangeListener asked = vibration.getOnPreferenceChangeListener();
                if (asked == null || asked.onPreferenceChange(vibration, value)) vibration.setValue(value);
            }

            @Override public boolean onDown() {
                return focusBelowCard();
            }
        });
        for (String key : TUNED_ON_CARD) {
            ((SeekBarPreference) allPreferences.get(key)).setOnMoved(value -> card.previewSetting(key, value));
        }
        card.setOnTest(() -> startActivity(ControllerTestActivity.testNow(getActivity())));
        card.setActive(isResumed());
        return card;
    }

    void syncStudioCard() {
        boolean visible = showsParts();
        ListView list = getView() == null ? null : getView().findViewById(android.R.id.list);
        if (visible && studioCard == null && list != null && getActivity() != null) {
            studioCard = newStudioCard();
        }
        if (studioCard == null) return;
        if (list != null) {
            if (visible && !studioCardAdded) {
                list.addHeaderView(studioCard, null, false);
                list.setItemsCanFocus(true);
                studioCardAdded = true;
            } else if (!visible && studioCardAdded) {
                studioCard.clearInput();
                list.removeHeaderView(studioCard);
                list.setItemsCanFocus(false);
                studioCardAdded = false;
            }
        }
        if ((studioCard.getVisibility() == View.VISIBLE) != visible) {
            if (!visible) studioCard.clearInput();
            studioCard.setVisibility(visible ? View.VISIBLE : View.GONE);
            studioCard.requestLayout();
        }
        if (visible && getPreferenceManager() != null) {
            com.limelight.ui.ControllerPart part = ((StreamSettings) getActivity()).controllerPart;
            // The card's controls follow their rows, which SettingRules turns off with Controllers.
            studioCard.setTunable(allPreferences.get(TUNED_ON_CARD[0]).isEnabled());
            studioCard.setVibrates(allPreferences.get(FoldedChoice.VIBRATION.listKey).isEnabled());
            studioCard.setPart(part);
            studioCard.syncFromPreferences(getPreferenceManager().getSharedPreferences());
        }
    }

    /** Returns true if the setting's visibility changed. Call placeRows to update the list. */
    boolean setShown(String key, boolean shown) {
        return shown ? hidden.remove(key) : hidden.add(key);
    }

    /**
     * Puts a row into its own category, into its group on Essentials, which shows rows of several sections, or to the chosen part of
     * the controller; or out of all of them.
     */
    private void place(String key, boolean attached, boolean essentials) {
        Preference pref = allPreferences.get(key);
        PreferenceGroup home = homes.get(key);
        if (pref == null || home == null) return;
        int index = SettingsEssentials.KEYS.indexOf(key);
        PreferenceGroup borrowed = index < 0 ? null : essentialGroups().get(SettingsEssentials.groupOf(key));
        PreferenceGroup part = com.limelight.ui.ControllerPart.of(key) == null ? null : partGroup();
        PreferenceGroup target = !attached ? null : essentials ? borrowed : inPart(key) ? part : home;
        if (home != target) home.removePreference(pref);
        if (part != null && part != target) part.removePreference(pref);
        if (borrowed != null && borrowed != target) borrowed.removePreference(pref);
        if (target == null || target.findPreference(key) == pref) return;
        // Rows stand in their order in XML, on Essentials in the order they are listed there.
        pref.setOrder(essentials ? index : part != null && target == part ? com.limelight.ui.ControllerPart.of(key).keys.indexOf(key) : orders.get(key));
        target.addPreference(pref);
    }

    /**
     * The groups of the Essentials page, made once. A row takes its preference manager, which reads and stores its value, from the
     * group it is put into, so the groups get theirs from a screen before they hold any row.
     */
    List<PreferenceCategory> essentialGroups() {
        if (essentialGroups == null) {
            essentialGroups = SettingsEssentials.groups(getActivity());
            PreferenceScreen screen = getPreferenceManager().createPreferenceScreen(getActivity());
            for (PreferenceCategory group : essentialGroups) screen.addPreference(group);
        }
        return essentialGroups;
    }

    /** Hardware exclusions leave search. Inactive choices stay searchable and keep their stored values. */
    void applySettingRules(SharedPreferences prefs) {
        applySettingRules(prefs, true);
    }

    private final com.limelight.binding.input.pad.CoverArea coverArea = new com.limelight.binding.input.pad.CoverArea();

    /** The setting rules and groups only; callers call {@link #refreshState} or summary helpers explicitly. */
    void applySettingRules(SharedPreferences prefs, boolean attachGroups) {
        setShown("cover_controls", coverArea.available());
        Context context = getActivity();
        setShown(SettingsCatalogGen.WAKE_RELAY_PREF_STRING,
                com.limelight.computers.WakeRelayHost.supported(context));
        followCodec(prefs);
        setShown(StreamSettings.SHARP_COLOR_KEY, SettingRules.sharpColorApplies(prefs));
        StreamSettings activity = (StreamSettings) getActivity();
        // Keep even a partial account editable and removable, independently of store lookups.
        com.limelight.console.GameInfoModel.Keys account = com.limelight.console.GameInfo.keys(context);
        boolean igdb = !account.igdbClientId.isEmpty() || !account.igdbClientSecret.isEmpty()
                || activity.revealed.contains(SettingRules.IGDB_ID) || activity.revealed.contains(SettingRules.IGDB_SECRET);
        setShown(SettingRules.IGDB_ID, igdb);
        setShown(SettingRules.IGDB_SECRET, igdb);
        setShown(SettingRules.STEAMGRIDDB, account.art() || activity.revealed.contains(SettingRules.STEAMGRIDDB));
        idle.clear();
        Map<String, ?> snapshot = null;
        blocked.clear();
        for (String key : SettingRules.CONDITIONAL_ROWS) {
            Preference row = allPreferences.get(key);
            if (row == null) continue;
            SettingRules.Block block = SettingRules.blocked(context, key, prefs);
            if (block != null) blocked.put(key, block);
            if (SettingRules.hasParent(key)) row.setEnabled(block == null);
            if (activity.revealed.contains(key) || !SettingRules.idle(context, key, prefs, activity.devices(), block)) {
                continue;
            }
            if (snapshot == null && !SettingRules.IGDB_SECRET.equals(key) && prefs.contains(key)) {
                snapshot = prefs.getAll();
            }
            if (!SettingRules.changed(context, key, prefs, snapshot)) {
                idle.add(key);
            }
        }
        setShown(PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING,
                SettingRules.audioPassthroughApplies(Build.VERSION.SDK_INT));
        StreamSettingsRowBindings.updateEmulatedControllerEntries(this, activity.anyGamepadOverridePc);
        placeRows(attachGroups);
    }

    /**
     * The bitrate goes as far as the stored codec does. A recommended choice stores one past the codec's own list, which would go on
     * showing the one it remembers and could not store that one again.
     */
    private void followCodec(SharedPreferences prefs) {
        String stored = prefs.getString(PreferenceConfiguration.VIDEO_FORMAT_PREF_STRING, PreferenceConfiguration.DEFAULT_VIDEO_FORMAT);
        ListPreference codec = (ListPreference) findPreference(PreferenceConfiguration.VIDEO_FORMAT_PREF_STRING);
        if (!stored.equals(codec.getValue())) {
            codec.setValue(stored);
            StreamSettingsSearchAndSummaries.updateCodecSummary(this, codec, stored, prefs.getBoolean("checkbox_enable_hdr", false));
        }
        ((SeekBarPreference) findPreference(PreferenceConfiguration.BITRATE_PREF_STRING)).setMaxValue(
                StreamConfiguration.maxBitrateKbps("forcepyrowave".equals(stored)));
    }

    void placeRows() {
        placeRows(true);
    }

    /**
     * Puts every row in or out of its group: out while it does not apply, or while its section's More
     * row is closed. Rows come back in XML order, so a setting is attached before the ones that depend on it. Then
     * the More row counts what it holds, and only groups with a row show.
     */
    void placeRows(boolean attachGroups) {
        StreamSettings activity = (StreamSettings) getActivity();
        if (activity == null) return;
        SharedPreferences prefs = getPreferenceManager() != null
                ? getPreferenceManager().getSharedPreferences() : null;
        Map<String, ?> snapshot = null;
        folded.clear();
        Map<String, Integer> foldedCount = new HashMap<>();
        for (Map.Entry<PreferenceCategory, List<Preference>> entry : searchCategories.entrySet()) {
            String rowSection = StreamSettings.sectionOf(entry.getKey().getKey());
            if (rowSection != null && !mainKeys.containsKey(rowSection)) {
                mainKeys.put(rowSection, new HashSet<>(StreamSettings.mainKeys(activity, rowSection)));
            }
            for (Preference pref : entry.getValue()) {
                String key = pref.getKey();
                boolean behindMore = rowSection != null && !key.equals(StreamSettings.MORE_PREFIX + rowSection) &&
                        !mainKeys.get(rowSection).contains(key);
                // Customized (non-default) settings stay surfaced outside the closed "More settings" fold (#422).
                boolean customized = false;
                if (behindMore && prefs != null) {
                    if (snapshot == null && !activity.revealed.contains(key)
                            && !SettingRules.IGDB_SECRET.equals(key) && prefs.contains(key)) {
                        snapshot = prefs.getAll();
                    }
                    customized = surfacedOutsideFold(activity, key, prefs, snapshot);
                }
                boolean inFold = behindMore && !customized && !inPart(key);
                if (inFold && !hidden.contains(key) && !idle.contains(key)) foldedCount.merge(rowSection, 1, Integer::sum);
                if (inFold && !activity.moreOpen.contains(rowSection)) {
                    folded.add(key);
                }
            }
        }
        for (String section : StreamSettings.SECTIONS.keySet()) {
            String key = StreamSettings.MORE_PREFIX + section;
            Preference more = allPreferences.get(key);
            Integer count = foldedCount.get(section);
            // A section whose other rows this device cannot use, or that do not apply now, has nothing to unfold.
            if (count == null) {
                hidden.add(key);
            } else {
                hidden.remove(key);
                if (more != null) {
                    // The page title already names the section: the fold says "More settings", not the section
                    // name again. A FoldPreference tells a screen reader whether it is expanded or collapsed.
                    more.setTitle(R.string.settings_more);
                    if (more instanceof FoldPreference) ((FoldPreference) more).setExpanded(activity.moreOpen.contains(section));
                }
            }
        }
        boolean essentials = SettingsEssentials.showing(activity);
        partGroup().setTitle(activity.controllerPart.title);
        for (Map.Entry<PreferenceCategory, List<Preference>> entry : searchCategories.entrySet()) {
            for (Preference pref : entry.getValue()) {
                String key = pref.getKey();
                if (SettingsPreviews.HDR.equals(key)) {
                    pref.setLayoutResource(essentials ? R.layout.settings_preference : R.layout.settings_preference_preview);
                }
                boolean included = essentials ? SettingsEssentials.KEYS.contains(key) : !folded.contains(key);
                place(key, included && !hidden.contains(key) && !idle.contains(key), essentials);
            }
        }
        if (attachGroups) {
            showGroups();
        }
    }

    /** The section's groups that have a row to show are in the list, in their place; the others are out of it. */
    private void showGroups() {
        String section = StreamSettings.normalizeSection(getArguments() == null ? null : getArguments().getString(ARG_SECTION));
        PreferenceScreen screen = getPreferenceScreen();
        // Customized settings holds rows of its own (SettingsCustomized.fill).
        if (section == null || screen == null || SettingsCustomized.SECTION.equals(section)
                || !((StreamSettings) getActivity()).searchQuery.isEmpty()) return;
        List<Preference> groups = new ArrayList<>();
        if (SettingsEssentials.SECTION.equals(section)) groups.addAll(essentialGroups());
        else {
            if (showsParts()) groups.add(partGroup());
            for (String key : StreamSettings.SECTIONS.get(section)) groups.add(allPreferences.get(key));
        }
        for (Preference group : groups) {
            if (!(group instanceof PreferenceGroup)) continue;
            if (((PreferenceGroup) group).getPreferenceCount() > 0) screen.addPreference(group);
            else screen.removePreference(group);
        }
        StreamSettingsChrome.spaceGroups(screen);
    }

    /** What this device offers, asked once: Android answers the same until it updates. */
    com.limelight.binding.audio.MicProcessing.Availability micEffects() {
        if (micEffects == null) {
            java.util.EnumMap<com.limelight.binding.audio.MicProcessing.Effect, Boolean> has =
                    new java.util.EnumMap<>(com.limelight.binding.audio.MicProcessing.Effect.class);
            for (com.limelight.binding.audio.MicProcessing.Effect effect : com.limelight.binding.audio.MicProcessing.Effect.values()) {
                has.put(effect, com.limelight.binding.audio.MicEffects.DEVICE.has(effect));
            }
            boolean own = com.limelight.binding.audio.EchoCanceller.isAvailable();
            micEffects = new com.limelight.binding.audio.MicProcessing.Availability() {
                @Override public boolean has(com.limelight.binding.audio.MicProcessing.Effect effect) {
                    return Boolean.TRUE.equals(has.get(effect));
                }

                @Override public boolean hasOwnEchoCanceller() {
                    return own;
                }
            };
        }
        return micEffects;
    }

    boolean hasMicPermission() {
        return getActivity().checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
    }

    private void showMicPermissionDenied() {
        android.app.Activity activity = getActivity();
        if (activity == null) return;
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                .setTitle(R.string.title_checkbox_enable_mic)
                .setMessage(R.string.mic_permission_denied)
                .setPositiveButton(android.R.string.ok, null)
                .create());
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        if (requestCode != MIC_PERMISSION_REQUEST) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults);
            return;
        }
        boolean granted = grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED;
        SwitchPreference mic = (SwitchPreference) findPreference(PreferenceConfiguration.ENABLE_MIC_PREF_STRING);
        if (mic != null) {
            mic.setChecked(granted);
        }
        LimeLog.info("Microphone: permission " + (granted ? "granted" : "denied"));
        if (!granted && isAdded()) {
            showMicPermissionDenied();
        }
    }

    /** A reset belongs to the visible Quick settings page, even when two sections share one fragment. */
    boolean confirmRecommendedReset(Preference row) {
        android.app.Activity activity = getActivity();
        if (!isResumed() || activity == null || activity.isFinishing() || activity.isDestroyed()
                || getPreferenceScreen().findPreference(row.getKey()) != row
                || (recommendedReset != null && recommendedReset.isShowing())) return true;

        AlertDialog confirm = new NavigationDialogBuilder(activity).startOnCancel()
                .setTitle(R.string.simple_reset_title)
                .setMessage(R.string.simple_reset_message)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.dialog_reset_settings_confirm, (dialog, which) -> {
                    // A queued key press must not apply after dismissal, navigation or a second press.
                    if (recommendedReset != dialog || !recommendedReset.isShowing() || !isResumed()
                            || activity.isFinishing() || activity.isDestroyed()) return;
                    recommendedReset = null;
                    if (!SimpleProfile.applyRecommended(activity)) {
                        Toast.makeText(activity, R.string.simple_profile_failed, Toast.LENGTH_LONG).show();
                        return;
                    }
                    updateSimpleScreenSummary();
                }).create();
        recommendedReset = confirm;
        UiHelper.showDialog(activity, confirm, closed -> {
            if (recommendedReset == closed) recommendedReset = null;
        });
        if (!confirm.isShowing()) {
            recommendedReset = null;
            return true;
        }
        UiHelper.markDestructive(confirm);
        // Android 7.1 has no focusedByDefault. A remote still starts on the safe choice.
        View cancel = confirm.getButton(AlertDialog.BUTTON_NEGATIVE);
        if (!cancel.isInTouchMode()) cancel.requestFocus();
        return true;
    }

    private void dismissRecommendedReset() {
        if (recommendedReset == null) return;
        recommendedReset.dismiss();
        recommendedReset = null;
    }

    /** The Screen row: the size and rate the simple layer streams at, read when the page opens. */
    void updateSimpleScreenSummary() {
        PreferenceScreen screen = getPreferenceScreen();
        Preference row = screen == null ? null : screen.findPreference("simple_screen");
        if (row == null) return;
        android.app.Activity activity = getActivity();
        String nativeResolution = null;
        float maxRefresh = 60f;
        if (activity instanceof StreamSettings) {
            StreamSettingsDisplayOptions.DisplayCapabilities caps =
                    ((StreamSettings) activity).nav.displayCapabilities;
            if (caps != null) {
                nativeResolution = caps.panelResolution;
                maxRefresh = caps.maxSupportedFps;
            }
        }
        if (nativeResolution == null) {
            nativeResolution = PreferenceConfiguration.nativeResolution(activity);
        }
        if (nativeResolution == null) return;
        if (maxRefresh <= 0f) {
            maxRefresh = DisplayFrameRatePolicy.maxRefreshRate(PreferenceConfiguration.activeDisplay(activity));
        }
        int refresh = DisplayFrameRatePolicy.streamFrameRate(maxRefresh);
        row.setSummary(getString(R.string.simple_screen_value,
                PreferenceConfiguration.getWidthFromResolutionString(nativeResolution),
                PreferenceConfiguration.getHeightFromResolutionString(nativeResolution), refresh));
    }

    @Override
    public void onResume() {
        super.onResume();
        coverArea.watch(getActivity(), () -> {
            if (isAdded() && setShown("cover_controls", coverArea.available())) {
                placeRows();
                if (!((StreamSettings) getActivity()).searchQuery.isEmpty()) filterPreferences();
            }
        });
        if (studioCard != null) studioCard.setActive(true);
        boolean firstResume = initialStateApplied;
        initialStateApplied = false;
        if (!firstResume) {
            SimpleProfile.forgetCapabilities();
            searchSummariesStale = true;
        }
        updateSimpleScreenSummary();
        // The PIN lock's own page is one of the places the player comes back from.
        StreamSettingsRowBindings.showGamesOutside(this);
        // Microphone access can be withdrawn in Android settings; the switch follows it.
        SwitchPreference mic = (SwitchPreference) findPreference(PreferenceConfiguration.ENABLE_MIC_PREF_STRING);
        boolean micRevoked = false;
        if (mic != null && mic.isChecked() && !hasMicPermission()) {
            mic.setChecked(false);
            showMicPermissionDenied();
            micRevoked = true;
        }
        getPreferenceManager().getSharedPreferences().registerOnSharedPreferenceChangeListener(summaryUpdater);
        PrivateNetworks.offered().observe((StreamSettings) getActivity(), privateNetworksChanged);
        android.hardware.input.InputManager input = (android.hardware.input.InputManager)
                getActivity().getSystemService(Context.INPUT_SERVICE);
        if (input != null) input.registerInputDeviceListener(deviceListener, null);
        if (!firstResume || micRevoked) {
            ListPreference codec = (ListPreference) findPreference("video_format");
            if (codec != null) {
                StreamSettingsSearchAndSummaries.updateCodecSummary(this, codec, codec.getValue(),
                        getPreferenceManager().getSharedPreferences().getBoolean("checkbox_enable_hdr", false));
            }
            refreshState();
        }
        StreamSettingsRowBindings.refreshNetworkTests(this);
        // The fragment is replaced after the window got its insets, so ask for them again
        // to keep the last settings clear of the navigation bar.
        if (getView() != null) {
            getView().requestApplyInsets();
            applyListNavigationAndFocus(false);
        }
    }

    private void applyListNavigationAndFocus(boolean sectionSwitched) {
        if (getView() == null || !(getActivity() instanceof StreamSettings)) return;
        StreamSettings activity = (StreamSettings) getActivity();
        ListView list = getView().findViewById(android.R.id.list);
        if (list == null) return;
        activity.ui.linkLists();
        if (activity.searchResultKey != null) {
            String key = activity.searchResultKey;
            boolean focus = activity.focusRow;
            activity.searchResultKey = null;
            activity.focusRow = false;
            list.post(() -> {
                if (!isAdded()) return;
                int position = StreamSettings.RootFragment.positionOf(list, key);
                if (position >= 0) {
                    // Below the top fade, as focusContentPane places a row: at the very top the fade covered its ring.
                    list.setSelectionFromTop(position, list.getVerticalFadingEdgeLength());
                    if (activity.twoPane && focus) list.requestFocus();
                } else if (activity.twoPane) {
                    // A row of the list of sections, such as the presets.
                    ListView sections = activity.sectionList();
                    int row = sections == null ? -1 : StreamSettings.RootFragment.positionOf(sections, key);
                    if (row >= 0) {
                        sections.setSelection(row);
                        if (focus) sections.requestFocus();
                    }
                }
            });
            return;
        }
        if (sectionSwitched) {
            View search = activity.findViewById(R.id.settings_search);
            if (activity.takesFocus(true) && (search == null || !search.hasFocus())) {
                list.requestFocus();
                list.post(() -> {
                    if (isAdded() && !list.hasFocus() && list.isAttachedToWindow()) {
                        activity.focusContentPane(list);
                    }
                });
            }
        }
    }

    @Override
    public void onPause() {
        coverArea.stop();
        dismissRecommendedReset();
        if (studioCard != null) studioCard.setActive(false);
        getPreferenceManager().getSharedPreferences().unregisterOnSharedPreferenceChangeListener(summaryUpdater);
        PrivateNetworks.offered().removeObserver(privateNetworksChanged);
        android.hardware.input.InputManager input = (android.hardware.input.InputManager)
                getActivity().getSystemService(Context.INPUT_SERVICE);
        if (input != null) input.unregisterInputDeviceListener(deviceListener);
        super.onPause();
    }

    // Removes a setting this device cannot use from whichever group holds it.
    void removeSetting(String key) {
        Preference preference = findPreference(key);
        PreferenceScreen screen = getPreferenceScreen();
        for (int i = 0; preference != null && i < screen.getPreferenceCount(); i++) {
            if (((PreferenceGroup) screen.getPreference(i)).removePreference(preference)) {
                return;
            }
        }
    }

    /**
     * Opens or closes a section's More row in place. With a D-pad the selection goes to the row under it, or back to the
     * More row when it closes, instead of staying on whatever row now sits there.
     */
    void toggleMore(String section) {
        StreamSettings activity = (StreamSettings) getActivity();
        boolean open = !activity.moreOpen.remove(section);
        if (open) activity.moreOpen.add(section);
        activity.rememberMore(section, open);
        refreshState();
        ListView list = getView() == null ? null : getView().findViewById(android.R.id.list);
        if (list == null || list.isInTouchMode()) return;
        list.post(() -> selectAfterMore(list, StreamSettings.MORE_PREFIX + section, open));
    }

    /**
     * The first row a D-pad can stand on under an opened More row. A changed setting counts: it stood there with the row
     * closed too, and skipping it put the focus further down and the first entries out of sight (nightjar#445). The More
     * row stays where it is, or moves to the list's top when the row under it would not fit. Where both don't fit, in a low window
     * or with large text, the selected row is the one that stays whole.
     */
    static void selectAfterMore(ListView list, String moreKey, boolean open) {
        int more = StreamSettings.RootFragment.positionOf(list, moreKey);
        if (more < 0) return;
        android.widget.ListAdapter rows = list.getAdapter();
        int target = more;
        for (int i = more + 1; open && i < rows.getCount(); i++) {
            if (!rows.isEnabled(i)) continue;
            target = i;
            break;
        }
        // Below the top fade, as focusContentPane places a row: at the very top the fade covered its ring.
        int fade = list.getVerticalFadingEdgeLength();
        int room = list.getHeight() - list.getListPaddingTop() - list.getListPaddingBottom();
        View fold = list.getChildAt(more - list.getFirstVisiblePosition());
        int top = fold == null ? fade : Math.max(fade, fold.getTop() - list.getListPaddingTop());
        int below = 0;
        for (int i = more; i < target; i++) below += rowHeight(list, i);
        int height = rowHeight(list, target);
        if (top + below + height > room) top = fade;
        list.setSelectionFromTop(target, Math.min(top + below, Math.max(fade, room - height)));
    }

    /** The height a row will take, asked before the list has laid it out. */
    static int rowHeight(ListView list, int position) {
        View row = list.getAdapter().getView(position, null, list);
        row.measure(View.MeasureSpec.makeMeasureSpec(list.getWidth() - list.getListPaddingLeft() - list.getListPaddingRight(),
                View.MeasureSpec.EXACTLY), View.MeasureSpec.UNSPECIFIED);
        return row.getMeasuredHeight() + list.getDividerHeight();
    }

    private static boolean surfacedOutsideFold(StreamSettings activity, String key,
                                               SharedPreferences prefs, Map<String, ?> snapshot) {
        return activity.revealed.contains(key) || SettingRules.changed(activity, key, prefs, snapshot);
    }

    @Override
    public View onCreateView(LayoutInflater inflater, ViewGroup container, Bundle savedInstanceState) {
        if (container != null && com.limelight.ui.PluginContext.of(container.getContext()) != null) {
            inflater = inflater.cloneInContext(container.getContext());
        }
        View view = super.onCreateView(inflater, container, savedInstanceState);
        StreamSettingsChrome.stylePreferenceList(view, getActivity(), true);
        ListView list = view.findViewById(android.R.id.list);
        String raw = getArguments() == null ? null : getArguments().getString(ARG_SECTION);
        String normalized = StreamSettings.normalizeSection(raw);
        if (list != null && StreamSettings.CONTROLLER_SECTION.equals(normalized)) {
            studioCard = newStudioCard();
            list.addHeaderView(studioCard, null, false);
            list.setItemsCanFocus(true);
            studioCardAdded = true;
            syncStudioCard();
        } else {
            studioCard = null;
            studioCardAdded = false;
        }
        if (list instanceof GroupedListView) ((GroupedListView) list).setOnUp(() -> focusCard(list));
        return view;
    }

    @Override
    public void onDestroyView() {
        dismissRecommendedReset();
        studioCard = null;
        studioCardAdded = false;
        super.onDestroyView();
    }

    @Override
    public void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        dualSenseConsentShowing = savedInstanceState != null
                && savedInstanceState.getBoolean("dualsense_consent_showing", false);

        SharedPreferences settings = PreferenceManager.getDefaultSharedPreferences(getActivity());
        // Before the lists read their values, so an older Close game choice shows as Quit game.
        com.limelight.ui.StreamMenu.upgradeButtonChoices(settings);
        if (StreamSettingsDefaults.inflate(settings, () -> addPreferencesFromResource(R.xml.preferences))) {
            SettingsCustomized.showDefault(findPreference(PreferenceConfiguration.GAMEPAD_MOTION_SENSORS_PREF_STRING));
        }
        ListPreference passthroughFormat = (ListPreference) findPreference(
                PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING);
        if (passthroughFormat.findIndexOfValue(passthroughFormat.getValue()) < 0) {
            passthroughFormat.setValue("auto");
        }
        Preference resPref = findPreference(PreferenceConfiguration.RESOLUTION_PREF_STRING);
        if (resPref instanceof ListPreference) {
            baseResolutionEntries = ((ListPreference) resPref).getEntries();
            baseResolutionEntryValues = ((ListPreference) resPref).getEntryValues();
        }
        Preference fpsPref = findPreference(PreferenceConfiguration.FPS_PREF_STRING);
        if (fpsPref instanceof ListPreference) {
            baseFpsEntries = ((ListPreference) fpsPref).getEntries();
            baseFpsEntryValues = ((ListPreference) fpsPref).getEntryValues();
        }
        PreferenceScreen screen = getPreferenceScreen();
        SwitchPreference hdr = StreamSettingsRowBindings.bindRowsAndPruneHardware(this, screen, settings);
        findPreference("cover_controls").setOnPreferenceClickListener(row -> {
            com.limelight.binding.input.pad.CoverEditor.show(getActivity());
            return true;
        });
        StreamSettingsDisplayOptions.configureDisplayAndMediaCapabilities(this, hdr);

        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            PreferenceGroup group = (PreferenceGroup) screen.getPreference(i);
            for (int j = 0; j < group.getPreferenceCount(); j++) {
                Preference pref = group.getPreference(j);
                if (SettingRules.hasParent(pref.getKey()) && pref.getSummary() != null) {
                    originalSummaries.put(pref.getKey(), pref.getSummary());
                }
                descriptions.put(pref.getKey(), pref instanceof MaterialSwitchPreference ?
                        ((MaterialSwitchPreference) pref).getExplanation() :
                        pref instanceof android.preference.DialogPreference ?
                                ((android.preference.DialogPreference) pref).getDialogMessage() : pref.getSummary());
            }
        }
        ListPreference codec = (ListPreference) findPreference("video_format");
        StreamSettingsSearchAndSummaries.updateCodecSummary(this, codec, codec.getValue(), hdr.isChecked());
        StreamSettingsChrome.stylePreferences(screen);
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            PreferenceCategory category = (PreferenceCategory) screen.getPreference(i);
            List<Preference> preferences = new ArrayList<>();
            allPreferences.put(category.getKey(), category);
            for (int j = 0; j < category.getPreferenceCount(); j++) {
                Preference pref = category.getPreference(j);
                preferences.add(pref);
                allPreferences.put(pref.getKey(), pref);
                homes.put(pref.getKey(), category);
                orders.put(pref.getKey(), pref.getOrder());
            }
            // A group whose settings this device cannot use is left out entirely.
            if (!preferences.isEmpty()) {
                searchCategories.put(category, preferences);
            }
        }
        // The network rows as the last read of the saved PCs found; onResume reads them again.
        StreamSettingsRowBindings.showKnownPcRows(this);
        StreamSettings activity = (StreamSettings) getActivity();
        if (activity != null && !activity.searchQuery.isEmpty()) {
            applySettingRules(settings, false);
            for (PreferenceCategory category : searchCategories.keySet()) {
                StreamSettingsSearchAndSummaries.updateValueSummaries(this, category);
            }
            StreamSettingsSearchAndSummaries.showWhenReasons(this, settings, null);
            searchSummariesStale = false;
            screen.removeAll();
            filterPreferences();
        } else {
            applySettingRules(settings, false);
            screen.removeAll();
            filterPreferences();
            updateSimpleScreenSummary();
            StreamSettingsSearchAndSummaries.updateValueSummaries(this, getPreferenceScreen());
            StreamSettingsSearchAndSummaries.showWhenReasons(this, settings, getPreferenceScreen());
        }
        initialized = true;
        initialStateApplied = true;
    }

    @Override
    public void onSaveInstanceState(Bundle outState) {
        super.onSaveInstanceState(outState);
        outState.putBoolean("dualsense_consent_showing", dualSenseConsentShowing);
    }
}
