package com.limelight.preferences;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.XmlResourceParser;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.text.TextUtils;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ListView;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.files.FileShareIntents;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.ui.AppTheme;
import com.limelight.ui.GlassForm;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ShellBar;
import com.limelight.ui.ShellFrame;
import com.limelight.ui.VideoScaling;
import com.limelight.utils.ProblemReport;
import com.limelight.utils.UiHelper;

import org.xmlpull.v1.XmlPullParser;
import org.xmlpull.v1.XmlPullParserException;

import java.io.DataInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.util.Arrays;
import java.util.List;

/**
 * The page around {@link StreamSettings}' lists: its header, its place in the window and the look of its rows. Also the latency export
 * and the reset.
 */
final class StreamSettingsChrome {
    // Kept by a reset: the language is applied by the OS, the others are actions
    private static final List<String> RESET_EXCLUDED_KEYS = Arrays.asList(
            PreferenceConfiguration.LANGUAGE_PREF_STRING, "export_latency_csv", "about_app", "check_updates_now",
            "gpu_driver", StreamSettings.COLOR_LUT_KEY, StreamSettings.RESET_VENDOR_KEY_HANGS_KEY);

    /** Under a list's last row. */
    private static final int UNDER_LAST_DP = 24;

    private final StreamSettings activity;
    /** What a list keeps free under its last row. */
    int listFoot;

    StreamSettingsChrome(StreamSettings activity) {
        this.activity = activity;
    }

    /** The page in the frame: the ways back, to the choice of who the settings are for, and to a phone's search. */
    void setUpGlass() {
        ShellBar.install(activity, ShellBar.Destination.SETTINGS);
        activity.findViewById(R.id.settings_back).setOnClickListener(v -> activity.nav.navigateBack());
        activity.findViewById(R.id.settings_scope).setOnClickListener(v -> SettingsScope.choose(activity, v));
        View search = activity.findViewById(R.id.settings_search_button);
        if (search != null) search.setOnClickListener(v -> activity.openSearch());
        ((ShellFrame) activity.findViewById(R.id.glass_host)).setSafeAreaListener(this::layOutInFrame);
    }

    /** The page takes what the frame's bar and the window leave. A wide page's lists run on to the window's edge. */
    private void layOutInFrame(int left, int top, int right, int bottom) {
        PageMetrics metrics = PageMetrics.of(activity);
        int margin = metrics.marginPx(), over = metrics.px(SubPage.OVER_PAGE_DP);
        View frame = activity.findViewById(R.id.settings_frame);
        if (metrics.phone()) {
            frame.setPadding(left + margin, Math.max(top, over), right + margin, bottom);
            listFoot = metrics.px(UNDER_LAST_DP);
        } else {
            frame.setPadding(left + margin, top + over, right + margin, 0);
            listFoot = bottom + metrics.px(UNDER_LAST_DP);
        }
        applyListFoot(activity.listOf(R.id.stream_settings));
        applyListFoot(activity.listOf(R.id.settings_sections));
    }

    private void applyListFoot(ListView list) {
        if (list == null) return;
        boolean pane = activity.twoPane && list == activity.listOf(R.id.stream_settings);
        list.setPadding(list.getPaddingLeft(), list.getPaddingTop(), list.getPaddingRight(), contentFoot(pane, GlassForm.of(activity)));
    }

    /**
     * What a list keeps under its last row. The right pane beside the rail ends on the screen's edge too: a ListView
     * fills its padding while scrolling down (it does not clip to it) but drops the rows there on the way up, so a deep
     * foot showed a row going down and a blank band, with the group's card cut, coming back up.
     */
    int contentFoot(boolean rightPane, GlassForm form) {
        // A TV's pane only: a handheld's foot keeps the system inset, or its last row ends under the navigation bar.
        if (rightPane && form == GlassForm.TELEVISION) return activity.getResources().getDimensionPixelSize(R.dimen.space_xs);
        return listFoot;
    }

    /** Whether the search has the page: a query stands in its field, or a phone's field is open and still empty. */
    boolean searching() {
        return !activity.searchQuery.isEmpty() || (!activity.twoPane && searchShown());
    }

    private boolean searchShown() {
        return activity.searchView.getVisibility() == View.VISIBLE;
    }

