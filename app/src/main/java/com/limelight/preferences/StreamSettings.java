package com.limelight.preferences;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.content.res.XmlResourceParser;
import android.os.Bundle;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.view.Display;
import android.view.View;
import android.widget.ListView;
import android.widget.TextView;

import androidx.activity.OnBackPressedCallback;
import androidx.appcompat.widget.SearchView;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.backup.ClientBackupManager;
import com.limelight.binding.video.GpuDriverStore;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.ShellBar;
import com.limelight.utils.Dialog;
import com.limelight.utils.UiHelper;

import org.xmlpull.v1.XmlPullParser;
import org.xmlpull.v1.XmlPullParserException;

import java.io.IOException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Global streaming settings activity hosting section navigation, two-pane TV/tablet focus
 * coordination, search, and preference panes.
 */
public class StreamSettings extends NightjarActivity {
    static final int EXPORT_LATENCY_REQUEST = 1;
    private static final String STATE_SECTION = "section";
    private static final String STATE_MORE_OPEN = "more_open";
    /** Opens this section of {@link #SECTIONS} instead of the list of sections, or Quick settings for an unknown one. */
    public static final String EXTRA_SECTION = "com.limelight.preferences.SECTION";
    /** The key of the setting to scroll to and select once the section shows; see {@link #open}. */
    public static final String EXTRA_FOCUS_KEY = "com.limelight.preferences.FOCUS_KEY";
    /** The Streaming row that leads to a saved PC's connection test and frame pace calibration. */
    static final String NETWORK_TESTS_KEY = "network_tests";
    /** Sharper colored text: Off or Automatic, written into checkbox_yuv444. */
    static final String SHARP_COLOR_KEY = "sharp_color";
    /** Controllers: Off, One player or A player each (ControllersChoice). */
    static final String CONTROLLERS_KEY = "controllers";
    /** Mouse mode: the row of the older Desktop pointer switch, drawn as Captured, Desktop pointer or Automatic (MouseModeChoice). */
    static final String MOUSE_MODE_KEY = "checkbox_absolute_mouse_mode";
    /** The main Display arrangement (HostDisplayChoice); a PC's own wins. */
    static final String HOST_DISPLAY_KEY = "host_display_location";
    /** A saved PC's PyroWave frame pace, opened from Debug › Diagnostics. */
    static final String PACE_CALIBRATION_KEY = "pace_calibration";
    /** Clears persisted VendorKeyHangs records when at least one decoder dropped vendor keys after a hang. */
    static final String RESET_VENDOR_KEY_HANGS_KEY = "reset_vendor_key_hangs";
    /** Opens the interactive 3-step HDR display calibration screen. */
    static final String HDR_CALIBRATION_KEY = "hdr_calibration";
    /** Opens the per-display client-side 3D color LUT manager. */
    static final String COLOR_LUT_KEY = "color_lut";
    static final String AUTOMATIC_BITRATE_KEY = "automatic_bitrate";

