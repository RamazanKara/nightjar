/** Nightjar's in-stream Control Center and its page navigation. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.view.View;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.console.ConnectionInfo;
import com.limelight.console.NativeMenuController;
import com.limelight.nativeapi.NativeAudio;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.GameQuitTarget;
import com.limelight.nvstream.http.NvApp;

import java.util.ArrayList;
import java.util.EnumMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Supplier;

/**
 * The stream menu, shown as the Control Center over the stream ({@link ControlCenterDock}): first one row at the bottom of the game with
 * Return to stream in its middle ({@link StreamMenuLinePage}), behind its More the modules in a grid, and behind each the module's page
 * of cards and rows as the shared model sorts them ({@link ControlCenterModel}, the same one desktop Nightjar draws from).
 * Return to stream and the ways out of the session stand under every page. The overlay, the host's page,
 * the shortcuts and their editor open one level down, and Back there returns to where they were opened. Y, X, LB and RB run the
 * cards that show them, on whichever module they are. Items a host or this stream cannot use are left out.
 */
public final class StreamMenu {
    public enum Item {
        KEYBOARD, PC_KEYBOARD, SYSTEM_KEYS, OVERLAY, MICROPHONE, NIGHT_MODE, HEADPHONE_SURROUND, PARTY_MIX,
        AUDIO_HAPTICS, MIC_INPUT_DEVICE, WAVEFORM_HAPTICS,
        TOUCH_MODE, MOUSE_CURSOR, CONTROLLER_MOUSE, ONSCREEN_CONTROLS, CONTROLS_BELOW, COVER_CONTROLS, CONTROLS_LAYOUT, MIC_BUTTON, MENU_BUTTON, GAME_CONTROLS, KEYBOARD_KEYS,
        VIDEO_SCALING, DEVICE_FRAME_GENERATION, COLOR_LUT, PICTURE_POSITION, FLIP_SCREEN, ZOOM, MAGNIFIER, OVERLAY_PAGE, PICTURE_IN_PICTURE, VIDEO_OUTPUT,
        BITRATE, RATE_CHANGE, AUTOMATIC_QUALITY, AUTOMATIC_BITRATE, FRAME_GENERATION, GAME_FRAME_RATE,
        HOST_MENU, SERVER_COMMANDS, CLIPBOARD_SEND, CLIPBOARD_RECEIVE,
        USB_DEVICES, CONTROLLER_SETTINGS, GUESTS, FILES, HOST_WEB_UI, HOST_STATUS, UPDATE_HOST,
        PRIVACY_CURTAIN, STREAM_MUTE, SWITCH_DISPLAY, SCREENSHOT, KEEP_PLAYING,
        RECONNECT, DISCONNECT, CONFIRM_DISCONNECT, QUIT_GAME, END_SESSION, END_HOST_SESSION, CLOSE_GAME,
        NATIVE_PAGE, NATIVE_RESUME, SUSPEND_GAME, RESUME_GAME, SAVE_CLIP, RECORD, SHORTCUTS, CLOSE,
        OVERLAY_OFF, OVERLAY_MICRO, OVERLAY_COMPACT, OVERLAY_STATISTICS, OVERLAY_DEBUG,
        OVERLAY_TOP_LEFT, OVERLAY_TOP_RIGHT, OVERLAY_BOTTOM_LEFT, OVERLAY_BOTTOM_RIGHT,
        OVERLAY_COPY, STREAM_DIAGNOSTICS, STREAM_HEALTH, LATENCY_TEST, PROBLEM_REPORT, SPLIT_SCREEN,
        SPLIT_SELECTOR, SPLIT_LAYOUT, SPLIT_OUTPUT, SPLIT_MICROPHONE, MORE, PICTURE, FIRST_ROW;

        /** These controls can change the page's contents directly or open a picker that returns to it. */
        public boolean editsSetting() {
            return switch (this) {
                case FIRST_ROW, VIDEO_SCALING, DEVICE_FRAME_GENERATION, FRAME_GENERATION, GAME_FRAME_RATE,
                        PICTURE_POSITION, FLIP_SCREEN, ZOOM, MAGNIFIER, VIDEO_OUTPUT, SWITCH_DISPLAY,
                        BITRATE, RATE_CHANGE, AUTOMATIC_QUALITY,
                        TOUCH_MODE, CONTROLLER_MOUSE, ONSCREEN_CONTROLS, CONTROLS_BELOW, COVER_CONTROLS, MIC_BUTTON, MENU_BUTTON, USB_DEVICES,
                        PARTY_MIX, AUDIO_HAPTICS, MIC_INPUT_DEVICE, WAVEFORM_HAPTICS, SPLIT_OUTPUT, SPLIT_MICROPHONE,
                        OVERLAY_OFF, OVERLAY_MICRO, OVERLAY_COMPACT, OVERLAY_STATISTICS, OVERLAY_DEBUG,
                        OVERLAY_TOP_LEFT, OVERLAY_TOP_RIGHT, OVERLAY_BOTTOM_LEFT, OVERLAY_BOTTOM_RIGHT -> true;
                default -> false;
            };
        }
    }

    public enum Section {
        QUICK(0), INPUT(R.string.stream_section_input), DISPLAY(R.string.stream_section_display),
        QUALITY(R.string.stream_section_quality), HOST(R.string.stream_section_host), SESSION(0),
        OVERLAY_STYLE(0), OVERLAY_POSITION(R.string.overlay_position_section), DIAGNOSTICS(0), NATIVE_SESSION(R.string.native_section_session);

        public final int title;

        Section(int title) {
            this.title = title;
        }
    }

    /** {@code MAIN} is the first page and what its More leads to; the others open one level down from it. */
    public enum Page { MAIN, SHORTCUTS, EDITOR, OVERLAY, NATIVE }

    /** Exposes the Overlay and diagnostics page items for unit tests without expanding package visibility. */
    public static List<Item> overlayPageItemsForTesting(Options options) {
        return StreamMenuCatalog.items(StreamMenuCatalog.overlayPage(options));
    }

    /**
     * Remember the last module under More. An ordinary opening starts on the first page.
     * A switch to the other side of a split screen can explicitly open a module.
     */
    public static final class Session {
        String module;
        Item focused;
        boolean openModule;

        /** The next opening is on this module, at its first tile: where the other side of a split screen was. */
        public void openOn(String shown) {
            module = shown;
            focused = null;
            openModule = shown != null;
        }
    }

    /** What this stream and its host offer right now; the stream activity fills it each time the menu opens. */
    public static final class Options {
        public final NvApp.Role role;
        public final ComputerDetails host;
        /** The launch or resume that owns this stream, independent of the PC's current foreground app. */
        public GameQuitTarget gameQuitTarget = GameQuitTarget.LEGACY;
        /** Computed for this connection, including the game preference and secondary display policy. */
        public boolean disconnectQuits;
        /** The stream shows the PC's desktop, as its host says: no game runs, so Leave is its one way out. */
        public boolean leavesDesktop() {
            return role == NvApp.Role.STREAM && gameQuitTarget.isDesktop();
        }

