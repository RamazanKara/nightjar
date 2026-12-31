package com.limelight;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.graphics.Point;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Display;
import android.view.KeyEvent;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.RelaySender;
import com.limelight.console.HomeWake;
import com.limelight.console.HostWaker;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.preferences.StreamProfiles;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.BitrateSlider;
import com.limelight.ui.MenuRow;
import com.limelight.ui.StepSlider;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.ServerHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Split screen's setup (see {@link SplitScreen}): the layout, the whole screen's resolution and bitrate and
 * the share each side gets, then for each side its PC, game, profile, sound output and microphone. Home's
 * list of PCs opens it; a stream opens it to add a second PC beside itself, its own side then fixed.
 */
public final class SplitScreenSetup {
    /** The resolutions offered besides the screen's own, as {width, height}. */
    static final int[][] RESOLUTIONS = {{3840, 2160}, {2560, 1440}, {1920, 1080}, {1280, 720}};
    /** A PC that is offline is asked again this often while the setup is open: it may have woken up since. */
    static final long ASK_AGAIN_MS = 5_000;

    /** One side as the sheet sets it up. */
    static final class Side {
        ComputerDetails pc;
        NvApp app;
        boolean fromCache;
        String profile;
        String audioOutput = "auto";
        String microphone = "auto";
    }

    private final Activity activity;
    /** The setup's own copies: what a PC answers while the setup is open is written into them. */
    private final List<ComputerDetails> pcs = new ArrayList<>();
    private final String uniqueId;
    private final ComputerManagerService.ComputerManagerBinder manager;
    /** Set when a stream adds a second PC: its side is fixed, and it ends before split screen starts. */
    private final Runnable beforeStart;
    private final ActionSheet sheet;
    /** Run once, when the setup is over. */
    private final Runnable closed;
    /** The PCs being asked. */
    private final Set<String> asking = new HashSet<>();
    private final Set<ComputerDetails> checkingGames = new HashSet<>();
    private final HomeWake wake;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable askAgain = new Runnable() {
        @Override public void run() {
            for (ComputerDetails pc : pcs) if (pc.state == ComputerDetails.State.OFFLINE) askQuietly(pc);
            handler.postDelayed(this, ASK_AGAIN_MS);
        }
    };
    /** A stream takes its screen away without dismissing its sheets: the setup ends with it, and so does a wake. */
    private final Application.ActivityLifecycleCallbacks watch = new Application.ActivityLifecycleCallbacks() {
        @Override public void onActivityDestroyed(Activity gone) {
            if (gone != activity) return;
            end();
            sheet.dismiss();
        }
        @Override public void onActivityCreated(Activity one, Bundle state) {}
        @Override public void onActivityStarted(Activity one) {
            if (one != activity) return;
            // Back on screen: asked at once, then every few seconds again.
            handler.removeCallbacks(askAgain);
            handler.post(askAgain);
        }
        @Override public void onActivityResumed(Activity one) {}
        @Override public void onActivityPaused(Activity one) {}
        @Override public void onActivityStopped(Activity one) {
            // As on Home: nothing is asked and nothing waited for while nobody looks.
            if (one == activity) stopAsking();
        }
        @Override public void onActivitySaveInstanceState(Activity one, Bundle state) {}
    };
    private boolean ended;
    private SplitScreen.Layout layout = SplitScreen.Layout.SIDE_BY_SIDE;
    /** Null: the screen's own. */
    private int[] resolution;
    private int bitrateKbps;
    /** Shows the bitrate again after what it depends on (Automatic, a side's codec, the resolution) changed. */
    private Runnable showBitrate = () -> {};
    private int share = 50;
    private final Side[] sides = {new Side(), new Side()};
    /** Each side's rows, written again after a pick that changed both. */
    private final List<Runnable> showSides = new ArrayList<>();
    /** Writes the open list of PCs again. */
    private Runnable showPcs = () -> {};
    private View start;

    private SplitScreenSetup(Activity activity, List<ComputerDetails> paired, String uniqueId,
                             ComputerManagerService.ComputerManagerBinder manager, Runnable beforeStart,
                             HostWaker.Sender packets, Runnable closed) {
        this.activity = activity;
        for (ComputerDetails pc : paired) pcs.add(new ComputerDetails(pc));
        this.uniqueId = uniqueId;
        this.manager = manager;
        this.beforeStart = beforeStart;
        this.closed = closed;
        // The wait looks at its PC once a second, and each look asks it again.
        wake = new HomeWake(activity, handler, uuid -> {
            ComputerDetails pc = known(uuid);
            if (pc != null && pc.state != ComputerDetails.State.ONLINE) askQuietly(pc);
            return pc;
        }, new RelaySender(activity, packets), this::showAnswers);
        sheet = new ActionSheet(activity, activity.getString(R.string.split_screen));
        sheet.subtitle().setSingleLine(false);
        sheet.setOnDismissListener(d -> end());
        activity.getApplication().registerActivityLifecycleCallbacks(watch);
    }