    /** Links from older versions may name a switch now folded into a picker. */
    static String currentKey(String key) {
        if (com.limelight.console.HomeSettings.PREF_KEY.equals(key)) return com.limelight.console.OpenPlay.SETTING;
        return AUTOMATIC_BITRATE_KEY.equals(key) || AutoBitrateChoice.SETTINGS_KEY.equals(key)
                ? PreferenceConfiguration.BITRATE_PREF_STRING : key;
    }
    // Top-level screen keys (preferences_root.xml) and the preference categories each one shows. The last one
    // of each holds only its More row (MORE_PREFIX).
    static final Map<String, String[]> SECTIONS = new LinkedHashMap<>();
    static {
        // The first page also borrows the live bitrate, sound and control rows (SettingsEssentials).
        SECTIONS.put("essentials", new String[] {"category_simple_main"});
        SECTIONS.put("video", new String[] {"category_video_main", "category_more_video", "category_basic_settings"});
        SECTIONS.put("display", new String[] {"category_display_main", "category_more_display", "category_display_refresh",
                "category_upscaling", "category_host_display"});
        // The controller editor: every controller setting in one place, directly in the top-level rail;
        // a game page and the Control Center's Controller module open it too (CONTROLLER_SECTION).
        SECTIONS.put("controller", new String[] {"category_controller_main", "category_more_controller",
                "category_controller_shortcuts", "category_gamepad_settings", "category_stream_menu",
                "category_usb_controllers"});
        SECTIONS.put("input", new String[] {"category_input_main", "category_more_input", "category_input_settings",
                "category_keyboard_shortcuts", "category_onscreen_controls"});
        SECTIONS.put("audio", new String[] {"category_audio_main", "category_more_audio", "category_audio_settings"});
        SECTIONS.put("streaming", new String[] {"category_streaming_main", "category_more_streaming",
                "category_streaming_connection", "category_streaming"});
        SECTIONS.put("app", new String[] {"category_app_main", "category_more_app", "category_ui_settings",
                "category_accessibility"});
        SECTIONS.put("advanced", new String[] {"category_advanced_settings", "category_more_advanced",
                "category_advanced_compatibility", "category_game_info"});
        // Settings whose default is right for nearly everyone, kept for troubleshooting.
        SECTIONS.put("debug", new String[] {"category_debug", "category_more_debug",
                "category_debug_diagnostics"});
    }
    /**
     * The row ending each section, "more_" and the section: it shows and hides the rows settings_tiers.xml does not
     * list as main. Folded rows keep their key and group, and search, deep links and resets still find them.
     */
    static final String MORE_PREFIX = "more_";
    /**
     * The overview's "More settings" row. The first sections are Quick settings, Controller,
     * Touch &amp; keyboard, Audio and App show, and this row unfolds {@link #RAIL_FOLDED} in place. It stores no setting.
     */
    static final String RAIL_MORE_KEY = "more_sections";
    /** {@link #RAIL_MORE_KEY}'s name in {@link #moreOpen}; no section has it. */
    static final String RAIL = "rail";
    /** The overview's rows behind {@link #RAIL_MORE_KEY}, in their order: the presets, Profiles and the sections of detail. */
    static final List<String> RAIL_FOLDED = Arrays.asList(
            "stream_presets", "stream_profiles", "video", "display", "streaming", "advanced", "debug");
    /** The controller editor's section: the overview rail, a game page and the Control Center open it. */
    public static final String CONTROLLER_SECTION = "controller";
    /** The overview's Profiles row, under the presets: profiles hold values from every section. */
    static final String PROFILES_KEY = "stream_profiles";

    final StreamSettingsChrome ui = new StreamSettingsChrome(this);
    final StreamSettingsNavigation nav = new StreamSettingsNavigation(this);
    boolean fromShell;
    String section;
    /** The sections whose More row is open: all their rows show. */
    final Set<String> moreOpen = new HashSet<>();
    /**
     * Rows that do nothing now (SettingRules.leavesWhenIdle) that a search result or a link opened: they show for this
     * visit, so the value they hold can be seen and changed.
     */
    final Set<String> revealed = new HashSet<>();
    /** The part of the controller whose view and rows the Controller page shows. */
    com.limelight.ui.ControllerPart controllerPart = com.limelight.ui.ControllerPart.STICKS;
    /** What this device has that rows act on; tests replace it. */
    SettingDevices devices;
    /** Reads the saved PCs off the UI thread; tests replace it. */
    java.util.concurrent.Executor savedPcReader = task -> new Thread(task, "Saved PCs").start();
    /** What the last read of the saved PCs found: any PC, and any whose PyroWave frame pace can be measured or is saved. */
    boolean anySavedPc;
    boolean anyPacePc;
    /** A saved PC offers more than stock 1400-byte video packets (MaxVideoPacket). */
    boolean anyJumboPc;
    /** A saved PC advertises NVIDIA RTX HDR or RTX Video enhancement. */
    boolean anyRtxHdrPc;
    boolean anyRtxVideoPc;
    /** A saved PC advertises per-game emulated controller overrides (GamepadOverrideVersion). */
    boolean anyGamepadOverridePc;
    /** This device exposes a MediaTek hardware video decoder (probed off the UI thread). */
    boolean hasMediaTekDecoder;
    /** This device has an AV1 hardware decoder a stream can use (probed with it). */
    boolean hasAv1Decoder;
    String searchQuery = "";
    SearchView searchView;
    String searchResultKey;
    /** Two panes (sections left, one section right): layout-television and layout-w840dp. */
    boolean twoPane;
    /** The row named by searchResultKey takes focus once selected: a deep link, or a search result picked in the content pane. */
    boolean focusRow;
    /** The page whose list came last, null before the first: with keys a new page's list takes the focus the window gave to what is over it. */
    String listedPage;