        /** The streamed app's name for the line under the title; null leaves only the PC's name. */
        public String appName;
        /** The game's cover for the header; null leaves it out. */
        public android.graphics.Bitmap cover;
        /** The stream's bitrate for the live editor, in kbps. Zero leaves the slider out. */
        public int bitrateKbps;
        /** Whether the active stream uses PyroWave (extends the bitrate slider up to 8 Gbps). */
        public boolean bitratePyroWave;
        /** This device's limit for mobile data, in kbps, where the slider ends; 0 for none. */
        public int bitrateLimitKbps;
        /**
         * Sends a bitrate the slider settled on and answers the rate the slider is to show: the one sent, or the one still applied
         * when nothing could be sent. With no way to send it the slider is left out.
         */
        public java.util.function.IntUnaryOperator bitrateChange;
        /** A bitrate the player set, or an Undo of one, is still on its way: {@link #bitrateKbps} may not say it yet. */
        public boolean bitrateBusy;
        /**
         * Undo: who sets the bitrate, and to which one, as they were (0 leaves the rate to them). It counts over what is still on its
         * way, and whatever the player sets after it counts over this. Null sends both through {@link #bitrateModeChange} and
         * {@link #bitrateChange}.
         */
        public java.util.function.ObjIntConsumer<StreamMenuModel.LiveBitrate> bitrateRestore;
        /** The PC has not said yet what it counts the stream's bitrate as: the slider shows it disabled. */
        public boolean bitrateWaiting;
        /** The row under the slider for a bitrate the player set, in its words of now; it answers null for no row. */
        public java.util.function.Supplier<CharSequence> startBitrateText;
        /** Keeps that bitrate for the next streams. */
        public Runnable startBitrateKeep;
        public boolean canSendInput = true;
        /** Whether the system keys go to the PC; null where the row is left out (no keyboard, a TV). */
        public Boolean systemKeys;
        public boolean microphoneOffered, microphoneMuted;
        /** Client-side audio-to-haptics live sheet availability and active state. */
        public boolean audioHapticsAvailable, audioHapticsEnabled;
        /** Mid-stream Android microphone input device switcher availability. */
        public boolean micInputSwitcherAvailable;
        /** USB waveform haptics & PCM-to-rumble fallback status/test sheet availability. */
        public boolean waveformHapticsAvailable;
        /** The stream has a microphone button (not on a remote monitor), and whether it shows (its setting is on). */
        public boolean micButtonAvailable, micButtonShown;
        /** The stream has a floating menu button, and whether it shows (its setting is on). */
        public boolean menuButtonAvailable, menuButtonShown;
        /** The stream's size, frame rate, Moonlight video format bits and HDR, for the header's mode line; 0 while unknown. */
        public int streamWidth, streamHeight, streamFps, videoFormat;
        public boolean hdr;
        public boolean overlayShown;
        public String overlayMode = PerformanceOverlay.MODE_COMPACT;
        /** The corner the overlay sits in, as stored under {@code performance_overlay_position}. */
        public String overlayPosition = OverlayPlacement.Corner.TOP_LEFT.key;
        /** The overlay's opacity in percent, for the slider under its modes. */
        public int overlayOpacity = PerformanceOverlay.OPACITY_DEFAULT;
        /** Shows and saves an opacity the slider moved to, at once; null leaves the slider out. */
        public java.util.function.IntConsumer overlayOpacityChange;
        /** The overlay's size in percent, 0 for Automatic, for the slider beside its opacity. */
        public int overlaySize;
        /** Shows and saves a size the slider moved to, at once; null leaves the slider out. */
        public java.util.function.IntConsumer overlaySizeChange;
        /** Opens the 4-style / per-metric / HDR-contrast HUD customization dialog. */
        public Runnable overlayCustomize;
        /** False while video plays on an external display and this device is the touchpad. */
        public boolean localOutput = true;
        public boolean mouseConnected, cursorVisible;
        /** A controller is connected, and whether it drives the mouse now. */
        public boolean controllerMouseAvailable, controllerMouseOn;
        public boolean coverAvailable, coverEnabled;
        public boolean onscreenControls, controlsBelow, gameControls, keyboardKeysShown;
        /** Name of the active saved touch layout preset, or null when using a custom/default layout (#302). */
        public String activePadPresetName;
        /** Opens the quick saved-preset switcher when on-screen controls are active and >= 1 preset exists (#302). */
        public Runnable padPresetSwitch;
        /** The controllers as players, for Controller; null without any. */
        public com.limelight.binding.input.PlayerSource players;
        /** Stretching can change live: local MediaCodec video without an upscaler. */
        public boolean scalingAvailable;
        /** Session-only 3D color LUT A/B toggle when a LUT-capable presenter has a LUT loaded. */
        public boolean colorLutAvailable, colorLutEnabled;
        /** The picture can be moved by hand, and a landscape window flipped over: video on this phone's own screen. */
        public boolean picturePositionAvailable, flipAvailable;
        public boolean zoomEnabled;
        public boolean zoomed;
        /** The magnifier is over the stream. */
        public boolean magnifierOpen;
        public boolean pictureInPicture;
        public boolean externalDisplays;
        /** The host can change resolution and frame rate in place, which automatic quality needs. */
        public boolean automaticQuality;
        public boolean automaticBitrateOn;
        public boolean keepBitrateOn;
        public java.util.function.Consumer<StreamMenuModel.LiveBitrate> bitrateModeChange;
        /** The host offered 0x553C rate changes to this Rust stream: bitrate and frame rate change in one dialog. */
        public boolean rateChange;
        /** The device's rate-change controller is available on this stream. */
        public boolean rateChangeBitrate;
        public boolean frameRateAutomatic;
        /** The host's web UI address is known for this stream. */
        public boolean webUiAddress;
        /** A native API host lets this device close the game (the host control permission); without it Quit app does. */
        public boolean nativeHostControl;
        /** The PC checks the launch again when restoring display and sound. */
        public boolean nativeRestorePc;
        /** The host's native API offers its own menu in the stream ({@code session.couch_menu}). */
        public boolean hostMenu;
        /** The host takes USB devices or says what is missing, and this device has USB ports (Rust engine only). */
        public boolean usbForwarding;
        /** The host lets other devices join this game as guests and this device manages them ({@code session.guests}). */
        public boolean sessionGuests;
        /** The host's native API carries clipboard images ({@code clipboard.image}). */
        public boolean imageClipboard;
        /** The host offers night mode and headphone surround for this device's stream ({@code audio.*}). */
        public boolean nightModeOffered, headphoneSurroundOffered;
        /** The host offers Couch Party Audio ({@code HostCapabilities.Feature.PARTY_AUDIO}). */
        public boolean partyAudioOffered;
        /** The host's last Quick Suspend state offers a tile: Resume game while the game is paused, Suspend game otherwise. */
        public boolean quickSuspendOffered, quickSuspendPaused;
        /** What the host last said about them (GET /audio); null until it answered. */
        public NativeAudio hostAudio;
        /** The host offers them but GET /audio failed: the first page says so in a line. */
        public boolean hostAudioUnread;
        /** Who places the sound around the player, on Audio; null with Spatial sound off. */
        public String spatialSound;
        /** This device places it: the PC's own switch for headphones would place it twice. */
        public boolean spatialSoundByDevice;
        /** Host, codec, size, bitrate and link for the native page; null leaves the connection facts out. */
        public ConnectionInfo connection;
        /** What the stream said when it started (the launch notice), in its own words; null or empty for nothing. */
        public String launchNotice;
        /** What this device and the PC say is wrong with the stream right now, in this app's words; null for nothing. */
        public String problems;
        /** A reconnect helps against {@link #problems}: the first page offers one beside them. */
        public boolean problemsReconnect;
        /** The PC says that the picture stopped or its display is lost: the stream struggles, whatever was measured. */
        public boolean pictureGone;
        /** How the stream does as the performance overlay measures it, for the first page's light. */
        public com.limelight.binding.video.PerformanceOverlay.Health health = com.limelight.binding.video.PerformanceOverlay.Health.UNKNOWN;
        /** What the PC says about the picture's colours, under {@link #problems}, each with its button. */
        public List<com.limelight.nativeapi.StreamProblems.Colour> colours = java.util.Collections.emptyList();
        /** Runs a button of {@link #colours}. */
        public java.util.function.Consumer<com.limelight.nativeapi.StreamProblems.Colour> colourPress;
        /** The PC's video encoder load in percent as the statistics show it ({@code "12.5"}); null while it reports none. */
        public String encoderLoad;
        /** The later PC features this PC advertises, by the model's gate names; a card of theirs shows only when named. */
        public java.util.Set<String> gates = java.util.Collections.emptySet();
        /** Instant Replay on a host that offers Stream DVR for this stream, its cards on Clips; null leaves it out. */
        public StreamMenuDvrSection dvr;
        /** Newer host version installable in-app ({@code Feature.HOST_UPDATE}); null leaves out the update banner. */
        public String hostUpdateVersion;
        /** Live physical monitor privacy curtain ({@code HostCapabilities.Feature.PRIVACY_CURTAIN}). */
        public boolean privacyCurtainOffered;
        public com.limelight.nativeapi.NativePrivacyCurtain.Status privacyCurtainStatus;
        public boolean privacyCurtainUnread;
        public boolean privacyCurtainBusy;
        /** Frame generation on this device can be chosen: not in split screen, which has none. */
        public boolean deviceFrameGeneration;
        /** The current device frame generation choice for the unified Frame generation entry. */
        public com.limelight.preferences.FrameGenerationChoice deviceFrameGenerationChoice
                = com.limelight.preferences.FrameGenerationChoice.OFF;
        /** Lossless Scaling on the PC ({@code HostCapabilities.Feature.FRAME_GENERATION}); null leaves it out. */
        public StreamMenuFrameGeneration frameGeneration;
        /** Client-side local stream audio volume (0..100) and mute (works on every host). */
        public int streamVolumePct = 100;
        public boolean streamAudioMuted;
        /** False when compressed AC-3/E-AC-3 passthrough is active (disables volume slider; mute still works). */
        public boolean streamVolumeSupported = true;
        /** Applies client-side local stream volume (0..100); null hides the Stream volume slider. */
        public java.util.function.IntConsumer streamVolumeChange;
        /** Enables client-side local stream mute card in the Audio tab. */
        public boolean streamMuteAvailable;
        /** Live mid-stream monitor switcher snapshot ({@code HostCapabilities.Feature.MONITOR_SWITCH}). */
        public com.limelight.nativeapi.NativeDisplays.Response monitorDisplays;
        /** Enables in-stream pure video surface screenshot card in the Quick tab (API 26+). */
        public boolean screenshotAvailable;
        /** Split screen: a second PC beside this stream, or, on a split screen side, the sides' players and bitrate. */
        public boolean splitScreenOffered;
        /** The split screen this stream is a side of, or null when it has the screen to itself. */
        public Split split;
        /** A call on this device paused the sound and the microphone; Keep playing turns them on again when offered. */
        public boolean callPaused, keepPlayingOffered;