    private void end() {
        if (ended) return;
        ended = true;
        stopAsking();
        activity.getApplication().unregisterActivityLifecycleCallbacks(watch);
        closed.run();
    }

    private void stopAsking() {
        handler.removeCallbacks(askAgain);
        wake.cancel();
    }

    private ComputerDetails known(String uuid) {
        for (ComputerDetails pc : pcs) if (pc.uuid.equals(uuid)) return pc;
        return null;
    }

    /**
     * The paired PCs among {@code all}: the ones split screen can stream from. A PC that has not answered yet, or not
     * the last time it was asked, has no pair state; the certificate saved with it says then that it is paired.
     */
    public static List<ComputerDetails> paired(List<ComputerDetails> all) {
        List<ComputerDetails> paired = new ArrayList<>();
        for (ComputerDetails pc : all) {
            if (pc != null && (pc.pairState == PairingManager.PairState.PAIRED
                    || pc.pairState == null && pc.serverCert != null)) paired.add(pc);
        }
        return paired;
    }

    /** The PC being streamed from, as the stream reaches it: it plays, whatever the last check of the saved PCs said. */
    static ComputerDetails streaming(ComputerDetails saved, String host, int port, int httpsPort) {
        ComputerDetails pc = new ComputerDetails(saved);
        pc.state = ComputerDetails.State.ONLINE;
        if (pc.activeAddress == null && host != null) pc.activeAddress = new ComputerDetails.AddressTuple(host, port);
        if (pc.httpsPort == 0) pc.httpsPort = httpsPort;
        return pc;
    }

    /** Asks a PC beside the UI whether it is there; until it has answered it is neither online nor offline. */
    private void ask(ComputerDetails pc) {
        pc.state = ComputerDetails.State.UNKNOWN;
        askQuietly(pc);
    }

    /** As {@link #ask}, with what is known of the PC left standing until it has answered. */
    private void askQuietly(ComputerDetails pc) {
        if (ended || !asking.add(pc.uuid)) return;
        new Thread(() -> {
            ComputerDetails read = null;
            try {
                read = reach(pc.uuid);
            } catch (RuntimeException e) {
                com.limelight.LimeLog.warning("Split screen: a PC could not be asked: " + e);
            }
            ComputerDetails answer = read;
            activity.runOnUiThread(() -> {
                asking.remove(pc.uuid);
                if (answer != null) pc.update(answer);
                if (pc.state != ComputerDetails.State.ONLINE) pc.state = ComputerDetails.State.OFFLINE;
                showAnswers();
            });
        }, "Split screen PC").start();
    }

    private void showAnswers() {
        if (ended) return;
        for (Side side : sides) checkWakingGame(side);
        showSides.forEach(Runnable::run);
        showPcs.run();
    }

    /** Checks of a PC that does not answer: the manager calls it offline at the third. */
    private static final int REACH_POLLS = 3;

    private ComputerDetails reach(String uuid) {
        // Nobody checks the saved PCs during a stream: what is known of one is as old as the stream.
        if (beforeStart != null) manager.invalidateStateForComputer(uuid);
        ComputerDetails last = null;
        for (int n = 0; n < REACH_POLLS; n++) {
            last = manager.pollComputerNow(uuid);
            if (last == null || last.state != ComputerDetails.State.UNKNOWN) break;
        }
        return last;
    }

    /** What stands beside a PC that split screen cannot start with now. */
    private String state(ComputerDetails pc) {
        return pc.state == ComputerDetails.State.ONLINE ? null
                : activity.getString(pc.state == ComputerDetails.State.OFFLINE ? R.string.pc_offline : com.limelight.computers.Away.checkingText(pc));
    }

    /** Beside a PC in the list: as {@link #state}, and that picking an offline one wakes it. */
    private String rowState(ComputerDetails pc) {
        return pc.state == ComputerDetails.State.OFFLINE && HostWaker.canWake(activity, pc)
                ? activity.getString(R.string.settings_joined, state(pc), activity.getString(R.string.pc_action_wake))
                : state(pc);
    }

    private String pcText(Side side) {
        if (side.pc == null) return activity.getString(R.string.split_screen_pick_pc);
        String state = state(side.pc);
        return state == null ? side.pc.displayName() : activity.getString(R.string.settings_joined, side.pc.displayName(), state);
    }

    /** Start is off while a side's PC is neither there nor one it can wake: beside a stream it would end that for nothing. */
    private void showStart() {
        boolean there = true;
        for (Side side : sides) {
            there &= side.pc == null || side.pc.state == ComputerDetails.State.ONLINE && !side.fromCache
                    || side.pc.state == ComputerDetails.State.OFFLINE && HostWaker.canWake(activity, side.pc);
        }
        start.setEnabled(there);
    }