    /** The field stands over the sections of a wide page for good; on a phone it takes the title's place while it is open. */
    void showSearch(boolean shown) {
        int visibility = shown || activity.twoPane ? View.VISIBLE : View.GONE;
        activity.searchView.setVisibility(visibility);
        activity.findViewById(R.id.settings_search_field).setVisibility(visibility);
    }

    /** The page's name, who its settings are for, and the ways back and to the search. */
    void updateHeader() {
        boolean results = !activity.searchQuery.isEmpty();
        boolean root = !activity.twoPane && activity.section == null;
        String title = activity.getString(results ? R.string.settings_search_results : root ? R.string.settings
                : StreamSettings.sectionTitle(activity.section == null ? SettingsEssentials.SECTION : activity.section));
        // Beside the list of sections the page is still Settings; its heading names the section.
        activity.setTitle(activity.twoPane && !results ? activity.getString(R.string.settings) : title);
        TextView name = activity.findViewById(R.id.settings_title);
        name.setText(title);
        name.setVisibility(root && !results ? View.GONE : View.VISIBLE);
        if (results) {
            android.app.Fragment fragment = activity.getFragmentManager().findFragmentById(R.id.stream_settings);
            if (fragment instanceof StreamSettings.SettingsFragment) {
                int count = ((StreamSettings.SettingsFragment) fragment).displayedResultCount;
                activity.contextLabel.setText(activity.getResources().getQuantityString(R.plurals.settings_search_count, count, count));
            }
        }
        activity.contextLabel.setVisibility(results ? View.VISIBLE : View.GONE);
        updateNavigation();
    }

    /**
     * Opened from the bar, the list of sections and a wide window's Settings are top-level pages like PCs and Games, so they have no
     * back button; a phone's section, its search and a result's page have one, and so has Settings opened any other way.
     */
    void updateNavigation() {
        boolean searching = searching();
        boolean root = !activity.twoPane && activity.section == null && !searching;
        boolean topLevel = activity.fromShell && activity.returnSearchQuery == null && (activity.twoPane ? activity.searchQuery.isEmpty() : root);
        View back = activity.findViewById(R.id.settings_back);
        back.setVisibility(topLevel ? View.GONE : View.VISIBLE);
        // Back from a setting that Customized settings led to returns there, with no search to name.
        back.setContentDescription(activity.getString(activity.returnSearchQuery != null
                ? activity.returnSearchQuery.isEmpty() ? R.string.settings_back_to_overview : R.string.settings_back_to_search
                : root || (activity.twoPane && !searching) ? R.string.settings_navigate_up : R.string.settings_back_to_overview));
        activity.findViewById(R.id.settings_scope).setVisibility(root || searching ? View.GONE : View.VISIBLE);
        linkLists();
        if (activity.twoPane) return;
        View rootTitle = activity.findViewById(R.id.settings_root_title);
        rootTitle.setVisibility(root ? View.VISIBLE : View.GONE);
        ViewGroup.MarginLayoutParams beside = (ViewGroup.MarginLayoutParams) rootTitle.getLayoutParams();
        int gap = topLevel ? 0 : activity.getResources().getDimensionPixelSize(R.dimen.space_m);
        if (beside.getMarginStart() != gap) {
            beside.setMarginStart(gap);
            rootTitle.setLayoutParams(beside);
        }
        activity.findViewById(R.id.settings_top_space).setVisibility(root || searching ? View.GONE : View.VISIBLE);
        activity.findViewById(R.id.settings_search_button).setVisibility(root ? View.VISIBLE : View.GONE);
    }

    /** Where Up leads from the lists' first rows. */
    void linkLists() {
        linkUp(activity.listOf(R.id.settings_sections), false);
        linkUp(activity.listOf(R.id.stream_settings), true);
    }

    /**
     * Up from a list goes to what stands over it: who the settings are for over a wide page's section, else the search field, only
     * while it is shown; hidden, it would be a dead end on API below 26, so the default search finds the page's bar instead.
     */
    private void linkUp(ListView list, boolean contentPane) {
        if (list == null) return;
        boolean scope = activity.twoPane && contentPane && activity.findViewById(R.id.settings_scope).getVisibility() == View.VISIBLE;
        list.setNextFocusUpId(scope ? R.id.settings_scope : searchShown() ? R.id.settings_search : View.NO_ID);
    }

    /** A phone's empty search field closes once focus leaves it (nightjar#7). A field with a query stays; it is the search on screen. */
    void closeEmptySearch() {
        if (activity.twoPane || !activity.searchQuery.isEmpty() || !searchShown() || activity.searchView.hasFocus()) return;
        showSearch(false);
        updateNavigation();
    }