        public Options(NvApp.Role role, ComputerDetails host) {
            this.role = role;
            this.host = host;
        }

        boolean mediaStream() {
            return role != NvApp.Role.INPUT_ONLY;
        }
    }

    public static final class Entry {
        public final Section section;
        public final Item item;
        public final int label;
        public final int icon;
        /** For toggles and choices; null for plain actions. */
        public final Boolean checked;
        /** In the error colour: it ends the PC's game or session. */
        public final boolean destructive;

        Entry(Section section, Item item, int label, int icon, Boolean checked, boolean destructive) {
            this.section = section;
            this.item = item;
            this.label = label;
            this.icon = icon;
            this.checked = checked;
            this.destructive = destructive;
        }

        /** A setting returns here, while quick toggles can update their cards in place. */
        public boolean keepsMenuOpen() {
            return item.editsSetting() || quickToggle();
        }

        private boolean quickToggle() {
            return item == Item.SYSTEM_KEYS || item == Item.OVERLAY || item == Item.MICROPHONE || item == Item.NIGHT_MODE
                    || item == Item.HEADPHONE_SURROUND || item == Item.COLOR_LUT
                    || item == Item.PRIVACY_CURTAIN || item == Item.STREAM_MUTE;
        }

        public boolean opensPage() {
            return pageOf(item) != null;
        }

        @Override
        public String toString() {
            return section + ":" + item;
        }
    }

    /** The item a tile on the Hold Start wheel runs on this stream, by the shared model's id; null when it has none now. */
    public static Item offeredTile(Activity activity, Options o, String id) {
        if (id.equals(StreamMenuCatalog.id(Item.SHORTCUTS))) return o.canSendInput ? Item.SHORTCUTS : null;
        // Keep the old id as a shortcut to the one editor, only where Auto was offered.
        if (id.equals(StreamMenuCatalog.id(Item.AUTOMATIC_BITRATE))) {
            if (!StreamMenuCatalog.canAuto(o) && !o.automaticBitrateOn) return null;
            id = StreamMenuCatalog.id(Item.BITRATE);
        }
        List<Entry> offered = StreamMenuCatalog.pageEntries(activity, Page.MAIN, o);
        Entry entry = StreamMenuCatalog.find(offered, id);
        // Quality and Quit game are one choice each, and the stream has one of the two (stream_menu::resolve_buttons).
        if (entry == null && id.equals(StreamMenuCatalog.id(Item.BITRATE))) entry = find(offered, Item.RATE_CHANGE);
        if (entry == null && id.equals(StreamMenuCatalog.id(Item.QUIT_GAME))) entry = find(offered, Item.CLOSE_GAME);
        return entry == null ? null : entry.item;
    }

    private static Entry find(List<Entry> offered, Item item) {
        return StreamMenuCatalog.find(offered, StreamMenuCatalog.id(item));
    }

    /** Whether this device's Control Center ever has the tile: a TV has none for touch. */
    public static boolean deviceHasTile(Context context, String id) {
        if (!StreamMenuCatalog.television(context)) return true;
        for (Item item : StreamMenuCatalog.TOUCH_ONLY) if (StreamMenuCatalog.id(item).equals(id)) return false;
        return true;
    }

    /** The page an item opens inside the menu, or null for one that runs. */
    public static Page pageOf(Item item) {
        switch (item) {
            case NATIVE_PAGE: return Page.NATIVE;
            case SHORTCUTS: return Page.SHORTCUTS;
            case OVERLAY_PAGE: return Page.OVERLAY;
            default: return null;
        }
    }

    /** Shows a page a level down, as its card does. */
    public void open(Page target) {
        render(target, options.get(), null, false);
    }

    /** A wheel shortcut opens the live control on Picture, as the first page's tile does where it cannot set the bitrate itself. */
    public void openQuality(Item item) {
        if (item != Item.BITRATE && item != Item.RATE_CHANGE) return;
        if (rows.containsKey(item)) returnTo = item;
        select(ControlCenterModel.PICTURE);
        StepSlider slider = modulePage.bitrateSlider();
        android.view.View target = slider != null && slider.isEnabled() ? slider : modulePage.bitrateSelection();
        if (target == null) target = rows.get(item);
        if (target == null) return;
        dock.setStartFocus(target);
        if (!target.isInTouchMode()) target.requestFocus();
    }

    public static int title(NvApp.Role role) {
        return StreamMenuCatalog.title(role);
    }

    public static List<Entry> mainPage(Options o) {
        return StreamMenuCatalog.mainPage(o);
    }

    /**
     * The row D-pad focus starts on: the first that doesn't end the stream, so OK pressed right after opening the
     * menu never disconnects or quits.
     */
    public static Item firstFocus(List<Entry> entries) {
        return StreamMenuCatalog.firstFocus(entries);
    }

    /**
     * The native page's actions: Resume closes the menu, Disconnect leaves the session suspended, End session
     * ends it, and the game is closed with Close game when this device has host control, else with Quit app.
     * The connection facts and the Radeon panel follow them.
     */
    public static List<Entry> nativePage(Options o) {
        return StreamMenuCatalog.nativePage(o);
    }

    public static List<Entry> overlayPage(Options o) {
        return StreamMenuCatalog.overlayPage(o);
    }

    /** A split screen's two sides, for the one Control Center they share and its split screen module. */
    public static final class Split {
        /** Each side's name with its game, the first side first. */
        public final String[] names = new String[2];
        /** The side this Control Center acts on. */
        public int shown;
        /** Shows the other side, on the module with this key. */
        public java.util.function.Consumer<String> showOther;
        /** The first side's share of the bitrate, in percent, how it reads, and its change. */
        public int share;
        public java.util.function.IntFunction<String> shareText;
        public java.util.function.IntConsumer shareChange;
        /** What cutting the screen the other way is called; 0 where this device cannot. */
        public int layoutLabel;
        /** The shown side's sound output as chosen; null where it plays none. Its microphone, or that it is off. */
        public String output, microphone;
        /** The shown side's PC hears a microphone, so another can be picked. */
        public boolean microphoneOn;
    }

    /** Runs a chosen item. Items that close the menu run once it is gone. */
    public interface Listener {
        void onStreamMenuItem(Item item);
    }