    /** Whether Home offers split screen: two paired PCs, on a device that can show two streams side by side. */
    public static boolean offered(Activity activity, List<ComputerDetails> all) {
        return paired(all).size() >= 2 && GameSplitSide.available(activity);
    }

    /** Opens the setup from Home, for any two of the paired PCs in {@code all}. */
    public static void show(Activity activity, List<ComputerDetails> all, ComputerManagerService.ComputerManagerBinder manager) {
        List<ComputerDetails> pcs = paired(all);
        if (!usable(activity, pcs.size(), R.string.split_screen_needs_two)) return;
        new SplitScreenSetup(activity, pcs, manager.getUniqueId(), manager, null,
                pc -> WakeOnLanSender.sendWolPacket(activity, pc), () -> {}).open();
    }

    /**
     * Opens it from a stream of {@code app} on {@code pc}, which keeps the first side; {@code beforeStart}
     * ends that stream, leaving its game running, just before split screen starts. {@code manager} is used until
     * {@code closed} has run, at once where the setup does not open.
     */
    public static void showBeside(Activity activity, List<ComputerDetails> all, String uniqueId,
                                  ComputerManagerService.ComputerManagerBinder manager, ComputerDetails pc, NvApp app,
                                  Runnable beforeStart, Runnable closed) {
        List<ComputerDetails> pcs = paired(all);
        if (!usable(activity, pcs.size(), R.string.split_screen_needs_another)) {
            closed.run();
            return;
        }
        beside(activity, pcs, uniqueId, manager, pc, app, beforeStart,
                asleep -> WakeOnLanSender.sendWolPacket(activity, asleep), closed);
    }

    static ActionSheet beside(Activity activity, List<ComputerDetails> pcs, String uniqueId,
                              ComputerManagerService.ComputerManagerBinder manager, ComputerDetails pc, NvApp app,
                              Runnable beforeStart) {
        return beside(activity, pcs, uniqueId, manager, pc, app, beforeStart,
                asleep -> WakeOnLanSender.sendWolPacket(activity, asleep), () -> {});
    }

    static ActionSheet beside(Activity activity, List<ComputerDetails> pcs, String uniqueId,
                              ComputerManagerService.ComputerManagerBinder manager, ComputerDetails pc, NvApp app,
                              Runnable beforeStart, HostWaker.Sender packets, Runnable closed) {
        SplitScreenSetup setup = new SplitScreenSetup(activity, pcs, uniqueId, manager, beforeStart, packets, closed);
        setup.pcs.replaceAll(one -> one.uuid.equals(pc.uuid) ? pc : one);
        setup.sides[0].pc = pc;
        setup.sides[0].app = app;
        setup.open();
        return setup.sheet;
    }

    /** Shows the setup and asks the PCs: beside a stream all but the one that streams, on Home those it does not have online. */
    private void open() {
        for (ComputerDetails pc : pcs) {
            if (beforeStart != null ? pc != sides[0].pc : pc.state != ComputerDetails.State.ONLINE) ask(pc);
        }
        fill();
        handler.postDelayed(askAgain, ASK_AGAIN_MS);
    }

    private static boolean usable(Activity activity, int paired, int tooFew) {
        if (!GameSplitSide.available(activity)) {
            Toast.makeText(activity, R.string.split_screen_unavailable, Toast.LENGTH_LONG).show();
            return false;
        }
        if (paired < 2) {
            Toast.makeText(activity, tooFew, Toast.LENGTH_LONG).show();
            return false;
        }
        return true;
    }

    private String sideName(int side) {
        boolean across = layout == SplitScreen.Layout.TOP_BOTTOM;
        return activity.getString(side == 0 ? (across ? R.string.split_screen_top : R.string.split_screen_left)
                : (across ? R.string.split_screen_bottom : R.string.split_screen_right));
    }