    void exportLatencyCsv() {
        com.limelight.binding.video.LatencyRecording.afterPublication(() -> activity.runOnUiThread(() -> {
            if (!activity.isFinishing() && !activity.isDestroyed()) exportCompletedLatencyCsv();
        }));
    }

    private void exportCompletedLatencyCsv() {
        File csv = new File(activity.getFilesDir(), MediaCodecDecoderRenderer.LATENCY_CSV_NAME);
        if (!csv.isFile()) {
            Toast.makeText(activity, R.string.latency_csv_empty, Toast.LENGTH_LONG).show();
            return;
        }
        // Android TV (e.g. Shield TV, nightjar#7) typically lacks a working DocumentsUI file picker,
        // so offer Send to PC directly alongside the document picker (mirroring ProblemReport.show).
        if (StreamSettings.isTelevision(activity)) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                    .setTitle(R.string.title_export_latency_csv)
                    .setNegativeButton(android.R.string.cancel, null)
                    .setNeutralButton(R.string.host_profile_save, (dialog, which) -> launchLatencyCsvPicker(csv))
                    .setPositiveButton(R.string.files_share_label, (dialog, which) -> ProblemReport.sendLatencyCsvToPc(activity, csv))
                    .create());
            return;
        }
        launchLatencyCsvPicker(csv);
    }

    private void launchLatencyCsvPicker(File csv) {
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("text/csv");
        intent.putExtra(Intent.EXTRA_TITLE, MediaCodecDecoderRenderer.LATENCY_CSV_EXPORT_NAME);
        try {
            activity.startActivityForResult(intent, StreamSettings.EXPORT_LATENCY_REQUEST);
        } catch (ActivityNotFoundException e) {
            ProblemReport.sendLatencyCsvToPc(activity, csv);
        }
    }

    void handleExportLatencyResult(int requestCode, int resultCode, Intent data) {
        if (requestCode != StreamSettings.EXPORT_LATENCY_REQUEST || resultCode != Activity.RESULT_OK
                || data == null || data.getData() == null) {
            return;
        }
        new Thread(new Runnable() {
            @Override
            public void run() {
                int message = R.string.latency_csv_saved;
                try (FileInputStream input = new FileInputStream(new File(activity.getFilesDir(), MediaCodecDecoderRenderer.LATENCY_CSV_NAME))) {
                    long length = input.getChannel().size();
                    if (length > Integer.MAX_VALUE) throw new IOException("Latency CSV too large");
                    byte[] bytes = new byte[(int) length];
                    new DataInputStream(input).readFully(bytes);
                    FileShareIntents.writeReady(activity.getContentResolver(), data.getData(), bytes);
                } catch (IOException | SecurityException e) {
                    LimeLog.warning("Unable to export latency CSV: " + e);
                    message = R.string.latency_csv_failed;
                }
                final int resultMessage = message;
                activity.runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        Toast.makeText(activity, resultMessage, Toast.LENGTH_LONG).show();
                    }
                });
            }
        }, "Latency CSV export").start();
    }

    // Removes every setting shown in these screens, then restores the XML defaults
    static void resetAllSettings(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        SharedPreferences.Editor editor = prefs.edit();
        try (XmlResourceParser parser = context.getResources().getXml(R.xml.preferences)) {
            for (int event = parser.getEventType(); event != XmlPullParser.END_DOCUMENT; event = parser.next()) {
                if (event == XmlPullParser.START_TAG) {
                    String key = parser.getAttributeValue("http://schemas.android.com/apk/res/android", "key");
                    if (key != null && !RESET_EXCLUDED_KEYS.contains(key)) {
                        editor.remove(key);
                    }
                }
            }
        } catch (XmlPullParserException | IOException e) {
            LimeLog.warning("Unable to read preference keys: " + e);
            return;
        }
        // Stored by the frame rate, overlay, theme, touch mode, mouse mode, video scaling and paired-switch pickers,
        // which have no row of their own for them.
        editor.remove("checkbox_native_touch")
                .remove(TouchMode.PREF)
                .remove(MouseModeChoice.PREF)
                .remove(TouchMode.TRACKPAD_PREF)
                .remove(VideoScaling.PREF)
                .remove(VideoScaling.STRETCH_PREF)
                .remove(com.limelight.ui.PicturePosition.PREF)
                .remove(PreferenceConfiguration.UNLOCK_FPS_STRING)
                .remove(PreferenceConfiguration.OVERLAY_MODE_PREF_STRING)
                .remove(AppTheme.RETIRED_OLED_BLACK)
                // Display arrangement's switch (DisplayArrangementChoice).
                .remove(DisplayArrangementChoice.VIRTUAL_DISPLAY_PREF)
                .remove(AppTheme.RETIRED_ALWAYS_DARK)
                // The second switches of the rows that are one choice now (SwitchPairChoice).
                .remove(PreferenceConfiguration.BACK_OPENS_MENU_PREF_STRING)
                .remove(PreferenceConfiguration.BACK_AS_GUIDE_PREF_STRING)
                .remove(PreferenceConfiguration.SYSTEM_KEYS_FULLSCREEN_ONLY_PREF_STRING)
                .remove(PreferenceConfiguration.ROAMING_METERED_PREF_STRING)
                .remove(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING)
                // Lower bitrate's switches before it was one value (AutoBitrateChoice).
                .remove(AutoBitrateChoice.RETIRED_BUSY)
                .remove(AutoBitrateChoice.RETIRED_LOST)
                .remove(AutoBitrateChoice.RETIRED_KEEP)
                // The switches Vibration, Trackpad acceleration, Glide after a flick and Audio passthrough folded into their lists (FoldedChoice).
                .remove(FoldedChoice.VIBRATION.switchKey)
                .remove(FoldedChoice.ACCELERATION.switchKey)
                .remove(FoldedChoice.MOMENTUM.switchKey)
                .remove(FoldedChoice.AUDIO_PASSTHROUGH.switchKey)
                .remove(FoldedChoice.RETIRED_ACCELERATION_V1)
                .remove(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING)
                .remove(TipSettings.AUTO_FPS)
                .remove(TipSettings.AUTO_PACING)
                .remove(TipSettings.AUTO_HDR)
                .remove(PreferenceConfiguration.BITRATE_PREF_OLD_STRING)
                .remove(PreferenceConfiguration.PREFS_VERSION_PREF_STRING)
                .remove(SimpleProfile.VRR_OPT_IN)
                .remove(SimpleProfile.VRR_LAST)
                // Stored by the Sharper colored text, Controllers and When Nightjar opens pickers.
                .remove(PreferenceConfiguration.YUV444_PREF_STRING)
                .remove(PreferenceConfiguration.PACKED_444_PREF_STRING)
                .remove(PreferenceConfiguration.SEND_CONTROLLERS_PREF_STRING)
                .remove(PreferenceConfiguration.MULTI_CONTROLLER_PREF_STRING)
                .remove(com.limelight.console.HomeSettings.PREF_KEY)
                // Stored by the Lower refresh rate and HEVC low-latency pickers beside their row keys.
                .remove(PreferenceConfiguration.CONTENT_RATE_FRAME_RATE_PREF_STRING)
                .remove(PreferenceConfiguration.DISABLE_HEVC_LOW_LATENCY_PREF_STRING)
                .commit();
        PreferenceMigrations.retireUnusedPrefs(prefs);
        com.limelight.binding.video.VendorKeyHangs.clear(context);
        StreamSettingsDefaults.fill(context, prefs, true);
        BalancedPacingNotice.nothingToAsk(context);
        // Reset global defaults only; keep legacy PC profiles from re-running one-time migration.
        PreferenceMigrations.migrateToNativeDefaults(prefs, PreferenceResolution.nativeResolution(context),
                PreferenceResolution.panelMaxRefreshRate(context));
        prefs.edit().putInt(SettingsCatalogGen.PREFS_VERSION_PREF_STRING, SettingsCatalogGen.PROFILE_NATIVE_VERSION).apply();
        FoldedChoice.migrate(prefs);
        SimpleProfile.forgetCapabilities();
    }

    /** The layout of a group's heading; a page's first group stands nearer to the title, and one without a heading only keeps a gap. */
    static int headingLayout(CharSequence title, boolean first) {
        if (TextUtils.isEmpty(title)) return first ? R.layout.settings_category_spacer_first : R.layout.settings_category_spacer;
        return first ? R.layout.settings_category_first : R.layout.settings_category;
    }

    /** Gives the groups of a page the distance of their place in it; call it when groups came or went. */
    static void spaceGroups(PreferenceGroup screen) {
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            Preference group = screen.getPreference(i);
            if (group instanceof PreferenceCategory) group.setLayoutResource(headingLayout(group.getTitle(), i == 0));
        }
    }

    /** By form, not by a resource qualifier: a TV is past w840dp, which outranks television in resource matching. */
    static int sectionLayout(Context context) {
        return GlassForm.of(context) == GlassForm.TELEVISION ? R.layout.settings_section_tv : R.layout.settings_section;
    }

    /** A row that holds one value says it at its end, whatever opens to change it. */
    static boolean showsValueAtEnd(Preference preference) {
        if (preference instanceof ListPreference || preference instanceof SeekBarPreference) return true;
        String key = preference.getKey();
        return TouchMode.PREF.equals(key) || VideoScaling.PREF.equals(key)
                || StreamSettings.CONTROLLERS_KEY.equals(key) || OverlayChoice.ENABLED_KEY.equals(key) || AppTheme.THEME.equals(key) || "gpu_driver".equals(key)
                || StreamSettings.COLOR_LUT_KEY.equals(key)
                || SwitchPairChoice.forKey(key) != null;
    }

    /** Rows that do something where they are, a question or a file at most: every other row without a value leads to a page of its own. */
    private static final List<String> ACTS_IN_PLACE = Arrays.asList("simple_back_to_recommended", "reset_all", "reset_osc", "check_updates_now",
            "export_latency_csv", StreamSettings.RESET_VENDOR_KEY_HANGS_KEY, StreamSettingsSearchAndSummaries.NOTHING_FOUND);

    static void stylePreferences(PreferenceGroup group) {
        for (int i = 0; i < group.getPreferenceCount(); i++) {
            Preference preference = group.getPreference(i);
            if (preference instanceof PresetPreference || preference instanceof SegmentedChoicePreference) continue;
            if (preference instanceof PreferenceCategory) {
                preference.setLayoutResource(headingLayout(preference.getTitle(), false));
            } else if (preference instanceof SeekBarPreference && !(preference instanceof BitrateSeekBarPreference)) {
                preference.setLayoutResource(R.layout.settings_preference_slider);
            } else if (preference instanceof FoldPreference) {
                preference.setLayoutResource(R.layout.settings_host_fold);
            } else if (SettingsPreviews.showsInRow(preference)) {
                // A switch that has no picker (HDR) keeps its contextual picture in the row; choices with a
                // preview picker stay compact value rows so the picture is not duplicated in the list.
                preference.setLayoutResource(R.layout.settings_preference_preview);
            } else if (showsValueAtEnd(preference)) {
                preference.setLayoutResource(R.layout.settings_preference_value);
            } else {
                preference.setLayoutResource(R.layout.settings_preference);
                // A row that only says something leads nowhere (the controller shortcuts' first line).
                if (preference.isSelectable() && !(preference instanceof android.preference.TwoStatePreference)
                        && !ACTS_IN_PLACE.contains(preference.getKey())) {
                    preference.setWidgetLayoutResource(R.layout.settings_open);
                }
            }
            if (preference instanceof PreferenceGroup) {
                stylePreferences((PreferenceGroup) preference);
            }
        }
    }

    private static boolean isWithin(ViewGroup ancestor, View view) {
        for (android.view.ViewParent p = view.getParent(); p != null; p = p.getParent()) {
            if (p == ancestor) return true;
        }
        return false;
    }

    /** Whether the first focus may be taken from this view: nothing holds it, or only the bars do, which the window gave it to. */
    static boolean yieldsFirstFocus(Activity activity, View owner) {
        if (owner == null) return true;
        for (int id : new int[] {R.id.settings_top, R.id.shell_top, R.id.shell_bottom}) {
            View bar = activity.findViewById(id);
            if (bar instanceof ViewGroup && isWithin((ViewGroup) bar, owner)) return true;
        }
        return false;
    }

    /**
     * The window hands out its first focus before the list of sections is there. The empty field took it, and a TV opened its keyboard
     * over the page: the list got the focus right after, but the keyboard stayed and kept every key. Until the list came it takes none.
     */
    void searchTakesFocus(boolean takes) {
        ((android.view.ViewGroup) activity.findViewById(R.id.settings_search_field)).setDescendantFocusability(
                takes ? android.view.ViewGroup.FOCUS_BEFORE_DESCENDANTS : android.view.ViewGroup.FOCUS_BLOCK_DESCENDANTS);
    }

    /**
     * Whether a search under way keeps the focus. The field over a wide page's sections is there from the start, so the window may
     * have picked it: empty, it gives the focus to the sections.
     */
    private static boolean searchHolds(StreamSettings settings, View search, boolean contentPane) {
        return search != null && search.hasFocus() && (contentPane || !settings.twoPane || !settings.searchQuery.isEmpty());
    }

    static void stylePreferenceList(View view, Activity activity, boolean contentPane) {
        StreamSettings settings = (StreamSettings) activity;
        ListView list = GroupedListView.adopt(view);
        com.limelight.ui.UiNavigation.bindPreferencesWhenReady(list);
        View search = activity.findViewById(R.id.settings_search);
        ((StreamSettings) activity).ui.linkUp(list, contentPane);
        // The first focus lands on content, never on the toolbar; with two panes only one list takes it.
        if (((StreamSettings) activity).takesFocus(contentPane) && !searchHolds((StreamSettings) activity, search, contentPane)) {
            list.requestFocus();
            // The window may hand focus to the first focusable (the toolbar) once it is laid out; take it back.
            list.post(() -> {
                // A pane that was opened to be entered is not attached when it asks, so it did not get focus.
                if (contentPane && !list.hasFocus() && list.isAttachedToWindow()) {
                    ((StreamSettings) activity).focusContentPane(list);
                    return;
                }
                View owner = activity.findViewById(android.R.id.content).findFocus();
                boolean free = search != null && search.hasFocus() ? !searchHolds((StreamSettings) activity, search, contentPane)
                        : yieldsFirstFocus(activity, owner);
                if (!list.hasFocus() && free && list.isAttachedToWindow()) list.requestFocus();
            });
        } else if (!contentPane || !((StreamSettings) activity).twoPane) {
            // Opened with keys, a handheld starts on the sections as well. The window has picked something over them by then: a tab,
            // Search or a wide page's empty field. So it is from the list to a section and back: with the list the keys were on gone, the
            // window goes to Back or Search. The same page's list made anew takes only a focus nobody has.
            String page = settings.shownPage();
            boolean entered = !page.equals(settings.listedPage);
            settings.listedPage = page;
            list.post(() -> {
                if (!list.isAttachedToWindow() || list.isInTouchMode()) return;
                View owner = activity.findViewById(android.R.id.content).findFocus();
                boolean free = search != null && search.hasFocus() ? !searchHolds(settings, search, contentPane)
                        : owner == null || entered && yieldsFirstFocus(activity, owner);
                if (free) list.requestFocus();
            });
        }
        // Behind the posts above: by then the list has the first focus.
        if (!contentPane && settings.twoPane) list.post(() -> settings.ui.searchTakesFocus(true));
        list.setDivider(null);
        list.setDividerHeight(0);
        // The selector's inset puts rows on their group's edge; under the last one, what the chrome keeps.
        list.setSelector(R.drawable.settings_pane_focus);
        GlassForm form = GlassForm.of(activity);
        int foot = settings.ui.listFoot > 0 ? settings.ui.contentFoot(contentPane && settings.twoPane, form) : 0;
        // A list of sections has no heading that would keep it from what is over it. Beside a page the gap is the first row's ring's too.
        int over = contentPane ? 0 : view.getResources().getDimensionPixelSize(settings.twoPane ? R.dimen.space_s : R.dimen.settings_first_gap);
        list.setPadding(0, over, 0, foot > 0 ? foot : view.getResources().getDimensionPixelSize(R.dimen.grid_padding_bottom));
        list.setClipToPadding(false);
        boolean tvRail = !contentPane && settings.twoPane && form == GlassForm.TELEVISION;
        if (list instanceof GroupedListView) {
            ((GroupedListView) list).setBottomFadeEnabled(tvRail);
            if (!contentPane && settings.twoPane) ((GroupedListView) list).setPlain();
        }
    }

    // "Automatic (recommended)" reads as "Automatic" in a one-line summary
    static CharSequence entryFor(Context context, int names, int values, String value) {
        String[] valueArray = context.getResources().getStringArray(values);
        for (int i = 0; i < valueArray.length; i++) {
            if (valueArray[i].equals(value)) {
                return context.getResources().getStringArray(names)[i].replaceFirst(" \\(.*\\)$", "");
            }
        }
        return value;
    }
}