    /** The page one pane shows, by name: a section, the list of them, or a search's results. Beside its sections a wide screen has one page. */
    String shownPage() {
        return twoPane ? "" : searchQuery.isEmpty() ? String.valueOf(section) : "results";
    }

    String returnSearchQuery;
    TextView contextLabel;
    /** Pending section preview during TV D-pad rail navigation (kept on activity for test inspection). */
    String previewSection;
    /** TV Settings' rail bar and pane motion; null without the TV layout. */
    SettingsRail rail;

    /** Whether the overview shows the rows behind More settings: the user opened it, or this visit landed on one of them. */
    boolean railOpen() {
        return moreOpen.contains(RAIL);
    }

    /** More settings was chosen: the rows below it show or go, and the choice is kept for the next visit. */
    void toggleRail() {
        nav.toggleRail();
    }

    /** The main rows of a section (settings_tiers.xml); every other row of it folds. */
    static List<String> mainKeys(Context context, String section) {
        int tier;
        switch (section) {
            case SettingsEssentials.SECTION: tier = R.array.settings_tier_essentials; break;
            case "video": tier = R.array.settings_tier_video; break;
            case "display": tier = R.array.settings_tier_display; break;
            case "input": tier = R.array.settings_tier_input; break;
            case CONTROLLER_SECTION: tier = R.array.settings_tier_controller; break;
            case "audio": tier = R.array.settings_tier_audio; break;
            case "streaming": tier = R.array.settings_tier_streaming; break;
            case "app": tier = R.array.settings_tier_app; break;
            case "advanced": tier = R.array.settings_tier_advanced; break;
            case "debug": tier = R.array.settings_tier_debug; break;
            default: throw new IllegalArgumentException("No settings section " + section);
        }
        return Arrays.asList(context.getResources().getStringArray(tier));
    }

    /** Whether this row of the section sits behind its More row: not main and not the More row. */
    static boolean foldsInSection(Context context, String section, String key) {
        return section != null && key != null && !key.equals(MORE_PREFIX + section) &&
                !mainKeys(context, section).contains(key);
    }

    /** Settings at the stream's size, for a start that failed. */
    public static Intent atStreamSize(Context context) {
        return intent(context, null, PreferenceConfiguration.RESOLUTION_PREF_STRING);
    }

    /** The intent for {@link #open}; {@code section} and {@code focusKey} may be null. */
    public static Intent intent(Context context, String section, String focusKey) {
        Intent intent = new Intent(context, StreamSettings.class);
        focusKey = currentKey(focusKey);
        if (normalizeSection(section) == null && focusKey != null) section = sectionOfKey(context, focusKey);
        if (section != null) intent.putExtra(EXTRA_SECTION, section);
        if (focusKey != null) intent.putExtra(EXTRA_FOCUS_KEY, focusKey);
        return intent;
    }