    /** The user's own shortcuts: kept by the app (KeyboardShortcuts), shown and edited in the menu. */
    public interface Shortcuts {
        List<KeyboardShortcuts.Shortcut> saved();

        void save(List<KeyboardShortcuts.Shortcut> shortcuts);

        /** Closes the menu and presses {@code keys} on the PC once the stream has focus again. */
        void send(int[] keys);
        default void send(KeyboardShortcuts.Shortcut shortcut) { send(shortcut.keys()); }
    }

    static final List<String> FALLBACK_FOOTER = StreamMenuCatalog.FALLBACK_FOOTER;

    /** Set by a test for a controller that is there (true) or not (false); null asks Android. */
    static Boolean gamepadForTest;

    /** When it was asked for, in elapsed realtime: the time the first opening takes goes into the log. */
    private final long askedAt;
    private final Activity activity;
    private final Supplier<Options> options;
    private final Listener listener;
    private final Shortcuts shortcuts;
    private final Session session;
    private final ControlCenterDock dock;
    private final ControlCenterPage view;
    private final StreamMenuModulePage modulePage;
    private final StreamMenuLinePage linePage;
    private final StreamMenuShortcutsPage shortcutsPage;
    private final Map<Item, MaterialButton> rows = new EnumMap<>(Item.class);
    private Page page = Page.MAIN;

    /** Where {@link Page#MAIN} is: its row, the row as the picture's slider, the modules behind More, or a module's page. */
    private enum At { ROW, SLIDER, MODULES, MODULE }

    private At at = At.ROW;
    // Back goes from a module's page to the modules only where the way there led over them.
    private boolean overModules;
    private Item returnTo = Item.MORE;
    private String module = ControlCenterModel.QUICK;
    private List<String> modules = new ArrayList<>();
    private List<Entry> entries = new ArrayList<>();
    private final NativeMenuController radeon;
    private RadeonPanelView radeonView;
    private ControlCenterModel.Dock model;
    // What the page was built from, so a refresh can tell a changed state from items that came or went.
    private List<Item> offeredItems = new ArrayList<>();
    private TextView failure;

    public StreamMenu(Activity activity, Supplier<Options> options, Listener listener) {
        this(activity, options, listener, null, null, null);
    }

    public StreamMenu(Activity activity, Supplier<Options> options, Listener listener, NativeMenuController radeon) {
        this(activity, options, listener, radeon, null, null);
    }

    public StreamMenu(Activity activity, Supplier<Options> options, Listener listener, NativeMenuController radeon, Shortcuts shortcuts) {
        this(activity, options, listener, radeon, shortcuts, null);
    }

    /**
     * {@code radeon} reads and writes the host's Radeon settings for the native page; null leaves the panel out.
     * {@code shortcuts} enables the Shortcuts page from Quick. Null leaves its card out. {@code session}
     * keeps the module and card it was left on for the next opening; null forgets them.
     */
    public StreamMenu(Activity activity, Supplier<Options> options, Listener listener, NativeMenuController radeon,
                      Shortcuts shortcuts, Session session) {
        askedAt = android.os.SystemClock.elapsedRealtime();
        this.activity = activity;
        this.options = options;
        this.listener = listener;
        this.radeon = radeon;
        this.shortcuts = shortcuts;
        this.session = session;
        Options current = options.get();
        dock = new ControlCenterDock(activity, activity.getString(title(current.role)));
        view = dock.page();
        dock.setOnClosed(this::stopRadeon);
        dock.setKeyHandler(this::hotkey);
        dock.setNavigation(this::enter, this::step);
        StreamMenuModulePage.Host host = new StreamMenuModulePage.Host() {
            @Override public void refresh() { StreamMenu.this.refresh(); }

            @Override public Options current() {
                return options.get();
            }

            @Override public void choose(Entry entry) {
                StreamMenu.this.choose(entry);
            }

            @Override public void put(Entry entry, MaterialButton row) {
                rows.put(entry.item, row);
                entries.add(entry);
            }

            @Override public void send(KeyboardShortcuts.Shortcut shortcut) {
                shortcuts.send(shortcut);
            }

            @Override public void addShortcut() {
                shortcutsPage.edit(null);
            }
        };
        modulePage = new StreamMenuModulePage(activity, dock.getContext(), view, host);
        linePage = new StreamMenuLinePage(activity, dock, host, () -> open(Page.OVERLAY), this::back);
        // The player's last step on the slider still counts as they close the menu, and not where the stream closes it.
        dock.setOnLeaving(() -> linePage.leave(true));
        shortcutsPage = new StreamMenuShortcutsPage(activity, view, shortcuts, this::back,
                () -> render(Page.SHORTCUTS, options.get(), null, false),
                () -> render(Page.EDITOR, options.get(), null, false));
        if (session != null && session.module != null) {
            module = session.module;
            if (session.openModule) at = At.MODULE;
            session.openModule = false;
        }
        render(Page.MAIN, current, null, false);
    }

    // The panel polls the host only while its page is on screen.
    private void stopRadeon() {
        if (radeonView != null) {
            radeonView.detach();
            radeonView = null;
        }
        if (radeon != null) radeon.stop();
    }

    // The module and the card the focus is on, for the next time it opens in this stream. It never starts on a way out.
    private void remember() {
        if (session == null || (page == Page.MAIN && at != At.MODULE)) return;
        session.module = module;
        Item focused = page == Page.MAIN ? currentFocusedItem() : null;
        session.focused = null;
        for (Entry entry : entries) {
            if (entry.item == focused && entry.section != Section.SESSION && !entry.destructive) session.focused = focused;
        }
    }

    /** The Control Center's window. */
    public ControlCenterDock sheet() {
        return dock;
    }

    public Page page() {
        return page;
    }

    public List<Entry> entries() {
        return entries;
    }

    /** The card or row for an item on the page that shows, or under it; null when it is elsewhere or left out. */
    public MaterialButton row(Item item) {
        return rows.get(item);
    }

    /**
     * The card or row for an item wherever the Control Center has it: switches to its module.
     * Null for an item this stream leaves out, or one on a subpage that is not open.
     */
    public MaterialButton reveal(Item item) {
        // The first page's way to the bitrate and to the overlay's page leads to their own rows, as does one it has no room for.
        if (rows.get(item) != null && (page != Page.MAIN || at == At.MODULE || (linePage.shows(rows.get(item)) && item != Item.BITRATE
                && item != Item.RATE_CHANGE && item != Item.RECONNECT && item != Item.OVERLAY_PAGE))) {
            return rows.get(item);
        }
        String holder = model == null ? null : model.moduleOf(StreamMenuCatalog.id(item));
        if (holder == null) holder = localModuleOf(item);
        if (holder == null || !modules.contains(holder)) return null;
        if (at != At.MODULE || page != Page.MAIN || !holder.equals(module)) {
            goTo(holder);
            render(Page.MAIN, options.get(), null, false);
        }
        return rows.get(item);
    }

    // What only this client has, on every host: the shared model does not sort it.
    private static String localModuleOf(Item item) {
        switch (item) {
            case SCREENSHOT:
            case UPDATE_HOST:
            case KEEP_PLAYING: return ControlCenterModel.QUICK;
            case SWITCH_DISPLAY:
            case DEVICE_FRAME_GENERATION:
            case GAME_FRAME_RATE: return ControlCenterModel.PICTURE;
            case STREAM_MUTE: return ControlCenterModel.AUDIO;
            case PRIVACY_CURTAIN: return ControlCenterModel.PC;
            case SPLIT_SCREEN:
            case SPLIT_SELECTOR:
            case SPLIT_LAYOUT:
            case SPLIT_OUTPUT:
            case SPLIT_MICROPHONE: return ControlCenterModel.SPLIT;
            default: return null;
        }
    }

    /** The Control Center as the shared model sorted it; null when the model failed. */
    public ControlCenterModel.Dock dock() {
        return model;
    }

    /** The module whose page shows, by the model's key; behind the first page the one shown last. */
    public String module() {
        return at == At.SLIDER ? ControlCenterModel.PICTURE : module;
    }

    /** The first page and Quick both show current stream warnings. */
    public boolean showsProblems() {
        return page == Page.MAIN && (onLine() || (at == At.MODULE && ControlCenterModel.QUICK.equals(module)));
    }