    /** Whether the screen the two sides will share is upright. A window on it keeps the wide shape. */
    private boolean upright() {
        return !activity.isInMultiWindowMode()
                && SplitScreen.upright(activity, android.content.pm.ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
    }

    /** The screen's own size, in the shape the sides share. */
    private int[] screenSize() {
        Display display = activity.getWindowManager().getDefaultDisplay();
        Point size = new Point();
        display.getRealSize(size);
        return SplitScreen.turned(new int[] {size.x, size.y}, upright());
    }

    private int[] fullSize() {
        return resolution != null ? SplitScreen.turned(resolution, upright()) : screenSize();
    }

    private String resolutionText() {
        if (resolution != null) return resolution[0] + " × " + resolution[1];
        int[] own = screenSize();
        return activity.getString(R.string.split_screen_resolution_own, own[0], own[1]);
    }

    private String shareText() {
        return activity.getString(R.string.split_screen_share_value, sideName(0), share, sideName(1), 100 - share);
    }

    private void fill() {
        showSides.clear();
        sheet.clearActions();
        sheet.setSubtitle(activity.getString(beforeStart == null ? R.string.split_screen_summary : R.string.split_screen_add_help));
        LinearLayout screen = sheet.addRowGroup();
        MenuRow layoutRow = sheet.addStatusRow(screen, activity.getString(R.string.home_view_layout),
                activity.getString(layout == SplitScreen.Layout.TOP_BOTTOM ? R.string.split_screen_top_bottom
                        : R.string.split_screen_side_by_side));
        layoutRow.setOnClickListener(v -> sheet.showActionPage(v, activity.getString(R.string.home_view_layout), () -> {
            sheet.setSubtitle(activity.getString(R.string.split_screen_layout_help));
            for (SplitScreen.Layout choice : SplitScreen.Layout.values()) {
                sheet.addChoice(activity.getString(choice == SplitScreen.Layout.TOP_BOTTOM ? R.string.split_screen_top_bottom
                        : R.string.split_screen_side_by_side), null, choice == layout).setOnClickListener(c -> {
                    layout = choice;
                    sheet.back();
                    fill();
                    // The page is drawn again for the sides' new names: a controller stays on this row, its first.
                    sheet.focusFirstAction();
                });
            }
        }));
        MenuRow resolutionRow = sheet.addStatusRow(screen, activity.getString(R.string.native_info_resolution), resolutionText());
        resolutionRow.setOnClickListener(v -> sheet.showActionPage(v, activity.getString(R.string.native_info_resolution), () -> {
            sheet.setSubtitle(activity.getString(R.string.split_screen_resolution_help));
            int[] own = screenSize();
            sheet.addChoice(activity.getString(R.string.split_screen_resolution_own, own[0], own[1]), null,
                    resolution == null).setOnClickListener(c -> {
                resolution = null;
                sheet.back();
                showBitrate.run();
                resolutionRow.setValue(resolutionText());
            });
            for (int[] size : RESOLUTIONS) {
                boolean current = resolution != null && resolution[0] == size[0] && resolution[1] == size[1];
                sheet.addChoice(size[0] + " × " + size[1], null, current).setOnClickListener(c -> {
                    resolution = size;
                    sheet.back();
                    showBitrate.run();
                    resolutionRow.setValue(resolutionText());
                });
            }
        }));
        addBitrate(screen);
        StepSlider slider = shareSlider(activity, share);
        android.widget.TextView shareValue = sheet.addSliderRow(screen, activity.getString(R.string.split_screen_share),
                shareText(), slider);
        slider.setOnPositionChangeListener((changed, position) -> {
            share = shareAt(position);
            shareValue.setText(shareText());
        });
        for (int side = 0; side < 2; side++) fillSide(side);
        sheet.setFirstAction(layoutRow);
        start = sheet.addPrimary(activity.getString(R.string.split_screen_start));
        start.setOnClickListener(v -> start());
        showSides.add(this::showStart);
        showStart();
        sheet.show();
    }

    /** The whole screen's bitrate as Settings has a stream's: Automatic, or off, the same slider. */
    private void addBitrate(LinearLayout group) {
        android.widget.CompoundButton automatic = sheet.addSwitchRow(group,
                activity.getString(R.string.title_automatic_bitrate), bitrateKbps == 0);
        StepSlider slider = new StepSlider(activity);
        slider.setKeyStep(1);
        slider.setPositionText(position -> BitrateSlider.text(activity, BitrateSlider.kbps(position, pyrowave())));
        android.widget.TextView value = sheet.addSliderRow(group, activity.getString(R.string.native_info_bitrate), "", slider);
        View row = (View) slider.getParent();
        showBitrate = () -> {
            boolean pyrowave = pyrowave();
            slider.setMax(BitrateSlider.maxProgress(pyrowave));
            slider.setPosition(BitrateSlider.progress(shownKbps(), pyrowave));
            if (bitrateKbps != 0) bitrateKbps = BitrateSlider.kbps(slider.getPosition(), pyrowave);
            value.setText(BitrateSlider.text(activity, shownKbps()));
            row.setVisibility(bitrateKbps == 0 ? View.GONE : View.VISIBLE);
        };
        showBitrate.run();
        slider.setOnPositionChangeListener((changed, position) -> {
            bitrateKbps = BitrateSlider.kbps(position, pyrowave());
            value.setText(BitrateSlider.text(activity, bitrateKbps));
        });
        automatic.setOnClickListener(v -> {
            bitrateKbps = automatic.isChecked() ? 0 : shownKbps();
            showBitrate.run();
        });
    }

    /** Whether a side's settings choose PyroWave, whose bitrates go higher: the slider reaches them then, as in Settings. */
    private boolean pyrowave() {
        StreamProfiles.Snapshot profiles = StreamProfiles.load(activity);
        for (Side side : sides) {
            com.limelight.preferences.PreferenceConfiguration.FormatOption chosen =
                    side.profile == null ? null : profiles.valuesOrEmpty(side.profile).codec;
            if (chosen == null) chosen = com.limelight.preferences.PreferenceConfiguration.readPreferences(activity).videoFormat;
            if (chosen == com.limelight.preferences.PreferenceConfiguration.FormatOption.FORCE_PYROWAVE) return true;
        }
        return false;
    }

    /** The bitrate chosen, or what Automatic gives the whole screen: where the slider starts once it is turned off. */
    private int shownKbps() {
        if (bitrateKbps != 0) return bitrateKbps;
        int[] full = fullSize();
        return SplitScreen.survivorStream(full[0], full[1],
                com.limelight.preferences.PreferenceConfiguration.readPreferences(activity).fps, 0)[2];
    }

    /** The first side's share of the bitrate, 10 to 90 percent in steps of 5, as the setup and the Control Center have it. */
    public static StepSlider shareSlider(android.content.Context context, int share) {
        StepSlider slider = new StepSlider(context);
        slider.setMax((90 - 10) / 5);
        slider.setPosition((share - 10) / 5);
        slider.setKeyStep(1);
        return slider;
    }

    /** The share at a position of {@link #shareSlider}. */
    public static int shareAt(int position) {
        return 10 + position * 5;
    }

    /**
     * A PC picked for a side. With {@code trades}, the other side's PC trades places with this side's, its game and profile
     * with it: a PC plays on one side only, and there may be no third one to pick.
     */
    static void pick(Side[] sides, int index, ComputerDetails pc, boolean trades) {
        Side here = sides[index], there = sides[1 - index];
        if (here.pc != null && here.pc.uuid.equals(pc.uuid)) return;
        if (trades && there.pc != null && there.pc.uuid.equals(pc.uuid)) {
            ComputerDetails otherPc = here.pc;
            NvApp otherApp = here.app;
            boolean otherFromCache = here.fromCache;
            String otherProfile = here.profile;
            here.app = there.app;
            here.fromCache = there.fromCache;
            here.profile = there.profile;
            there.pc = otherPc;
            there.app = otherApp;
            there.fromCache = otherFromCache;
            there.profile = otherProfile;
        } else {
            here.app = null;
            here.fromCache = false;
        }
        here.pc = pc;
    }

    /** An offline PC can be picked before it wakes. Once it answers, its list takes precedence:
     * even a game with the same name can now have a different launch ID. */
    static List<NvApp> gamesWhileWaking(android.content.Context context, ComputerDetails pc) {
        return pc.state != ComputerDetails.State.ONLINE || pc.activeAddress == null
                ? ServerHelper.cachedAppList(context, pc) : null;
    }

    /** Keep a choice made while waking only if the PC still offers that exact game.
     * A late answer may update the matching side after a swap, but can never start a stream. */
    private void checkWakingGame(Side side) {
        ComputerDetails pc = side.pc;
        if (!side.fromCache || pc == null || pc.state != ComputerDetails.State.ONLINE) return;
        if (pc.pairState == PairingManager.PairState.NOT_PAIRED) {
            side.app = null;
            side.fromCache = false;
            Toast.makeText(activity, R.string.scut_not_paired, Toast.LENGTH_LONG).show();
            return;
        }
        if (pc.activeAddress == null || !checkingGames.add(pc)) return;
        NvApp picked = side.app;
        readGames(pc, games -> {
            checkingGames.remove(pc);
            if (ended) return;
            for (Side current : sides) {
                if (current.pc != pc || current.app != picked || !current.fromCache) continue;
                current.app = games == null ? null : games.stream()
                        .filter(game -> com.limelight.computers.GameAction.sameApp(picked, game))
                        .findFirst().orElse(null);
                current.fromCache = false;
                if (current.app == null) {
                    Toast.makeText(activity, games == null ? R.string.native_error_unreachable
                            : R.string.startup_app_missing, Toast.LENGTH_LONG).show();
                }
            }
            showAnswers();
        });
    }

    /** Asks {@code pc} for its games beside the UI and keeps them as the PC's own page does; null when it did not answer. */
    private void readGames(ComputerDetails pc, java.util.function.Consumer<List<NvApp>> then) {
        android.content.Context context = activity.getApplicationContext();
        new Thread(() -> {
            List<NvApp> read = null;
            try (NvHTTP http = new NvHTTP(ServerHelper.getCurrentAddressFromComputer(pc), pc.httpsPort, uniqueId, pc.serverCert,
                    com.limelight.binding.PlatformBinding.getCryptoProvider(context))) {
                read = keepGames(context, pc, http.getAppListRaw());
            } catch (java.io.IOException | org.xmlpull.v1.XmlPullParserException | RuntimeException e) {
                com.limelight.LimeLog.warning("Split screen: the PC's games could not be read: " + e);
            }
            List<NvApp> games = read;
            activity.runOnUiThread(() -> then.accept(games));
        }, "Split screen games").start();
    }

    /** Keeps a PC's list of games where every page of the app looks for it, and reads it. */
    static List<NvApp> keepGames(android.content.Context context, ComputerDetails pc, String raw)
            throws java.io.IOException, org.xmlpull.v1.XmlPullParserException {
        List<NvApp> games = NvHTTP.getAppListByReader(new java.io.StringReader(raw), pc.caps);
        pc.rawAppList = raw;
        try (java.io.OutputStream out = CacheHelper.openCacheFileForOutput(context.getCacheDir(), "applist", pc.uuid)) {
            CacheHelper.writeStringToOutputStream(out, raw);
        }
        return games;
    }

    /** The games of {@code side}'s PC to choose from, under a search where there are many. */
    private void showGames(List<NvApp> apps, Side side, boolean fromCache) {
        List<NvApp> games = new ArrayList<>();
        List<String> titles = new ArrayList<>();
        for (NvApp app : apps) {
            if (app.isControlAction()) continue;
            games.add(app);
            titles.add(app.getAppName());
        }
        // The search comes first on the page, and the focus starts on the first game: no keyboard opens by itself.
        EditText search = SplitScreen.findGames(titles, "") == null ? null : addSearch();
        List<MenuRow> rows = new ArrayList<>();
        for (NvApp app : games) {
            boolean current = side.app != null && side.app.getAppId() == app.getAppId();
            MenuRow row = sheet.addChoice(app.getAppName(), null, current);
            row.setOnClickListener(c -> {
                if (search != null) hideKeyboard(search);
                side.app = app;
                side.fromCache = fromCache;
                sheet.back();
                showAnswers();
            });
            rows.add(row);
        }
        if (search == null) return;
        TextView none = sheet.addNote(sheet.addGroup(), activity.getString(R.string.library_no_matches), false);
        none.setVisibility(View.GONE);
        search.addTextChangedListener(new android.text.TextWatcher() {
            @Override public void beforeTextChanged(CharSequence text, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence text, int start, int before, int count) {}
            @Override public void afterTextChanged(android.text.Editable text) {
                Set<Integer> found = SplitScreen.findGames(titles, text.toString());
                for (int i = 0; i < rows.size(); i++) rows.get(i).setVisibility(found.contains(i) ? View.VISIBLE : View.GONE);
                none.setVisibility(found.isEmpty() ? View.VISIBLE : View.GONE);
            }
        });
        search.setOnEditorActionListener((view, action, event) -> {
            // A real Enter key comes with its press, its repeats and its release.
            boolean done = event == null ? action == EditorInfo.IME_ACTION_SEARCH
                    : event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0;
            if (!done) return event != null;
            hideKeyboard(search);
            for (MenuRow row : rows) {
                if (row.getVisibility() != View.VISIBLE) continue;
                row.requestFocus();
                break;
            }
            return true;
        });
    }

    private EditText addSearch() {
        EditText search = new EditText(sheet.getContext());
        search.setSingleLine(true);
        search.setHint(R.string.library_search);
        search.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        search.setImeOptions(EditorInfo.IME_ACTION_SEARCH | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        com.limelight.ui.FieldLook.add(sheet.addGroup(), search);
        return search;
    }

    private void hideKeyboard(View field) {
        InputMethodManager keyboard = activity.getSystemService(InputMethodManager.class);
        if (keyboard != null) keyboard.hideSoftInputFromWindow(field.getWindowToken(), 0);
    }

    private void fillSide(int index) {
        Side side = sides[index];
        sheet.addSection(sideName(index));
        LinearLayout group = sheet.addRowGroup();
        boolean fixed = index == 0 && beforeStart != null;
        MenuRow pcRow = sheet.addStatusRow(group, activity.getString(R.string.host_details_host), pcText(side));
        MenuRow gameRow = sheet.addStatusRow(group, activity.getString(R.string.audio_haptics_scene_game),
                side.app == null ? activity.getString(R.string.split_screen_pick_game) : side.app.getAppName());
        if (!fixed) {
            pcRow.setOnClickListener(v -> sheet.showActionPage(v, activity.getString(R.string.host_details_host), () -> {
                sheet.setSubtitle(activity.getString(R.string.split_screen_pc_help));
                Map<ComputerDetails, MenuRow> rows = new HashMap<>();
                for (ComputerDetails pc : pcs) {
                    boolean current = side.pc != null && side.pc.uuid.equals(pc.uuid);
                    MenuRow row = sheet.addChoice(pc.displayName(), rowState(pc), current);
                    rows.put(pc, row);
                    row.setOnClickListener(c -> {
                        pick(sides, index, pc, beforeStart == null);
                        sheet.back();
                        showSides.forEach(Runnable::run);
                        // As on Home: a PC that is away is woken and waited for.
                        if (pc.state == ComputerDetails.State.OFFLINE && !wake.wake(pc.uuid)) {
                            Toast.makeText(activity, R.string.pair_pc_offline, Toast.LENGTH_LONG).show();
                        }
                    });
                }
                showPcs = () -> rows.forEach((pc, row) -> row.setValue(rowState(pc)));
            }));
            gameRow.setOnClickListener(v -> {
                if (side.pc == null) {
                    pcRow.performClick();
                    return;
                }
                sheet.showActionPage(v, activity.getString(R.string.audio_haptics_scene_game), () -> {
                    sheet.setSubtitle(activity.getString(R.string.split_screen_game_help));
                    ComputerDetails requested = side.pc;
                    List<NvApp> apps = gamesWhileWaking(activity, requested);
                    if (apps != null && !apps.isEmpty()) {
                        showGames(apps, side, true);
                        return;
                    }
                    // Ignore a late reply if the player left the page or changed PCs.
                    android.widget.TextView note = sheet.addNote(sheet.addGroup(),
                            activity.getString(R.string.split_screen_reading_games), false);
                    readGames(requested, games -> {
                        if (side.pc != requested || !note.isAttachedToWindow()) return;
                        if (games == null) {
                            note.setText(R.string.native_error_unreachable);
                            return;
                        }
                        note.setVisibility(View.GONE);
                        showGames(games, side, false);
                        sheet.focusFirstAction();
                    });
                });
            });
        }
        StreamProfiles.Snapshot profiles = StreamProfiles.load(activity);
        MenuRow profileRow = sheet.addStatusRow(group, activity.getString(R.string.profiles_subtitle), profileName(profiles, side));
        showSides.add(() -> {
            pcRow.setValue(pcText(side));
            gameRow.setValue(side.app == null ? activity.getString(R.string.split_screen_pick_game) : side.app.getAppName());
            profileRow.setValue(profileName(profiles, side));
        });
        profileRow.setOnClickListener(v -> sheet.showActionPage(v, activity.getString(R.string.profiles_subtitle), () -> {
            sheet.setSubtitle(activity.getString(R.string.split_screen_profile_help));
            sheet.addChoice(activity.getString(R.string.split_screen_profile_usual), null, side.profile == null).setOnClickListener(c -> {
                side.profile = null;
                sheet.back();
                showBitrate.run();
                profileRow.setValue(profileName(profiles, side));
            });
            for (Map.Entry<String, String> profile : profiles.names.entrySet()) {
                sheet.addChoice(profile.getValue(), null, profile.getKey().equals(side.profile)).setOnClickListener(c -> {
                    side.profile = profile.getKey();
                    sheet.back();
                    showBitrate.run();
                    profileRow.setValue(profileName(profiles, side));
                });
            }
        }));
        MenuRow outputRow = sheet.addStatusRow(group, activity.getString(R.string.split_screen_sound_output),
                choiceName(R.array.audio_output_device_names, R.array.audio_output_device_values, side.audioOutput));
        outputRow.setOnClickListener(v -> choose(v, outputRow, R.string.split_screen_sound_output,
                R.string.split_screen_sound_output_help, R.array.audio_output_device_names,
                R.array.audio_output_device_values, side.audioOutput, value -> side.audioOutput = value));
        MenuRow micRow = sheet.addStatusRow(group, activity.getString(R.string.stream_microphone),
                choiceName(R.array.mic_input_device_names, R.array.mic_input_device_values, side.microphone));
        micRow.setOnClickListener(v -> choose(v, micRow, R.string.stream_microphone,
                R.string.split_screen_microphone_help, R.array.mic_input_device_names,
                R.array.mic_input_device_values, side.microphone, value -> side.microphone = value));
    }

    private String profileName(StreamProfiles.Snapshot profiles, Side side) {
        String name = side.profile == null ? null : profiles.names.get(side.profile);
        return name != null ? name : activity.getString(R.string.split_screen_profile_usual);
    }

    private String choiceName(int names, int values, String value) {
        return choiceName(activity, names, values, value);
    }

    /** What the choice stored as {@code value} is called; the first one's name for a value there is no choice for. */
    static String choiceName(android.content.Context activity, int names, int values, String value) {
        String[] labels = activity.getResources().getStringArray(names);
        String[] keys = activity.getResources().getStringArray(values);
        for (int i = 0; i < keys.length && i < labels.length; i++) {
            if (keys[i].equals(value)) return labels[i];
        }
        return labels.length > 0 ? labels[0] : value;
    }

    private void choose(android.view.View opener, MenuRow row, int title, int help, int names, int values,
                        String current, java.util.function.Consumer<String> set) {
        sheet.showActionPage(opener, activity.getString(title), () -> {
            sheet.setSubtitle(activity.getString(help));
            String[] labels = activity.getResources().getStringArray(names);
            String[] keys = activity.getResources().getStringArray(values);
            for (int i = 0; i < keys.length && i < labels.length; i++) {
                String key = keys[i];
                String label = labels[i];
                sheet.addChoice(label, null, key.equals(current)).setOnClickListener(c -> {
                    set.accept(key);
                    sheet.back();
                    row.setValue(label);
                });
            }
        });
    }

    /** Who plays where at the start: the keyboard and mouse on the first side, the pads shared out by the shared rules. */
    private static String placedAtStart() {
        try {
            JSONArray present = new JSONArray();
            for (int id : android.view.InputDevice.getDeviceIds()) {
                if (ControllerHandler.isPlayerPad(android.view.InputDevice.getDevice(id))) present.put(id);
            }
            JSONObject answer = new JSONObject(NightjarPolicyJni.splitScreen(new JSONObject().put("op", "assign")
                    .put("present", present).toString()));
            return answer.getJSONArray("placed").toString();
        } catch (JSONException e) {
            return "[]";
        }
    }

    private boolean anyPad() {
        for (int id : android.view.InputDevice.getDeviceIds()) {
            if (ControllerHandler.isPlayerPad(android.view.InputDevice.getDevice(id))) return true;
        }
        return false;
    }

    private String refusal() {
        try {
            JSONObject answer = new JSONObject(NightjarPolicyJni.splitScreen(new JSONObject().put("op", "pair")
                    .put("first", sides[0].pc == null || sides[0].app == null ? JSONObject.NULL : sides[0].pc.uuid)
                    .put("second", sides[1].pc == null || sides[1].app == null ? JSONObject.NULL : sides[1].pc.uuid)
                    .toString()));
            if (answer.isNull("refusal")) return null;
            return activity.getString("same_pc".equals(answer.getString("refusal"))
                    ? R.string.split_screen_same_pc : R.string.split_screen_pick_both);
        } catch (JSONException e) {
            return activity.getString(R.string.split_screen_failed);
        }
    }

    private void start() {
        String refusal = refusal();
        if (refusal != null) {
            Toast.makeText(activity, refusal, Toast.LENGTH_LONG).show();
            return;
        }
        for (Side side : sides) {
            boolean away = side.pc.state != ComputerDetails.State.ONLINE || side.pc.activeAddress == null;
            if (side.pc.state == ComputerDetails.State.OFFLINE && wake.wake(side.pc.uuid)) return;
            if (away || side.pc.pairState == PairingManager.PairState.NOT_PAIRED) {
                Toast.makeText(activity, away ? R.string.pair_pc_offline : R.string.scut_not_paired, Toast.LENGTH_LONG).show();
                return;
            }
        }
        // The current stream must stay open while either saved selection is being checked.
        if (sides[0].fromCache || sides[1].fromCache) return;
        String placed = placedAtStart();
        boolean selector = anyPad();
        long started = SystemClock.elapsedRealtime();
        sheet.dismiss();
        if (beforeStart != null) beforeStart.run();
        ServerHelper.startSplitScreen(activity, new NvApp[] {sides[0].app, sides[1].app},
                new ComputerDetails[] {sides[0].pc, sides[1].pc}, uniqueId, intents -> {
                    // Each side records the microphone: one muted on the stream stays muted on both.
                    boolean muted = beforeStart != null
                            && activity.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false);
                    for (int i = 0; i < 2; i++) {
                        Side side = sides[i];
                        intents[i].putExtra(SplitScreen.EXTRA_SIDE, i)
                                .putExtra(SplitScreen.EXTRA_LAYOUT, layout.key)
                                .putExtra(SplitScreen.EXTRA_SHARE, share)
                                .putExtra(SplitScreen.EXTRA_FULL_SIZE, fullSize())
                                .putExtra(SplitScreen.EXTRA_OWN_SIZE, resolution == null)
                                .putExtra(SplitScreen.EXTRA_BITRATE, bitrateKbps)
                                .putExtra(SplitScreen.EXTRA_AUDIO_OUTPUT, side.audioOutput)
                                .putExtra(SplitScreen.EXTRA_MICROPHONE, side.microphone)
                                .putExtra(SplitScreen.EXTRA_PLACED, placed)
                                .putExtra(SplitScreen.EXTRA_SELECTOR, selector)
                                .putExtra(SplitScreen.EXTRA_STARTED, started);
                        if (side.profile != null) intents[i].putExtra(SplitScreen.EXTRA_PROFILE, side.profile);
                        if (muted) intents[i].putExtra(Game.EXTRA_MICROPHONE_MUTED, true);
                    }
                    // The side already streaming resumes its game where it is.
                    if (beforeStart != null) intents[0].putExtra(Game.EXTRA_JOIN_RUNNING, true);
                    return intents[0].setClass(activity, GameSplitFirst.class)
                            .putExtra(GameSplitSide.EXTRA_SECOND, intents[1].setClass(activity, GameSplitSecond.class))
                            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                });
    }
}