    /**
     * Opens Settings on {@code section} (a key of {@link #SECTIONS}) with the setting {@code focusKey} selected.
     * Without a (known) section the one that holds the key is used, or Essentials for an unknown key; with neither the list
     * opens, beside Essentials on a wide screen. Back returns to the caller.
     */
    public static void open(Context context, String section, String focusKey) {
        Intent intent = intent(context, section, focusKey);
        if (!(context instanceof Activity)) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        context.startActivity(intent);
    }

    /** The section of the setting with this key in preferences.xml, or null for an unknown key. */
    static String sectionOfKey(Context context, String key) {
        String category = null;
        try (XmlResourceParser parser = context.getResources().getXml(R.xml.preferences)) {
            for (int event = parser.getEventType(); event != XmlPullParser.END_DOCUMENT; event = parser.next()) {
                if (event != XmlPullParser.START_TAG) continue;
                String name = parser.getAttributeValue("http://schemas.android.com/apk/res/android", "key");
                if (name == null) continue;
                if (parser.getName().equals("PreferenceCategory")) category = name;
                if (name.equals(key)) return sectionOf(category);
            }
        } catch (XmlPullParserException | IOException e) {
            LimeLog.warning("Unable to read preference keys: " + e);
        }
        return null;
    }

    static boolean isTelevision(Context context) {
        return (context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_TYPE_MASK)
                == Configuration.UI_MODE_TYPE_TELEVISION;
    }

    /** Whether custom GPU drivers can load here. The debug build's demo mode shows their screen anyway. */
    protected boolean supportsGpuDrivers() {
        return GpuDriverStore.isSupported();
    }

    /** Whether USB controllers can connect here. The debug build's demo mode shows their settings anyway. */
    protected boolean supportsUsbHost() {
        return getPackageManager().hasSystemFeature(PackageManager.FEATURE_USB_HOST);
    }

    void reloadSettings() {
        nav.reloadSettings();
    }

    ListView listOf(int container) {
        return nav.listOf(container);
    }

    ListView sectionList() {
        return nav.sectionList();
    }

    void markSection() {
        nav.markSection();
    }

    static void selectInPlace(ListView list, int position) {
        StreamSettingsNavigation.selectInPlace(list, position);
    }

    String markedRow() {
        return nav.markedRow();
    }

    void focusContentPane(ListView list) {
        nav.focusContentPane(list);
    }

    void previewSection(String key) {
        nav.previewSection(key);
    }

    void sectionRowSelected(String key) {
        nav.sectionRowSelected(key);
    }

    void activateSection(String key, boolean enter) {
        nav.activateSection(key, enter);
    }

    boolean takesFocus(boolean contentPane) {
        return nav.takesFocus(contentPane);
    }

    /**
     * Whether the list of sections shows Debug: Show debug settings is on, one of its settings is changed, or it is
     * the section shown (a link or a search result led there).
     */
    boolean debugListed() {
        return "debug".equals(section) || SettingRules.debugShown(this, PreferenceManager.getDefaultSharedPreferences(this));
    }

    /** What this device has that rows act on (SettingRules.idle). */
    SettingDevices devices() {
        if (devices == null) devices = SettingDevices.of(this);
        return devices;
    }

    /**
     * Focuses the search field, which a phone shows only then. A search left for a section or by Back comes back as it was, its
     * query and its results.
     */
    public void openSearch() {
        nav.openSearch();
    }

    void setSearchQuery(String query) {
        nav.setSearchQuery(query);
    }

    void openSearchResult(String targetSection, String key) {
        nav.openSearchResult(targetSection, key);
    }

    void rememberMore(String section, boolean open) {
        nav.rememberMore(section, open);
    }

    /** Leaves the overview's More settings open or closed for the next visit, as choosing it does. */
    @androidx.annotation.VisibleForTesting
    static void rememberRail(Context context, boolean open) {
        StreamSettingsNavigation.rememberMore(context, RAIL, open);
    }