    // The first page: its row of tiles or the picture's slider in it.
    private boolean onLine() {
        return at == At.ROW || at == At.SLIDER;
    }

    /** The modules that have something for this stream, in order. */
    public List<String> modules() {
        return new ArrayList<>(modules);
    }

    /** The first page's row, Return to stream first, or the cards of the module's page in order; null on a page a level down. */
    public TileGrid grid() {
        return page != Page.MAIN ? null : dock.line() != null ? dock.line() : modulePage.grid();
    }

    /** The line saying why the menu could not be laid out, or null when it could. */
    public TextView failure() {
        return failure;
    }

    /** Back retraces the path to the first page before dismissing the menu. */
    public void back() {
        switch (page) {
            case MAIN:
                if (onLine() && at == At.ROW) {
                    dock.dismiss();
                } else if (at == At.MODULE && overModules) {
                    remember();
                    at = At.MODULES;
                    render(Page.MAIN, options.get(), null, false);
                } else {
                    if (at == At.MODULE) remember();
                    at = At.ROW;
                    render(Page.MAIN, options.get(), returnTo, false);
                    returnTo = Item.MORE;
                }
                return;
            case EDITOR: render(Page.SHORTCUTS, options.get(), null, false); return;
            case NATIVE: render(Page.MAIN, options.get(), Item.NATIVE_PAGE, false); return;
            case OVERLAY: render(Page.MAIN, options.get(), Item.OVERLAY_PAGE, false); return;
            default: render(Page.MAIN, options.get(), Item.SHORTCUTS, false);
        }
    }

    // From here Back leads over the modules if this did, else straight to the first page.
    private void goTo(String target) {
        overModules = at == At.MODULES || (at == At.MODULE && overModules);
        at = At.MODULE;
        module = target;
    }

    /** Shows a module's page. One with nothing for this stream changes nothing. */
    public void select(String target) {
        if (!modules.contains(target) || (at == At.MODULE && target.equals(module) && page == Page.MAIN)) return;
        goTo(target);
        render(Page.MAIN, options.get(), null, false);
    }

    // A module's tile was pressed: its page opens on the card it was left on.
    private void enter(String target) {
        Item last = session != null && target.equals(session.module) ? session.focused : null;
        select(target);
        MaterialButton card = last == null ? null : rows.get(last);
        dock.setStartFocus(card);
        if (card != null && !card.isInTouchMode()) card.requestFocus();
    }

    /** To the next module shown or the one before (LB/RB, the triggers, an arrow, a swipe), stopping at both ends. */
    public void step(boolean forward) {
        if (model == null || modules.isEmpty()) return;
        int now = modules.indexOf(module);
        if (now < 0) {
            select(modules.get(0));
            return;
        }
        int to = forward ? Math.min(now + 1, modules.size() - 1) : Math.max(0, now - 1);
        if (at != At.MODULE || to != now) select(modules.get(to));
    }

    private void render(Page target, Options read, Item focus, boolean focusSlider) {
        dock.setOnClosing(() -> {
            linePage.leave(false);
            remember();
        });
        Options o = linePage.leave(true) ? options.get() : read;
        linePage.see(o);
        page = target;
        stopRadeon();
        view.clear();
        rows.clear();
        entries = new ArrayList<>();
        modulePage.clear();
        linePage.clear();
        shortcutsPage.clearViews();
        shortcutsPage.setHostPlatform(o.host != null ? o.host.hostPlatform : null);
        failure = null;
        // A remote has no face buttons: the caps show only while a controller could press them.
        boolean caps = capsShown();
        dock.setCapsShown(caps);
        List<Entry> offered = offered(o);
        offeredItems = StreamMenuCatalog.items(offered);
        List<KeyboardShortcuts.Shortcut> saved = shortcuts != null && o.canSendInput ? shortcuts.saved() : null;
        Map<String, String> labels = null;
        String refused = null;
        try {
            model = ControlCenterModel.dock(StreamMenuCatalog.offers(offered), saved == null ? null : saved.size(),
                    buttonChoices(activity), o.gates);
            labels = StreamMenuModel.labels();
        } catch (StreamMenuModel.Refused e) {
            LimeLog.warning("Stream menu: the model failed: " + e.getMessage());
            model = null;
            labels = null;
            refused = String.valueOf(e.getMessage());
        }
        setModules(modulesOf(offered, o));
        if (model == null) at = At.ROW;
        if (at == At.SLIDER && !StreamMenuLinePage.editable(o)) at = At.ROW;
        dock.setModules(modules, module, states(o));
        dock.setPicture(o.streamWidth, o.streamHeight);
        dock.setSides(o.split == null ? null : o.split.names, o.split == null ? 0 : o.split.shown, this::showOtherSide);
        String[] header = header(target, o);
        dock.setHeading(header[0]);
        dock.setSubtitle(header[1]);
        ControlCenterFavorites favorites = target == Page.MAIN && at == At.ROW ? ControlCenterFavorites.read(activity) : null;
        dock.compactFirstPage = favorites != null && favorites.compact;
        dock.setLevel(target != Page.MAIN || at != At.ROW ? this::back : null, target != Page.MAIN ? ControlCenterDock.Level.PAGE
                : at == At.MODULES ? ControlCenterDock.Level.MODULES : at == At.MODULE || model == null ? ControlCenterDock.Level.MODULE
                : ControlCenterDock.Level.LINE);
        if (target == Page.MAIN && model == null) renderWithoutModel(offered, o, refused);
        else if (target == Page.MAIN && at == At.ROW) linePage.render(o, offered, model, labels, caps, favorites);
        else if (target == Page.MAIN && at == At.SLIDER) linePage.renderPicture(o, offered, model, labels, caps);
        else if (target == Page.MAIN && at == At.MODULE) modulePage.render(pageOf(module), o, offered, labels, saved, caps);
        else if (target == Page.MAIN) dock.showModules();
        else if (target == Page.SHORTCUTS) failure = shortcutsPage.renderShortcuts();
        else if (target == Page.EDITOR) failure = shortcutsPage.renderEditor();
        else if (target == Page.OVERLAY) renderOverlay(o);
        else renderList(nativePage(o));
        if (target == Page.NATIVE) addNativeFacts(o);
        if (target == Page.MAIN && at == At.MODULE && ControlCenterModel.QUICK.equals(module)) {
            put(StreamMenuCatalog.action(Section.QUICK, Item.FIRST_ROW, R.string.title_control_center_favorites, R.drawable.ic_edit),
                    view.addAction(activity.getString(R.string.title_control_center_favorites)));
        }
        if (target == Page.MAIN && at == At.SLIDER) {
            // Undo and Done stand where the ways out do; Back returns to the row that has those.
            dock.setPrimary(null);
        } else {
            addFooter(offered, model == null ? FALLBACK_FOOTER : model.footer, labels, o);
        }
        dock.fitLine();
        if (target == Page.MAIN && at == At.ROW && model != null && o.mediaStream()) rows.putIfAbsent(Item.OVERLAY_PAGE, dock.line().pill.facts);
        dock.focusFirstAction();
        if (target == Page.MAIN && at == At.SLIDER) linePage.focusSlider();
        StepSlider slider = modulePage.bitrateSlider() != null ? modulePage.bitrateSlider() : modulePage.volumeSlider();
        if (focusSlider && slider != null && !slider.isInTouchMode()) {
            slider.requestFocus();
        } else {
            MaterialButton focused = focus == null ? null : rows.get(focus);
            if (focused != null && !focused.isInTouchMode()) focused.requestFocus();
        }
    }

    private List<String> modulesOf(List<Entry> offered, Options o) {
        List<String> found = new ArrayList<>();
        if (model != null) {
            for (String key : ControlCenterModel.MODULES) {
                if (StreamMenuModulePage.shows(pageOf(key), offered, o)) found.add(key);
            }
        }
        if (found.isEmpty()) found.add(ControlCenterModel.QUICK);
        return found;
    }

    private void setModules(List<String> found) {
        modules = found;
        if (!modules.contains(module)) module = modules.get(0);
    }