    static String normalizeSection(String section) {
        // Restore navigation saved by versions that placed these controls in a separate section.
        if ("developer".equals(section)) return "advanced";
        if ("simple".equals(section)) return SettingsEssentials.SECTION;
        return section != null && (SettingsEssentials.SECTION.equals(section) || SettingsCustomized.SECTION.equals(section)
                || SECTIONS.containsKey(section)) ? section : null;
    }

    static int sectionTitle(String section) {
        switch (section) {
            case SettingsEssentials.SECTION: return R.string.settings_essentials;
            case SettingsCustomized.SECTION: return R.string.settings_customized;
            case "video": return R.string.settings_section_video;
            case "display": return R.string.settings_section_display;
            case "input": return R.string.settings_section_input;
            case CONTROLLER_SECTION: return R.string.settings_section_controller;
            case "audio": return R.string.settings_section_audio;
            case "streaming": return R.string.settings_section_streaming;
            case "advanced": return R.string.settings_section_advanced;
            case "debug": return R.string.settings_section_debug;
            default: return R.string.settings_section_app;
        }
    }

    static String sectionOf(String category) {
        for (Map.Entry<String, String[]> item : SECTIONS.entrySet()) {
            if (Arrays.asList(item.getValue()).contains(category)) {
                return item.getKey();
            }
        }
        return null;
    }

    void showSection(String newSection) {
        nav.showSection(newSection);
    }

    static void resetAllSettings(Context context) {
        StreamSettingsChrome.resetAllSettings(context);
    }

    /** Its chrome follows the form: a rotation into another form lays it out again. */
    @Override
    protected boolean followsForm() {
        return true;
    }

    // Framework Preference rows always get their inflater from the host activity, even when
    // the fragment's list used its own context. Dialogs clone it into their own window theme.
    private android.view.LayoutInflater preferenceInflater;

    @Override public Object getSystemService(String service) {
        if (preferenceInflater != null && LAYOUT_INFLATER_SERVICE.equals(service)) return preferenceInflater;
        return super.getSystemService(service);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        // The decoder scan the Recommended rows compare against runs on a worker, not here.
        SimpleProfile.warmCapabilities();
        // Framework fragments are recreated by super.onCreate(), before our views exist, and their lists read this.
        twoPane = getResources().getBoolean(R.bool.settings_two_pane);
        moreOpen.addAll(nav.rememberedMore());
        if (savedInstanceState != null) {
            section = normalizeSection(savedInstanceState.getString(STATE_SECTION));
            nav.unpicked = savedInstanceState.getBoolean("unpicked");
            // A wide page has to show something; one pane starts on the list.
            if (nav.unpicked && !twoPane) section = null;
            searchQuery = savedInstanceState.getString("search", "");
            returnSearchQuery = savedInstanceState.getString("return_search");
            nav.returnSearchSection = normalizeSection(savedInstanceState.getString("return_section"));
            nav.returnQuickRow = savedInstanceState.getString("return_quick_row");
            nav.lastSearchQuery = savedInstanceState.getString("last_search", "");
            searchResultKey = savedInstanceState.getString("search_result");
            ArrayList<String> open = savedInstanceState.getStringArrayList(STATE_MORE_OPEN);
            if (open != null) moreOpen.addAll(open);
            ArrayList<String> shownRows = savedInstanceState.getStringArrayList("revealed");
            if (shownRows != null) revealed.addAll(shownRows);
            controllerPart = com.limelight.ui.ControllerPart.at(savedInstanceState.getInt("controller_part"));
        } else {
            String named = getIntent().getStringExtra(EXTRA_SECTION);
            String focusKey = currentKey(getIntent().getStringExtra(EXTRA_FOCUS_KEY));
            section = normalizeSection(named);
            // A link whose section is missing or unknown finds it from the setting it names.
            String keySection = focusKey == null ? null : sectionOfKey(this, focusKey);
            if (section == null || ("advanced".equals(keySection) && "video".equals(section))
                    || ("app".equals(keySection) && com.limelight.console.OpenPlay.SETTING.equals(focusKey))) section = keySection;
            if (focusKey != null && keySection == null) LimeLog.warning("Settings link to an unknown setting: " + focusKey);
            else if (named != null && normalizeSection(named) == null) LimeLog.warning("Settings link to an unknown section: " + named);
            // A deep link names the setting to land on; it only makes sense inside a section.
            if (section != null) searchResultKey = focusKey;
            else section = twoPane || focusKey != null ? SettingsEssentials.SECTION : null;
            nav.unpicked = twoPane && named == null && focusKey == null;
            if (SettingRules.leavesWhenIdle(focusKey)) revealed.add(focusKey);
            nav.unfoldFor(keySection, focusKey);
            nav.enterPane = focusRow = searchResultKey != null;
        }
        super.onCreate(savedInstanceState);

        nav.previousPrefs = PreferenceConfiguration.readPreferences(this);
        nav.startRoot = ShellBar.root(this);
        fromShell = getIntent().getBooleanExtra(ShellBar.EXTRA_FROM_SHELL, false);

        UiHelper.setLocale(this);

        setLauncherContent(R.layout.activity_stream_settings);
        if (launcherContext() != this) preferenceInflater = getLayoutInflater().cloneInContext(launcherContext());
        twoPane = findViewById(R.id.settings_sections) != null;
        if (twoPane) {
            getWindow().getDecorView().getViewTreeObserver().addOnTouchModeChangeListener(inTouchMode -> {
                if (!inTouchMode) nav.placeFirstFocus();
            });
        }
        contextLabel = findViewById(R.id.settings_context);
        searchView = findViewById(R.id.settings_search);
        rail = SettingsRail.attach(this);
        nav.dropMisplacedPanes();
        ui.setUpGlass();
        nav.bindSearchView(searchView);
        if (twoPane && searchQuery.isEmpty()) ui.searchTakesFocus(false);
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override public void handleOnBackPressed() { nav.navigateBack(); }
        });
        ui.updateHeader();

        UiHelper.notifyNewRootView(this);
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        nav.flushPendingSearchBeforeSave();
        super.onSaveInstanceState(outState);
        nav.saveInstanceState(outState, STATE_SECTION, STATE_MORE_OPEN);
    }

    @Override
    protected void onPostResume() {
        super.onPostResume();
        nav.stateSaved = false;
        ShellBar.refresh(this);
        if (nav.renderPending) {
            nav.renderPending = false;
            reloadSettings();
        }
    }

    @Override
    protected void onDestroy() {
        Dialog.closeDialogs(this);
        nav.onDestroy();
        super.onDestroy();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        ui.handleExportLatencyResult(requestCode, resultCode, data);
    }

    @Override
    protected void onPostCreate(Bundle savedInstanceState) {
        super.onPostCreate(savedInstanceState);

        // Rotation can keep the window attached. Restore missing panes after the framework restores
        // the fragments, even when the new layout never gets another onAttachedToWindow callback.
        if (getFragmentManager().findFragmentById(R.id.stream_settings) == null
                || (twoPane && getFragmentManager().findFragmentById(R.id.settings_sections) == null)) {
            reloadSettings();
        } else {
            Display active = PreferenceConfiguration.activeDisplay(this);
            if (active == null) active = getWindowManager().getDefaultDisplay();
            nav.previousDisplayId = active != null ? active.getDisplayId() : Display.INVALID_DISPLAY;
            Display.Mode mode = active != null ? active.getMode() : null;
            nav.previousDisplayPixelCount = mode != null ? mode.getPhysicalWidth() * mode.getPhysicalHeight() : 0;
        }
    }

    @Override
    protected void onStop() {
        super.onStop();
        if (!isChangingConfigurations()) {
            ClientBackupManager.scheduleAutoSyncIfEnabled(this);
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (recreatingForForm()) return;

        // Window resizes (split screen, freeform) cross the two-pane width without recreating the activity.
        if (getResources().getBoolean(R.bool.settings_two_pane) != twoPane) {
            recreate();
            return;
        }

        Display active = PreferenceConfiguration.activeDisplay(this);
        if (active == null) active = getWindowManager().getDefaultDisplay();
        int displayId = active != null ? active.getDisplayId() : Display.INVALID_DISPLAY;
        Display.Mode mode = active != null ? active.getMode() : null;
        int pixelCount = mode != null ? mode.getPhysicalWidth() * mode.getPhysicalHeight() : 0;

        // Reload display-dependent settings whenever the activity moves to another display (e.g. external monitor
        // or DeX) or its physical panel size changes (folding/unfolding a foldable whose displayId stays DEFAULT_DISPLAY).
        if (displayId != nav.previousDisplayId || pixelCount != nav.previousDisplayPixelCount) {
            reloadSettings();
        }
    }

    @SuppressLint("MissingSuperCall") // finish() is called below; super would only add the default back handling
    @Override
    // NOTE: This will NOT be called on Android 13+ with android:enableOnBackInvokedCallback="true"
    public void onBackPressed() {
        nav.navigateBack();
    }

    private com.limelight.ui.ControllerStudioCardView visibleStudio() {
        android.app.Fragment page = getFragmentManager().findFragmentById(R.id.stream_settings);
        return page instanceof StreamSettingsFragment ? ((StreamSettingsFragment) page).visibleStudio() : null;
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        com.limelight.ui.ControllerStudioCardView card = visibleStudio();
        if (card != null) {
            card.onBluetoothPermissionResult(requestCode, grantResults);
        }
    }

    @Override
    public boolean dispatchGenericMotionEvent(android.view.MotionEvent event) {
        if (event.isFromSource(android.view.InputDevice.SOURCE_JOYSTICK)) {
            com.limelight.ui.ControllerStudioCardView card = visibleStudio();
            if (card != null) card.observe(event);
        }
        return super.dispatchGenericMotionEvent(event);
    }

    @Override
    public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        com.limelight.ui.ControllerStudioCardView card = visibleStudio();
        if (card != null) card.observe(event);
        if (nav.handlePaneKeyBeforeSuper(event)) return true;
        if (super.dispatchKeyEvent(event)) return true;
        return nav.handlePaneKeyAfterSuper(event);
    }

    static boolean showsValueAtEnd(Preference preference) {
        return StreamSettingsChrome.showsValueAtEnd(preference);
    }

    static boolean yieldsFirstFocus(Activity activity, View owner) {
        return StreamSettingsChrome.yieldsFirstFocus(activity, owner);
    }

    static CharSequence entryFor(Context context, int names, int values, String value) {
        return StreamSettingsChrome.entryFor(context, names, values, value);
    }

    public static class RootFragment extends SettingsRootFragment {
        static int positionOf(ListView list, String key) {
            return SettingsRootFragment.positionOf(list, key);
        }
    }

    public static class SettingsFragment extends StreamSettingsFragment {
        interface DecoderWidthProbe {
            int probe(Context context);
        }

        // Tests swap in their own probe and wait for the thread.
        static DecoderWidthProbe decoderWidthProbe = StreamSettingsDisplayOptions::probeDecoderWidths;

        static SettingsFragment forSection(String section) {
            SettingsFragment fragment = new SettingsFragment();
            Bundle args = new Bundle();
            args.putString(ARG_SECTION, section);
            fragment.setArguments(args);
            return fragment;
        }

        static String profilesSummary(Context context) {
            return StreamSettingsSearchAndSummaries.profilesSummary(context);
        }

        static boolean fitsPanel(String size, String panel) {
            return StreamSettingsDisplayOptions.fitsPanel(size, panel);
        }

        static void resetBitrateToDefault(SharedPreferences prefs, String res, String fps, String codec) {
            StreamSettingsDisplayOptions.resetBitrateToDefault(prefs, res, fps, codec);
        }
    }
}