    // The title and the line under it: the game, More or the module, over the stream's mode; a page a level down has its own name.
    private String[] header(Page target, Options o) {
        if (target == Page.EDITOR) return new String[] {activity.getString(shortcutsPage.editorHeading()), null};
        if (target != Page.MAIN) return new String[] {activity.getString(StreamMenuCatalog.heading(target, o)), null};
        String[] header = header(o);
        int name = at == At.MODULES ? R.string.stream_tile_more : at == At.MODULE ? ControlCenterCards.label(module) : 0;
        return name == 0 ? header : new String[] {activity.getString(name), header[1]};
    }

    // What a module says of the stream on its tile: only what this device or the PC really reported.
    private Map<String, CharSequence> states(Options o) {
        Map<String, CharSequence> states = new java.util.HashMap<>();
        if (o.mediaStream()) states.put(ControlCenterModel.PICTURE, linePage.rate(o));
        if (o.streamVolumeChange != null || o.streamAudioMuted) states.put(ControlCenterModel.AUDIO, StreamMenuLinePage.volume(activity, o));
        if (o.quickSuspendPaused) states.put(ControlCenterModel.POWER, activity.getString(R.string.console_badge_suspended));
        if (o.padPresetSwitch != null) states.put(ControlCenterModel.CONTROLLER, o.activePadPresetName);
        states.put(ControlCenterModel.SPLIT, ControlCenterCards.switchState(activity, o.split != null));
        return states;
    }

    // A module this client alone has something for, such as the volume on Audio, has no page in the model.
    private ControlCenterModel.Page pageOf(String key) {
        ControlCenterModel.Page known = model.page(key);
        return known != null ? known : new ControlCenterModel.Page(key, new ArrayList<>(), new ArrayList<>());
    }

    // What the stream offers: the entries it can use, and the shortcuts where they can be sent.
    private List<Entry> offered(Options o) {
        List<Entry> list = StreamMenuCatalog.pageEntries(activity, Page.MAIN, o);
        if (shortcuts != null && o.canSendInput) {
            list.add(StreamMenuCatalog.action(Section.QUICK, Item.SHORTCUTS, R.string.stream_menu_shortcuts, R.drawable.ic_shortcut));
        }
        return list;
    }

    // Without the model the stream still runs: the page says why, and every entry stays reachable as a plain list, in
    // this client's order and words, above the ways out. Those stay the model's two; Reconnect and End session join the list.
    private void renderWithoutModel(List<Entry> offered, Options o, String why) {
        failure = view.addNote(view.addGroup(), activity.getString(R.string.stream_menu_model_failed, why), true);
        List<Entry> plain = new ArrayList<>();
        for (Entry entry : offered) {
            if (FALLBACK_FOOTER.contains(StreamMenuCatalog.id(entry.item))) continue;
            if (modulePage.addBitrate(o, entry, null)) continue;
            plain.add(entry);
        }
        addRows(plain);
        entries.addAll(plain);
        if (!plain.isEmpty()) view.setFirstAction(rows.get(firstFocus(plain)));
    }

    /** The view of the model's card at this index on the module's page. */
    android.view.View cell(int index) {
        return modulePage.cell(index);
    }

    /**
     * The stream's bitrate while the menu is open: the slider and the bitrate row show it, without sending anything,
     * and the slider is usable or disabled (while the PC has not said what it counts the bitrate as).
     */
    public void showBitrate(int kbps, boolean usable) {
        modulePage.showBitrate(kbps, usable);
        linePage.showBitrate(kbps, usable);
    }

    public void refreshBitrate() {
        if (!dock.isShowing()) return;
        Options o = options.get();
        if (modulePage.bitrateSlider() != null) modulePage.refreshBitrate(o, true);
        else if (dock.line() != null && linePage.matches(o)) linePage.refresh(o);
        else if (dock.line() != null) refresh();
    }

    /** The tile under the slider says whether the next streams start with the bitrate the player set. */
    public void showStartBitrate() {
        modulePage.showStartBitrate();
    }

    /** The bitrate slider of the page that shows; null when it has none. */
    StepSlider bitrateSlider() {
        return linePage.slider() != null ? linePage.slider() : modulePage.bitrateSlider();
    }

    /** The first page's slider with its steps, or null while it is a row of tiles. */
    ControlCenterTrack track() {
        return linePage.track();
    }

    TileGrid.Tile startBitrateTile() {
        return modulePage.startBitrateTile();
    }

    /** The local stream volume slider of the Audio page; null on other pages or when hidden. */
    StepSlider volumeSlider() {
        return modulePage.volumeSlider();
    }

    /** The string for a label key of the shared model ({@code stream_menu::label}), or 0 for a key this client lacks. */
    public static int tileLabel(String key) {
        return StreamMenuCatalog.tileLabel(key);
    }

    /**
     * A module page's title and the line under it, as desktop Nightjar's: the game over the stream's mode
     * ({@code 2560 × 1440 · 144 fps · HEVC}), or over the PC while the mode is unknown; without a game, the menu's title
     * over the app and PC.
     */
    String[] header(Options o) {
        return StreamMenuCatalog.header(activity, o);
    }

    /**
     * Under every page: Return to stream, then the ways out in the model's order and in its words ({@link #FALLBACK_FOOTER},
     * in this client's words, when it failed); the last that ends something is the one red control. A way out only
     * Android offers, a remote monitor's, keeps its own words. Leaving the PC's desktop is the red one with Leave's own mark.
     */
    private void addFooter(List<Entry> offered, List<String> footer, Map<String, String> labels, Options o) {
        boolean disconnectQuits = o.disconnectQuits;
        String back = labels != null ? StreamMenuCatalog.label(activity, labels, StreamMenuModel.CLOSE)
                : activity.getString(R.string.stream_menu_return);
        rows.put(Item.CLOSE, dock.setPrimary(back));
        Entry red = null;
        for (Entry entry : offered) {
            if (entry.section == Section.SESSION && entry.destructive && footer.contains(StreamMenuCatalog.id(entry.item))
                    && (!disconnectQuits && !o.leavesDesktop() || entry.item == Item.DISCONNECT)) red = entry;
        }
        for (Entry entry : offered) {
            if (entry.section != Section.SESSION || !footer.contains(StreamMenuCatalog.id(entry.item))) continue;
            if (disconnectQuits && (entry.item == Item.QUIT_GAME || entry.item == Item.CLOSE_GAME)) {
                // Both buttons would quit the game. Keep the explicit controller
                // shortcut available without repeating the action in the footer.
                entries.add(entry);
                continue;
            }
            if (page == Page.MAIN && at == At.MODULES) {
                // The modules' grid leaves them to the row it came from; their controller buttons work.
                entries.add(entry);
                continue;
            }
            String name = !(disconnectQuits && entry.item == Item.DISCONNECT)
                    && labels != null && labels.containsKey(StreamMenuCatalog.id(entry.item))
                    ? StreamMenuCatalog.label(activity, labels, StreamMenuCatalog.id(entry.item)) : activity.getString(entry.label);
            int icon = entry.item == Item.DISCONNECT && !disconnectQuits ? R.drawable.ic_stream_leave
                    : entry == red ? R.drawable.ic_glass_power : entry.icon;
            MaterialButton button = dock.addExit(icon, name, entry == red,
                    StreamMenuCatalog.footerHotkey(model == null ? null : model.buttons, entry.item));
            // A page a level down that lists the same way out keeps its own row under this name.
            rows.putIfAbsent(entry.item, button);
            entries.add(entry);
            button.setOnClickListener(pressed -> choose(entry));
        }
    }

    /** A remote has no face buttons: the caps show only while a controller could press them. */
    private static boolean capsShown() {
        return gamepadForTest != null ? gamepadForTest : StreamMenuHint.hasGamepad();
    }

    /** What the user chose in Settings for the controller's buttons here: by button, the buttons left on Default out. */
    static Map<String, String> buttonChoices(android.content.Context context) {
        return StreamMenuCatalog.buttonChoices(context);
    }

    /**
     * A saved choice as this version reads it: Close game and Quit game became one choice, Quit game; a button that
     * ran End session is back on Default.
     */
    static String buttonChoice(String saved) {
        return StreamMenuCatalog.buttonChoice(saved);
    }

    /**
     * Saves an older install's close_game choice as quit_game, so the setting's list shows Quit game selected. Runs
     * before the settings screen reads the values; the menu reads either the same way.
     */
    public static void upgradeButtonChoices(android.content.SharedPreferences prefs) {
        StreamMenuCatalog.upgradeButtonChoices(prefs);
    }

    /**
     * A controller button on a module's page runs its card, on whichever module the model has it, or a way out under
     * the pages: Y, X, LB or RB.
     */
    public boolean hotkey(int keyCode) {
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_THUMBL || keyCode == android.view.KeyEvent.KEYCODE_F6) {
            return page != Page.EDITOR && showOtherSide();
        }
        if (page != Page.MAIN || model == null) return false;
        // The slider's one shortcut; the tiles the buttons run are on the row behind it.
        if (at == At.SLIDER) return keyCode == android.view.KeyEvent.KEYCODE_BUTTON_X && linePage.undo();
        String key;
        switch (keyCode) {
            case android.view.KeyEvent.KEYCODE_BUTTON_Y: key = "y"; break;
            case android.view.KeyEvent.KEYCODE_BUTTON_X: key = "x"; break;
            case android.view.KeyEvent.KEYCODE_BUTTON_L1: key = "lb"; break;
            case android.view.KeyEvent.KEYCODE_BUTTON_R1: key = "rb"; break;
            default: return false;
        }
        try {
            ControlCenterModel.Place place = model.hotkey(key);
            if (place != null) {
                if (at == At.ROW) {
                    Entry action = StreamMenuCatalog.find(entries, model.buttons.get(key));
                    if (action != null && linePage.shows(rows.get(action.item))) {
                        rows.get(action.item).performClick();
                        return true;
                    }
                }
                // The card's module shows first: what a button ran is never out of sight.
                select(place.module);
                android.view.View card = place.module.equals(module) ? modulePage.cell(place.card) : null;
                if (card == null) return false;
                card.performClick();
                return true;
            }
        } catch (StreamMenuModel.Refused e) {
            LimeLog.warning("Stream menu: the button's card failed: " + e.getMessage());
            return false;
        }
        String id = model.buttons.get(key);
        for (Entry entry : entries) {
            MaterialButton row = rows.get(entry.item);
            if (StreamMenuCatalog.id(entry.item).equals(id)) {
                // From a button Disconnect asks first, as Quit, Close and End always do: a stray press must not end the stream.
                if (entry.item == Item.DISCONNECT) listener.onStreamMenuItem(Item.CONFIRM_DISCONNECT);
                else if (row != null) row.performClick();
                else if (entry.section == Section.SESSION && (entry.item == Item.QUIT_GAME || entry.item == Item.CLOSE_GAME)) {
                    listener.onStreamMenuItem(entry.item);
                } else return false;
                return true;
            }
        }
        return false;
    }

    /** On a split screen: the Control Center shows the other side, on the module it is on. False on any other stream. */
    private boolean showOtherSide() {
        Split split = options.get().split;
        if (split == null) return false;
        Haptics.feedback(dock.panel(), Haptics.Event.CONFIRM);
        split.showOther.accept(at == At.MODULE ? module : null);
        return true;
    }

    /** A built-in's name in this language. */
    public static int builtInLabel(String id) {
        return StreamMenuCatalog.builtInLabel(id);
    }

    /** The editor's Save: the model checks the chord, then the list is saved with it added or replaced. */
    void saveDraft() {
        shortcutsPage.saveDraft();
    }

    // A page of rows a level down, under their sections.
    private void renderList(List<Entry> list) {
        entries = new ArrayList<>(list);
        addRows(list);
        view.setFirstAction(rows.get(firstFocus(list)));
    }

    // The overlay's page: its modes, the size and opacity sliders under them while the overlay shows, then the rest.
    private void renderOverlay(Options o) {
        List<Entry> list = overlayPage(o);
        entries = new ArrayList<>(list);
        List<Entry> modes = new ArrayList<>(), rest = new ArrayList<>();
        for (Entry entry : list) (entry.section == Section.OVERLAY_STYLE ? modes : rest).add(entry);
        addRows(modes);
        if (o.overlayShown && o.overlaySizeChange != null) {
            android.content.Context context = dock.getContext();
            StepSlider slider = OverlaySizeSlider.inline(context, o.overlaySize);
            TextView shown = view.addSliderCard(activity.getString(R.string.overlay_size_section),
                    OverlaySizeSlider.text(context, OverlaySizeSlider.position(context, o.overlaySize)), slider);
            slider.setOnPositionChangeListener((bar, position) -> {
                shown.setText(OverlaySizeSlider.text(context, position));
                o.overlaySizeChange.accept(OverlaySizeSlider.percent(context, position));
            });
        }
        if (o.overlayShown && o.overlayOpacityChange != null) {
            StepSlider slider = OverlayOpacitySlider.inline(dock.getContext(), o.overlayOpacity);
            TextView shown = view.addSliderCard(activity.getString(R.string.overlay_opacity_section),
                    OverlayOpacitySlider.text(o.overlayOpacity), slider);
            slider.setOnPositionChangeListener((bar, position) -> {
                int percent = OverlayOpacitySlider.percent(position);
                shown.setText(OverlayOpacitySlider.text(percent));
                o.overlayOpacityChange.accept(percent);
            });
        }
        if (o.overlayCustomize != null) {
            MaterialButton customizeButton = view.addAction(activity.getString(R.string.hud_customize_title));
            customizeButton.setTag(R.string.hud_customize_title);
            customizeButton.setOnClickListener(v -> o.overlayCustomize.run());
        }
        addRows(rest);
        view.setFirstAction(rows.get(firstFocus(list)));
    }

    // Each section under its name: its tiles, what is done at once and the switches, then the rows that lead on or are chosen from.
    private void addRows(List<Entry> list) {
        Map<Section, List<Entry>> sections = new LinkedHashMap<>();
        for (Entry entry : list) sections.computeIfAbsent(entry.section, section -> new ArrayList<>()).add(entry);
        for (Map.Entry<Section, List<Entry>> section : sections.entrySet()) {
            if (section.getKey().title != 0) view.addSection(section.getKey().title);
            TileGrid tiles = null;
            for (Entry entry : section.getValue()) {
                if (!StreamMenuCatalog.isTile(entry)) continue;
                if (tiles == null) tiles = view.addCardGrid();
                CharSequence label = activity.getString(entry.label);
                put(entry, entry.destructive ? view.addEndingCard(tiles, entry.icon, label) : view.addCard(tiles, entry.icon, label,
                        entry.checked == null ? null : ControlCenterCards.switchState(activity, entry.checked), entry.checked, null));
            }
            for (Entry entry : section.getValue()) {
                if (StreamMenuCatalog.isTile(entry)) continue;
                MenuRow row = view.addAction(activity.getString(entry.label));
                if (entry.checked != null) row.setChoice(entry.checked);
                put(entry, row);
            }
        }
    }

    private void put(Entry entry, MaterialButton button) {
        rows.put(entry.item, button);
        button.setOnClickListener(pressed -> choose(entry));
    }

    /** Capture the opener before a picker takes focus. Keep the same page and Back path as its contents change. */
    public Runnable returnToSetting() {
        Item focus = currentFocusedItem();
        // Customize HUD and the touch preset have no catalog item. Their title IDs identify those rows.
        View focused = dock.panel().findFocus();
        Object tag = focus == null && focused != null ? focused.getTag() : null;
        int scrollY = view.scroll().getScrollY();
        return () -> {
            render(page, options.get(), focus, false);
            View opener = tag == null ? rows.get(focus) : dock.panel().findViewWithTag(tag);
            if (opener != null && !dock.isShowing()) {
                dock.setStartFocus(opener);
                // The picker may have put the new window back into touch mode. Focus after it attaches.
                dock.focusFirstActionFromController();
            } else if (opener != null && !opener.isInTouchMode()) {
                opener.requestFocus();
            }
            restoreScroll(scrollY);
        };
    }

    private void restoreScroll(int scrollY) {
        view.scroll().scrollTo(0, scrollY);
        view.scroll().post(() -> view.scroll().scrollTo(0, scrollY));
    }

    /**
     * Shows what changed while the menu is open, such as the host's answer about its audio or the stream's new size:
     * the switches and the header in place, or the page again when items or its notices came or went.
     */
    public void refresh() {
        if (page != Page.MAIN || !dock.isShowing()) return;
        Options o = options.get();
        List<Entry> currentOffered = offered(o);
        StepSlider slider = bitrateSlider();
        StepSlider volSlider = modulePage.volumeSlider();
        boolean sliding = (slider != null && (slider.isTouching() || slider.isPressed()))
                || (volSlider != null && (volSlider.isTouching() || volSlider.isPressed()));
        // A second monitor or the privacy curtain brings a module without an item of its own.
        List<String> found = modulesOf(currentOffered, o);
        if (StreamMenuCatalog.items(currentOffered).equals(offeredItems) && (onLine() || found.equals(modules))
                && (model == null || (onLine() ? linePage.matches(o) : at == At.MODULES || modulePage.notesMatch(module, o)))) {
            setModules(found);
            if (!sliding) refreshToggles(currentOffered);
            showHeader(o);
            if (at == At.MODULES) dock.setModules(modules, module, states(o));
            if (onLine() && model != null) {
                linePage.refresh(o);
                dock.setPicture(o.streamWidth, o.streamHeight);
            }
            if (at != At.MODULE) return;
            modulePage.showEncoderLoad(o.encoderLoad);
            modulePage.refreshBitrate(o, false);
            if (ControlCenterModel.QUICK.equals(module)) modulePage.showColours(o);
            if (ControlCenterModel.CLIPS.equals(module)) modulePage.showDvr(o.dvr);
            if (ControlCenterModel.AUDIO.equals(module)) modulePage.showLocalAudio(o, sliding);
            if (ControlCenterModel.PICTURE.equals(module)) modulePage.showMonitorSwitch(o);
            if (ControlCenterModel.PC.equals(module)) modulePage.showPrivacyCurtain(o);
        } else if (!sliding) {
            int scrollY = view.scroll().getScrollY();
            String onModule = dock.focusedModule();
            boolean focusSlider = (slider != null && slider.hasFocus()) || (volSlider != null && volSlider.hasFocus());
            render(page, o, focusSlider ? null : currentFocusedItem(), focusSlider);
            if (onModule != null) dock.focusModule(onModule);
            restoreScroll(scrollY);
        }
    }

    /**
     * Updates dynamic Stream DVR status/timer labels in place without re-evaluating full menu options
     * or rebuilding the Control Center page, falling back to {@link #refresh()} if structure changed.
     */
    public void refreshDvr(StreamMenuDvrSection dvr) {
        if (page != Page.MAIN || !dock.isShowing() || dvr == null) return;
        if (at == At.ROW && rows.containsKey(Item.RECORD)) {
            if (!linePage.matches(options.get())) refresh();
            return;
        }
        if (at != At.MODULE || !ControlCenterModel.CLIPS.equals(module)) return;
        if (modulePage.dvrStructureMatches(dvr)) {
            modulePage.showDvr(dvr);
        } else {
            refresh();
        }
    }

    private Item currentFocusedItem() {
        for (Map.Entry<Item, MaterialButton> entry : rows.entrySet()) {
            MaterialButton row = entry.getValue();
            if (row != null && row.hasFocus()) return entry.getKey();
        }
        return null;
    }

    // The title and mode line as render sets them; the title is set again only when it changed.
    private void showHeader(Options o) {
        String[] header = header(page, o);
        if (!android.text.TextUtils.equals(dock.heading(), header[0])) dock.setHeading(header[0]);
        CharSequence wantedSub = header[1] != null ? header[1] : "";
        if (!android.text.TextUtils.equals(dock.subtitle().getText(), wantedSub)) dock.setSubtitle(header[1]);
    }

    /** Audio's line with who places the sound around the player, or null without one or on another page. */
    TextView spatialSoundNote() {
        return modulePage.spatialSoundNote();
    }

    /** The line saying the host's audio settings could not be read, or null when the page has none. */
    public TextView audioNote() {
        return linePage.audioNote() != null ? linePage.audioNote() : modulePage.audioNote();
    }

    /** The first page's and Quick's line with what the stream said when it started; null without one or on another page. */
    public TextView launchNotice() {
        return linePage.launchNotice() != null ? linePage.launchNotice() : modulePage.launchNotice();
    }

    /** The line with what is wrong with the stream right now, or null when the page has none. */
    public TextView problems() {
        return linePage.problems() != null ? linePage.problems() : modulePage.problems();
    }

    /** The lines about the picture's colours on Quick, and under each its button, or null where it has none. */
    List<TextView> colourTexts() {
        return modulePage.colourTexts();
    }

    List<TileGrid.Tile> colourButtons() {
        return modulePage.colourButtons();
    }

    /** Picture's line with the PC's video encoder load; null while the PC reports none or on another page. */
    public TextView encoderLoad() {
        return modulePage.encoderLoad();
    }

    // The connection facts and the Radeon panel under the native page's actions.
    private void addNativeFacts(Options o) {
        if (o.connection != null) {
            view.addSection(R.string.native_section_connection);
            for (ConnectionInfo.Line line : o.connection.lines(activity)) {
                view.addInfo(activity.getString(line.label), line.value);
            }
        }
        if (radeon != null) {
            radeonView = new RadeonPanelView(view.addGroup(), radeon::write);
            radeon.start(radeonView::show);
        }
    }

    private void choose(Entry entry) {
        Haptics.feedback(dock.panel(), entry.checked != null && !entry.opensPage() ? Haptics.Event.TOGGLE : Haptics.Event.CONFIRM);
        if (entry.item == Item.MORE) {
            at = At.MODULES;
            returnTo = Item.MORE;
            render(Page.MAIN, options.get(), null, false);
            return;
        }
        if (entry.item == Item.PICTURE) {
            returnTo = Item.PICTURE;
            select(ControlCenterModel.PICTURE);
            return;
        }
        if (model != null && at == At.ROW && page == Page.MAIN && (entry.item == Item.BITRATE || entry.item == Item.RATE_CHANGE)) {
            Options now = options.get();
            if (StreamMenuLinePage.editable(now)) {
                // One slider in the row's place, over the running game. Undo goes back to what is set now.
                linePage.remember(now);
                returnTo = entry.item;
                at = At.SLIDER;
                render(Page.MAIN, now, null, false);
            } else {
                openQuality(entry.item);
            }
            return;
        }
        if (entry.opensPage()) {
            open(pageOf(entry.item));
            return;
        }
        listener.onStreamMenuItem(entry.item);
        if (entry.quickToggle()) {
            Options updated = options.get();
            refreshToggles(offered(updated));
            if (dock.line() != null) linePage.refresh(updated);
            if (entry.item == Item.STREAM_MUTE) modulePage.showLocalAudio(updated, false);
            else if (entry.item == Item.PRIVACY_CURTAIN) modulePage.showPrivacyCurtain(updated);
        }
    }

    // A switch changes in place: show its new state without rebuilding the page or moving focus.
    private void refreshToggles(List<Entry> currentOffered) {
        for (Entry entry : currentOffered) {
            if (entry.section == Section.SESSION && entry.destructive) continue;
            MaterialButton button = rows.get(entry.item);
            if (entry.checked == null || button == null || linePage.refresh(entry, button) || modulePage.refresh(entry, button)) continue;
            // Without the model's page a switch keeps this client's own words.
            boolean checked = Boolean.TRUE.equals(entry.checked);
            CharSequence state = ControlCenterCards.switchState(activity, checked);
            if (button instanceof TileGrid.Tile) {
                TileGrid.Tile tile = (TileGrid.Tile) button;
                tile.setChecked(checked);
                tile.setIconResource(entry.icon);
                ControlCenterCards.write(tile, activity.getString(entry.label), state);
            }
        }
    }

    public void show() {
        dock.show();
        com.limelight.utils.AppStart.controlCenterOpened(dock.panel(), askedAt);
    }
}
