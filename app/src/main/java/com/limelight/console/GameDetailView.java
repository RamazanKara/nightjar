package com.limelight.console;

import android.content.res.Configuration;
import android.text.TextUtils;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.GameUpdate;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.HostStreamSettings;
import com.limelight.preferences.StreamProfilePicker;
import com.limelight.ui.ActionSheet;
import com.limelight.ui.GlassButton;
import com.limelight.ui.GlassForm;
import com.limelight.ui.GlassHost;
import com.limelight.ui.InputSource;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.PageScroll;
import com.limelight.ui.ShellFocus;
import com.limelight.ui.ShellFrame;
import com.limelight.ui.StreamMenuHint;
import com.limelight.utils.UiHelper;

import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * What {@link GameDetailActivity} shows: the game's stage with its state, Play and the actions beside it, {@link GameDetailRows how it
 * streams} and {@link GameAbout what it is}, and the keys' names for the device in the hand.
 */
final class GameDetailView {
    /** The keys' line: the fade over it, its foot, and what the page keeps free for both. */
    private static final int UNDER_LAST_DP = 24;

    private final GameDetailActivity activity;

    private PageMetrics metrics;
    private ShellFrame frame;
    private View loading;
    private PageScroll scroll;
    private GameStage stage;
    private StagePicture picture;
    private TextView facts;
    private MaterialButton play, bigScreen, check, update, favourite, options, end;
    private GameDetailRows rows;
    private GameAbout about;
    private HomeHints hints;
    private GameInfoModel.Details known;
    private String knownFor;
    private Long steamId;
    private GameInfo.Game lookedUp;
    private boolean fromSteam;
    /** A press on Steam or IGDB is on its way. */
    private boolean loadingFacts;
    /** The lookup by itself has ended, with or without an answer. */
    private boolean factsAnswered;
    private ComputerDetails shownComputer;
    private ActionSheet profileSheet;
    /** Play could not take the focus at the start, so another button holds it until Play can or a key says otherwise. */
    private boolean stoodIn;

    GameDetailView(GameDetailActivity activity) {
        this.activity = activity;
    }

    void bind(Runnable onEnd, Runnable onFavourite, Runnable onUpdate) {
        // The page heads itself with the game's title on the stage; the frame has the way back.
        if (activity.titleExtra != null) activity.setTitle(activity.titleExtra);
        metrics = PageMetrics.of(activity);
        frame = activity.findViewById(R.id.glass_host);
        loading = activity.findViewById(R.id.detail_loading);
        scroll = activity.findViewById(R.id.detail_scroll);
        stage = activity.findViewById(R.id.detail_stage);
        if (metrics.phone()) {
            activity.findViewById(R.id.home_search).setVisibility(View.GONE);
            DetailSwipeDismissHelper.attach(activity, scroll, activity.findViewById(R.id.detail_root));
        }
        activity.findViewById(R.id.detail_back).setOnClickListener(v -> activity.getOnBackPressedDispatcher().onBackPressed());
        picture = new StagePicture(stage, () -> activity.quiet() ? null : activity.covers, uuid -> shownComputer);
        bindStage(onEnd, onFavourite, onUpdate);
        rows = new GameDetailRows(activity, activity.findViewById(R.id.detail_rows), focusKey -> openStreamOptions(activity.model, focusKey), this::chooseProfile);
        about = new GameAbout(activity.findViewById(R.id.detail_about));
        bindHints(activity.findViewById(R.id.detail_hints));
        frame.setSafeAreaListener(this::place);
        // In half a screen nothing scrolls under the bar.
        scroll.setOnScrolled(pixels -> frame.setScroll(stageHalf == null ? pixels : 0));
        stage.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> scroll.setFirst(stageHalf == null ? b - t : 0));
        clearGameActions();
        if (!metrics.phone()) holdBar(true);
    }

    private void bindStage(Runnable onEnd, Runnable onFavourite, Runnable onUpdate) {
        play = stage.play();
        CharSequence bigScreenLabel = com.limelight.utils.ServerHelper.headsetBigScreenLabel(activity);
        if (bigScreenLabel != null) {
            bigScreen = stage.addAction(View.generateViewId(), R.drawable.ic_glass_play, bigScreenLabel, bigScreenLabel);
            bigScreen.setVisibility(View.GONE);
        }
        check = stage.addAction(R.id.detail_check, R.drawable.ic_refresh, text(R.string.files_refresh), text(R.string.files_refresh));
        update = stage.addAction(R.id.detail_update, R.drawable.ic_download, text(R.string.game_update_now), text(R.string.game_update_now));
        update.setOnClickListener(v -> onUpdate.run());
        favourite = stage.addAction(R.id.detail_favourite, R.drawable.ic_star, text(R.string.console_favourite_description), text(R.string.console_favourite_add));
        options = stage.addAction(R.id.detail_options, R.drawable.ic_tune, text(R.string.console_hint_options), text(R.string.console_hint_options));
        end = stage.addAction(R.id.detail_end, R.drawable.ic_glass_power, text(R.string.applist_menu_quit), text(R.string.applist_menu_quit));
        ((GlassButton) end).setDanger();
        end.setOnClickListener(v -> onEnd.run());
        favourite.setOnClickListener(v -> onFavourite.run());
        options.setOnClickListener(v -> openOptions());
        // The keys of Home's stage: a long OK on Play, and Y, X, F or Menu on any of the buttons.
        play.setOnLongClickListener(v -> openOptions());
        View.OnKeyListener more = (v, keyCode, event) -> {
            if (!InputSource.isMoreKey(event) && keyCode != KeyEvent.KEYCODE_BUTTON_X && keyCode != KeyEvent.KEYCODE_MENU) return false;
            if (event.getAction() == KeyEvent.ACTION_UP && !event.isCanceled()) openOptions();
            return true;
        };
        for (View button : new View[] {play, check, update, favourite, options, end}) button.setOnKeyListener(more);
        // What keeps a game from starting is said whole, however long its name or the PC's is.
        TextView status = stage.findViewById(R.id.stage_status);
        status.setMaxLines(2);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        facts = stage.findViewById(R.id.hero_line);
        facts.setMaxLines(4);
        stage.setTitle(activity.titleExtra == null ? "" : activity.titleExtra);
        stage.setStatus(activity.hostNameExtra, 0);
    }

    private String text(int id) {
        return activity.getString(id);
    }

    /** The room the window and the frame leave. The page runs under both, and what has the focus comes to stand between them. */
    private void place(int left, int top, int right, int bottom) {
        android.graphics.Rect fold = metrics.form == GlassForm.TELEVISION ? null : frame.hinge();
        boolean book = GlassHost.isBook(fold), rtl = scroll.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL, phone = metrics.phone();
        int width = frame.getWidth(), from = book && !rtl ? fold.right : 0, to = book && rtl ? width - fold.left : 0;
        split(fold != null);
        // With very large letters a stage may need more than its half: then the rest begins under it, not over its buttons.
        int over = fold == null ? 0 : book ? top : Math.max(fold.bottom, stageHalf.getHeight());
        GamePage page = activity.findViewById(R.id.detail_page);
        int room = PluginPlace.roomHeight(frame, top);
        if (fold == null) {
            page.place(left, frame.windowTop(), right, top, room, 0);
        } else {
            FrameLayout.LayoutParams half = (FrameLayout.LayoutParams) stageHalf.getLayoutParams();
            half.gravity = android.view.Gravity.TOP | android.view.Gravity.LEFT;
            half.leftMargin = book && rtl ? fold.right : 0;
            half.width = !book ? width : rtl ? width - fold.right : fold.left;
            stageHalf.setLayoutParams(half);
            // The destinations stand under the other half, their bar under both.
            stageHalf.place(book && rtl ? 0 : left, frame.windowTop(), book && !rtl ? 0 : right, top, room,
                    book ? PluginPlace.windowHeight(activity) - frame.foot() : fold.top);
            page.place(from > 0 ? 0 : left, 0, to > 0 ? 0 : right, 0, room, 0);
        }
        ViewGroup.MarginLayoutParams at = (ViewGroup.MarginLayoutParams) scroll.getLayoutParams();
        if (at.leftMargin != from || at.rightMargin != to || at.topMargin != over) {
            at.setMargins(from, over, to, 0);
            scroll.setLayoutParams(at);
        }
        scroll.setPane(fold != null);
        scroll.setPadding(0, 0, 0, bottom + (phone ? metrics.px(UNDER_LAST_DP) : HomeHints.room(metrics)));
        // A phone's top row leaves with the page.
        scroll.setCovered(fold != null ? 0 : (phone ? frame.windowTop() : top) + ShellFrame.fade(metrics), bottom + (phone ? 0 : HomeHints.room(metrics)));
        ViewGroup.MarginLayoutParams line = (ViewGroup.MarginLayoutParams) loading.getLayoutParams();
        int above = Math.max(0, frame.windowTop() - line.height);
        if (line.topMargin != above) {
            line.topMargin = above;
            loading.setLayoutParams(line);
        }
        HomeHints.place(activity.findViewById(R.id.detail_hints), metrics, from > 0 ? from : left, to > 0 ? to : right, bottom);
    }

    /** The stage's own half of a half-open screen, else null. */
    private GamePage stageHalf;
    /** Whether the page stood at its start when it was folded. */
    private boolean foldedAtStart;

    /** Half open the stage and the way back stand in one half and everything else scrolls in the other. */
    private void split(boolean halves) {
        if (halves == (stageHalf != null)) return;
        GamePage page = activity.findViewById(R.id.detail_page);
        View focused = activity.getCurrentFocus(), row = rowAtTop();
        View scrollFocus = scroll.findFocus();
        boolean focusInScroll = scrollFocus != null && scrollFocus != scroll;
        int at = row == null ? 0 : scroll.under(row);
        boolean start = scroll.getScrollY() == 0, front = ShowcaseGameFront.active(stage.getContext(), false);
        if (halves) foldedAtStart = start;
        // Showcase's first screen fills the whole page: who never left it gets it back, and everybody else the row at the top.
        else if (front && start && foldedAtStart) row = null;
        boolean fromStart = start && (halves || !front);
        if (halves) {
            ViewGroup root = activity.findViewById(R.id.detail_root);
            stageHalf = new GamePage(page.getContext(), null);
            root.addView(stageHalf, 0, new FrameLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT));
            stageHalf.addOnLayoutChangeListener((v, l, t, r, b, oldL, oldT, oldR, oldB) -> {
                // Asks for the frame's bars once more, now that its height is known.
                if (b - t != oldB - oldT) v.post(() -> frame.setSafeAreaListener(this::place));
            });
            page.hand(stageHalf);
            scroll.setFirst(0);
            frame.setScroll(0);
        } else {
            stageHalf.hand(page);
            ((ViewGroup) stageHalf.getParent()).removeView(stageHalf);
            stageHalf = null;
            frame.setScroll(scroll.getScrollY());
        }
        // A view that changes its place loses the focus.
        if (focused != null && focused != activity.getCurrentFocus()) focused.requestFocus();
        // The stage's button has the focus without being in the scrolled half: then the row counts.
        if (row != null || !halves) scroll.hold(row, at, fromStart, focusInScroll);
        if (activity.model != null && shownComputer != null) renderWords(activity.model);
    }

    /** The first row under the page's head, of how the game streams or of what it is. */
    private View rowAtTop() {
        View first = null;
        for (int id : new int[] {R.id.detail_rows, R.id.detail_about}) {
            ViewGroup part = activity.findViewById(id);
            for (int i = 0; i < part.getChildCount(); i++) {
                View row = part.getChildAt(i);
                if (!row.isShown() || row.getHeight() == 0 || scroll.under(row) + row.getHeight() <= 0) continue;
                if (first == null || scroll.under(row) < scroll.under(first)) first = row;
            }
        }
        return first;
    }

    // ---- The keys' line ----

    /** A phone has no room for the line. The rows pass under its fade, so it never stands on their words. */
    private void bindHints(TextView line) {
        HomeHints.fade(line);
        InputSource start = InputSource.last() != null ? InputSource.last() : metrics.form == GlassForm.TELEVISION
                ? StreamMenuHint.hasGamepad() ? InputSource.PAD : InputSource.REMOTE : InputSource.NONE;
        hints = new HomeHints(activity, metrics.phone() ? null : line, start);
        scroll.getViewTreeObserver().addOnGlobalFocusChangeListener((before, now) -> nameKeys(now));
        scroll.getViewTreeObserver().addOnTouchModeChangeListener(touch -> {
            if (touch || hints.source() != InputSource.NONE) return;
            hints.onInput(InputSource.leavingTouch(StreamMenuHint.hasGamepad(),
                    activity.getResources().getConfiguration().keyboard == Configuration.KEYBOARD_QWERTY), 0);
        });
    }

    void onInput(InputSource source, int vendor) {
        hints.onInput(source, vendor);
    }

    private void nameKeys(View focused) {
        CharSequence more = text(R.string.console_hint_options);
        if (focused == play || focused == check) hints.onFocus(((TextView) focused).length() > 0 ? ((TextView) focused).getText() : focused.getContentDescription(), more);
        else if (focused == favourite) hints.onFocus(text(R.string.console_favourite_description), more);
        else if (focused == update) hints.onFocus(text(R.string.game_update_now), more);
        else if (focused == end) hints.onFocus(end.getContentDescription(), more);
        else if (focused == options) hints.onFocus(more, null);
        else hints.onFocus(rows.opens(focused) ? text(R.string.console_hint_open) : null, null);
    }

    // ---- Focus ----

    /** Down from the bar goes to Play, whichever of its items had the focus; Up from the page's first row to Games. */
    boolean onKeyEvent(KeyEvent event) {
        if (frame == null) return false;
        if (handleFrontNavigation(event)) return true;
        if (metrics.phone()) return false;
        return ShellFocus.downFromTopRow(event, frame.topRow(), play, favourite, scroll)
                || ShellFocus.upToCurrentTab(activity, event, scroll, frame.topRow());
    }

    /** Back from the second screen of Showcase's game page returns to Play on the first screen. */
    boolean onBackPressed() {
        if (!ShowcaseGameFront.active(stage.getContext(), stageHalf != null)) return false;
        View focused = activity.getCurrentFocus();
        if (focused == null || focused.isInTouchMode() || !isInSecondScreen(focused)) return false;
        scrollToFirstScreen();
        return true;
    }

    private boolean handleFrontNavigation(KeyEvent event) {
        if (event.getAction() != KeyEvent.ACTION_DOWN || !event.hasNoModifiers()) return false;
        if (!ShowcaseGameFront.active(stage.getContext(), stageHalf != null)) return false;
        int key = event.getKeyCode();
        if (key != KeyEvent.KEYCODE_DPAD_DOWN && key != KeyEvent.KEYCODE_DPAD_UP) return false;
        View focused = activity.getCurrentFocus();
        if (focused == null || focused.getId() == R.id.detail_back) return false;
        if (key == KeyEvent.KEYCODE_DPAD_DOWN && isUnder(stage, focused)) {
            View actions = stage.findViewById(R.id.stage_actions);
            if (!isUnder(actions, focused)) return false;
            // Never skip wrapped buttons below Play: only jump to the second screen from the bottom row of stage buttons.
            int lowestTop = Integer.MIN_VALUE;
            if (actions instanceof ViewGroup) {
                ViewGroup group = (ViewGroup) actions;
                for (int i = 0; i < group.getChildCount(); i++) {
                    View child = group.getChildAt(i);
                    if (child.getVisibility() == View.VISIBLE) lowestTop = Math.max(lowestTop, child.getTop());
                }
            }
            if (focused.getTop() < lowestTop - 4) return false;
            View target = firstSecondScreenTarget();
            if (target == null) return false;
            scrollToSecondScreen();
            target.requestFocus();
            return true;
        }
        if (key == KeyEvent.KEYCODE_DPAD_UP && isInSecondScreen(focused)) {
            if (!isTopRowOfSecondScreen(focused)) return false;
            scrollToFirstScreen();
            return true;
        }
        return false;
    }

    private void scrollToSecondScreen() {
        int second = stage.getHeight();
        if (second <= 0) return;
        if (com.limelight.ui.Motion.reduced(activity)) scroll.scrollTo(0, second);
        else scroll.smoothScrollTo(0, second);
    }

    private void scrollToFirstScreen() {
        View target = play.isEnabled() ? play : favourite;
        target.requestFocus();
        if (com.limelight.ui.Motion.reduced(activity)) scroll.scrollTo(0, 0);
        else scroll.smoothScrollTo(0, 0);
    }

    private boolean isInSecondScreen(View view) {
        return isUnder(activity.findViewById(R.id.detail_rows), view)
                || isUnder(activity.findViewById(R.id.detail_about), view)
                || isUnder(activity.findViewById(R.id.detail_more), view);
    }

    private boolean isTopRowOfSecondScreen(View focused) {
        int[] loc = new int[2], pageLoc = new int[2];
        focused.getLocationInWindow(loc);
        View page = activity.findViewById(R.id.detail_page);
        if (page == null) return false;
        page.getLocationInWindow(pageLoc);
        int topInPage = loc[1] - pageLoc[1];
        // Within the top band of the second screen (first option, first clip, synopsis, or similar games).
        int secondStart = stage.getHeight();
        int band = metrics.px(96);
        if (topInPage >= secondStart && topInPage <= secondStart + band) return true;
        View firstOption = rows.first();
        return focused == firstOption;
    }

    private View firstSecondScreenTarget() {
        View first = rows.first();
        if (first != null && first.isShown() && first.isFocusable()) return first;
        for (int id : new int[] {R.id.detail_rows, R.id.detail_more, R.id.detail_about}) {
            View container = activity.findViewById(id);
            View found = findFirstFocusable(container);
            if (found != null) return found;
        }
        return null;
    }

    private static View findFirstFocusable(View root) {
        if (root == null || !root.isShown()) return null;
        if (root.isFocusable() && root.isEnabled()) return root;
        if (root instanceof ViewGroup) {
            ViewGroup g = (ViewGroup) root;
            for (int i = 0; i < g.getChildCount(); i++) {
                View found = findFirstFocusable(g.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    private static boolean isUnder(View parent, View view) {
        for (View at = view; at != null && parent != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == parent) return true;
        }
        return false;
    }

    /** Whoever uses the page has chosen where the focus is: a Play that becomes possible later does not take it. */
    void onInteraction() {
        holdBar(false);
        if (stoodIn) activity.focusPending = false;
        stoodIn = false;
    }

    /** With keys something has the focus from the start: Play, or while the game cannot start what stands beside it. */
    private void focusStart() {
        takeFocus();
        if (!activity.focusPending || stoodIn || loading.getVisibility() != View.VISIBLE) holdBar(false);
    }

    /** A page that still loads has nothing to press: Android would give the bar the focus until Play is there. A key has it at once. */
    private void holdBar(boolean hold) {
        if (frame.topRow() instanceof ViewGroup) {
            ((ViewGroup) frame.topRow()).setDescendantFocusability(hold ? ViewGroup.FOCUS_BLOCK_DESCENDANTS : ViewGroup.FOCUS_BEFORE_DESCENDANTS);
        }
    }

    private void takeFocus() {
        if (!activity.focusPending || play.isInTouchMode()) return;
        if (play.isEnabled()) {
            activity.focusPending = false;
            stoodIn = false;
            play.requestFocus();
        } else if (!stoodIn && loading.getVisibility() != View.VISIBLE && favourite.isEnabled() && scroll.findFocus() == null) {
            stoodIn = favourite.requestFocus();
        }
    }

    // ---- What the page says ----

    /** While the PC and game are unresolved there is no settings target or game action. */
    private void clearGameActions() {
        for (View button : new View[] {play, check, update, favourite, options, end}) button.setEnabled(false);
        check.setVisibility(View.GONE);
        update.setVisibility(View.GONE);
        end.setVisibility(View.GONE);
        rows.clear();
    }

    void pcRemoved() {
        clearGameActions();
        setLoading(false);
        stage.setStatus(text(R.string.scut_not_paired), R.attr.glassOffline);
        stage.setFacts(null, 0);
    }

    void setLoading(boolean visible) {
        loading.setVisibility(visible ? View.VISIBLE : View.GONE);
        focusStart();
    }

    /** The cover pressed on Home comes along: its picture is on the stage from the first frame (CoverGlide). */
    void arrive(CoverGlide.Carried cover) {
        picture.arrive(cover, activity.titleExtra == null ? "" : activity.titleExtra);
        CoverGlide.arrive(activity, cover, cover.sharp ? stage.cover() : null, stage::coverSlot);
    }

    /** The page leaves: its cover goes back to the card it came from. */
    boolean leave(String key) {
        return CoverGlide.leave(activity, key, stage.coverImage(), stage.coverShown(), stage::coverSlot);
    }

    /** A cover that was still loading has arrived, or the PC has none. */
    void refreshPicture() {
        picture.refresh();
    }

    void render(GameDetailModel m, ComputerDetails computer) {
        shownComputer = computer;
        activity.setTitle(m.title);
        stage.setTitle(m.title);
        // The key is Home's: the picture it showed for the game is there at once.
        picture.show(new StagePicture.Subject(HomeAmbience.gameKey(activity.hostUuid, m.appId, m.title), m.title, activity.hostUuid,
                m.appId, m.source), false);
        lookUp(m);
        renderAbout(m);
        renderWords(m);
        renderPlay(m);
        renderUpdate(m);
        end.setVisibility(offersEnd(m) ? View.VISIBLE : View.GONE);
        end.setEnabled(offersEnd(m));
        String quit = text(com.limelight.computers.GameAction.quitLabel(computer));
        if (!quit.contentEquals(end.getContentDescription())) stage.setActionWord(end, quit, quit);
        favourite.setEnabled(true);
        options.setEnabled(true);
        renderFavourite(activity.favouriteCache);
        rows.render(m, computer, configurable(m), activity.hiddenCache);
        // Up from the first row is Play again, not whichever button stands over the row's middle.
        if (!metrics.phone()) rows.first().setNextFocusUpId(play.isEnabled() ? play.getId() : View.NO_ID);
        focusStart();
    }

    /**
     * The line over the title: the state, or where the game is from and how long it was played. The line under it: what matters now, or
     * what is known of the game.
     */
    private void renderWords(GameDetailModel m) {
        String store = m.source == null ? null : Stores.name(m.source.storeSource, m.source.storeName);
        String time = m.source == null || m.source.playtimeMinutes == null ? null : HomeStage.playtime(activity, m.source.playtimeMinutes.longValue());
        String played = time == null ? null : activity.getString(R.string.console_played_time, time);
        String hdr = m.source != null && m.source.hdrSupported ? text(R.string.host_profile_hdr) : null;
        List<String> genres = known == null ? new ArrayList<>() : known.genres.subList(0, Math.min(2, known.genres.size()));
        String kinds = HomeStage.join(genres.toArray(new String[0]));
        boolean runs = m.state == GameDetailModel.State.RUNNING || m.runsForOtherDevice;
        CharSequence state;
        int dot;
        if (!m.hostOnline) {
            state = HomeStage.join(text(isChecking(m) ? R.string.pc_checking : R.string.console_host_offline), m.hostName);
            dot = R.attr.glassOffline;
        } else if (runs || m.state == GameDetailModel.State.SUSPENDED) {
            state = activity.getString(runs ? R.string.console_running_on : R.string.console_suspended_on, m.hostName);
            dot = runs ? R.attr.glassOk : R.attr.glassWarn;
        } else if (m.blockedNote() != 0) {
            // Play is off: say why ("Not installed on Living-room PC").
            state = activity.getString(m.blockedNote(), m.hostName);
            dot = R.attr.glassOffline;
        } else {
            state = null;
            dot = 0;
        }
        String year = known == null || known.releaseYear == null || known.releaseYear <= 0 ? null : String.valueOf(known.releaseYear);
        boolean fronts = ShowcaseGameFront.active(stage.getContext(), stageHalf != null);
        if (stage.plugin != null) {
            stage.plugin.setFrontFacts(fronts ? ShowcaseGameFront.shortFacts(activity, m, known) : null,
                    this::scrollToSecondScreen, () -> {
                        if (activity.model != null && shownComputer != null) renderWords(activity.model);
                    });
        }
        boolean cleanFront = fronts && (stage.plugin == null || stage.plugin.frontFactsFit());
        if (state != null) {
            stage.setStatus(state, dot);
        } else if (cleanFront) {
            // Showcase front keeps the header clean (facts live in one row under Play); reserve one blank line so Play stays put.
            stage.setStatus(activity.severalPcs() ? m.hostName : " ", 0);
            if (!activity.severalPcs()) stage.findViewById(R.id.stage_status_line).setVisibility(View.INVISIBLE);
        } else {
            // With several PCs the line also says which one this copy of the game is on.
            stage.setStatus(HomeStage.join(store, activity.severalPcs() || store == null && played == null ? m.hostName : null, played), 0);
        }
        GameUpdate waiting = m.update();
        String replaces = state == null && m.otherRunningTitle != null ? activity.getString(R.string.console_detail_replaces, m.otherRunningTitle) : null;
        // Play still works with an update to come: the store updates the game first, and this says so before the press.
        String note = !m.hostOnline ? activity.isWakeWaiting() ? activity.wakeWaitText(m.hostName) : null
                : waiting == null ? replaces : replaces == null ? waiting.words(activity) : waiting.words(activity) + "\n" + replaces;
        facts.setAccessibilityLiveRegion(note == null ? View.ACCESSIBILITY_LIVE_REGION_NONE : View.ACCESSIBILITY_LIVE_REGION_POLITE);
        if (note != null) stage.setFacts(note, R.attr.glassWarn);
        else if (cleanFront) stage.setFacts(null, 0);
        else stage.setFacts(state != null ? HomeStage.join(store, kinds, played, hdr) : HomeStage.join(kinds, year, hdr), 0);
    }

    /** What IGDB knows of the game, from a record kept on disk or a lookup in the background. */
    private void lookUp(GameDetailModel m) {
        if (activity.quiet()) return;
        GameInfo.Game game = new GameInfo.Game(m.title, m.source == null ? null : m.source.gameId,
                m.source == null ? null : m.source.storeSource, m.source == null ? null : m.source.storeId);
        String id = game.name + "\n" + game.gameId + "\n" + game.storeSource + "\n" + game.storeId;
        if (id.equals(knownFor)) return;
        knownFor = id;
        steamId = GameInfo.steamId(game);
        lookedUp = game;
        loadingFacts = false;
        factsAnswered = false;
        about.loading(false);
        applyFacts(null);
        activity.lookUpFacts(game, found -> {
            // The player's last choice of Steam or IGDB is in what was found.
            if (activity.isFinishing() || activity.isDestroyed() || !id.equals(knownFor)) return;
            factsAnswered = true;
            applyFacts(found);
        });
    }

    private JSONObject found;

    /** What {@link #applyFacts} drew last, or null. */
    JSONObject facts() {
        return found;
    }

    void applyFacts(JSONObject found) {
        this.found = found;
        known = GameInfoModel.details(found);
        fromSteam = found != null && "steam".equals(found.optString("nightjar_source"));
        renderAbout(activity.model);
        if (about.plugin != null && about.plugin.wantsSimilar()) activity.similarGames(about.plugin, known);
        if (activity.model != null && found != null && shownComputer != null) renderWords(activity.model);
    }

    private void renderAbout(GameDetailModel game) {
        boolean asks = game != null && !activity.quiet();
        // With IGDB keys it can always be asked again: while Steam's info comes first, or when its own lookup brought nothing.
        boolean igdb = asks && lookedUp != null && (fromSteam || factsAnswered && (known == null || known.isEmpty()))
                && GameInfo.factsWanted(activity) && GameInfo.isGame(lookedUp);
        about.show(known, game == null ? null : game.source, fromSteam, found != null && found.optBoolean("filled"),
                steamId == null || !asks || fromSteam ? null : this::fetchSteam, igdb ? this::fetchIgdb : null);
    }

    private void fetchIgdb() {
        if (loadingFacts || lookedUp == null || !com.limelight.computers.GameAction.inFront(activity)) return;
        String key = knownFor;
        loadingFacts = true;
        about.loading(true);
        GameInfo.get(activity).requestIgdb(lookedUp, answer -> {
            if (activity.isFinishing() || activity.isDestroyed() || !key.equals(knownFor)) return;
            loadingFacts = false;
            about.loading(false);
            if (answer.facts != null) applyFacts(answer.facts);
            else failed(answer.refused ? R.string.game_info_igdb_refused : R.string.game_info_igdb_unavailable, this::fetchIgdb);
        });
    }

    private void failed(int why, Runnable again) {
        if (!com.limelight.computers.GameAction.inFront(activity)) return;
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                .setMessage(why)
                .setPositiveButton(R.string.library_retry, (dialog, which) -> again.run()).create());
    }

    private void fetchSteam() {
        if (loadingFacts || steamId == null || !com.limelight.computers.GameAction.inFront(activity)) return;
        String key = knownFor;
        loadingFacts = true;
        about.loading(true);
        GameInfo.get(activity).requestSteam(lookedUp, steamId, facts -> {
            if (activity.isFinishing() || activity.isDestroyed() || !key.equals(knownFor)) return;
            loadingFacts = false;
            about.loading(false);
            if (facts != null) applyFacts(facts);
            else failed(R.string.game_info_steam_unavailable, this::fetchSteam);
        });
    }

    void renderFavourite(boolean starred) {
        favourite.setIconResource(starred ? R.drawable.ic_star_filled : R.drawable.ic_star);
        favourite.setSelected(starred);
        favourite.setContentDescription(text(starred ? R.string.console_favourite_remove : R.string.console_favourite_add));
    }

    void renderHidden(boolean hidden) {
        rows.drawHidden(hidden);
    }

    // ---- What the page offers ----

    /** The game runs, and the PC lets this device quit it: not a friend with an invite, nor a game another device started. */
    private boolean offersEnd(GameDetailModel m) {
        return m.endAction != GameDetailModel.EndAction.NONE && shownComputer != null && shownComputer.canQuitGame();
    }

    /** Update now, for a device that may start games on the PC, as the PC checks too. */
    private void renderUpdate(GameDetailModel m) {
        boolean offered = m.offersUpdate() && shownComputer != null && shownComputer.hasPermission(ComputerDetails.PERMISSION_LAUNCH);
        if (!offered && update.isFocused()) play.requestFocus();
        update.setVisibility(offered ? View.VISIBLE : View.GONE);
        update.setEnabled(offered);
    }

    /** The PC is away, can be woken from here and may then start the game: Play is Wake up the PC and play. */
    boolean offersWake(GameDetailModel m) {
        ComputerDetails pc = shownComputer;
        return !m.hostOnline && OfflineLook.isAway(pc) && !activity.checking()
                && pc.serverCert != null && m.blocked() == GameDetailModel.Blocked.NONE
                && pc.hasPermission(ComputerDetails.PERMISSION_LAUNCH) && activity.wakeable(m);
    }

    private boolean isChecking(GameDetailModel m) {
        return !m.hostOnline && (!OfflineLook.isAway(shownComputer) || activity.checking() || activity.rechecking());
    }

    /** The PC is being asked, or has answered: its line and Play say the same. */
    void renderCheck(GameDetailModel m) {
        renderWords(m);
        renderPlay(m);
    }

    /** A saved game always offers a check. Only a separate, explicit wake can queue a launch. */
    private void renderPlay(GameDetailModel m) {
        ComputerDetails pc = shownComputer;
        boolean checking = isChecking(m);
        boolean waking = activity.isWakeWaiting();
        boolean wake = offersWake(m);
        boolean asks = !m.hostOnline && !wake;
        int checkLabel = checking ? R.string.pc_checking : R.string.files_refresh;
        if (asks) {
            play.setText(checkLabel);
            play.setIconResource(R.drawable.ic_refresh);
        } else if (wake) {
            play.setText(waking ? R.string.wol_waking_pc : checking ? R.string.pc_checking : R.string.console_wake_and_play);
            play.setIconResource(R.drawable.ic_glass_power);
        } else {
            play.setText(m.resumes() ? R.string.applist_menu_resume : R.string.library_play);
            play.setIconResource(R.drawable.ic_glass_play);
        }
        play.setEnabled(!checking && (!m.hostOnline || m.canStart()));
        play.setOnClickListener(v -> {
            if (m != activity.model || !v.isEnabled()) return;
            if (asks) activity.checkAgain(pc);
            else activity.playFromPage(pc);
        });
        check.setVisibility(wake ? View.VISIBLE : View.GONE);
        check.setEnabled(wake && !waking && !checking);
        stage.setActionWord(check, text(checkLabel), text(checkLabel));
        check.setOnClickListener(v -> {
            if (m == activity.model && v.isEnabled()) activity.checkAgain(pc);
        });
        if (bigScreen != null) {
            boolean showBigScreen = m.hostOnline && !checking && m.canStart();
            bigScreen.setVisibility(showBigScreen ? View.VISIBLE : View.GONE);
            bigScreen.setEnabled(showBigScreen);
            bigScreen.setOnClickListener(v -> {
                if (m == activity.model && v.isEnabled()) activity.playBigScreenFromPage(pc);
            });
        }
        if (play.isFocused() || check.isFocused()) nameKeys(play.isFocused() ? play : check);
    }

    /** Saved games can be configured offline. This never changes the active profile or starts a stream. */
    private boolean configurable(GameDetailModel m) {
        return m != null && activity.hostUuid.equals(m.hostUuid) && !m.hostUuid.isEmpty()
                && (m.appId > 0 || m.source != null && !TextUtils.isEmpty(m.source.appUuid));
    }

    private void openStreamOptions(GameDetailModel m, String focusKey) {
        if (activity.model != m || !configurable(m) || activity.isFinishing() || activity.isDestroyed()) return;
        ComputerDetails current = activity.currentHost();
        // A PC that was removed meanwhile has no settings to open.
        if (!options.isEnabled() || current != null && !HostFeed.samePc(shownComputer, current)) return;
        if (m.source != null && !TextUtils.isEmpty(m.source.appUuid)) {
            HostStreamSettings.showGame(activity, m.hostUuid, m.hostName, m.source.appUuid, m.appId, m.title, focusKey);
        } else {
            HostStreamSettings.showLibraryGame(activity, m.hostUuid, m.hostName, rows.settingsStableId(m), m.appId, m.title, focusKey);
        }
    }

    /** Everything else the page offers, as Home's menu of a game has it. */
    private boolean openOptions() {
        GameDetailModel m = activity.model;
        if (m == null || !options.isEnabled()) return false;
        List<CharSequence> labels = new ArrayList<>();
        List<Runnable> actions = new ArrayList<>();
        if (offersEnd(m)) {
            labels.add(end.getContentDescription());
            actions.add(end::performClick);
        }
        if (configurable(m)) {
            String key = m.source == null ? "" : m.source.stableId();
            labels.add(OpenPlay.menuLabel(activity, m.hostUuid, m.appId, key));
            actions.add(() -> OpenPlay.toggle(activity, m.hostUuid, m.hostName, m.appId, key, m.title));
        }
        if (m.appId != 0) {
            labels.add(text(R.string.picture_choose));
            actions.add(activity::choosePicture);
        }
        if (GameDetailRows.offersHide(m)) {
            boolean hidden = activity.hiddenCache;
            labels.add(text(hidden ? R.string.applist_menu_show_app : R.string.applist_menu_hide_app));
            actions.add(() -> activity.setHidden(!hidden));
        }
        if (labels.isEmpty()) return false;
        UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                .setTitle(m.title)
                .setItems(labels.toArray(new CharSequence[0]), (dialog, which) -> actions.get(which).run())
                .setNegativeButton(android.R.string.cancel, null).create());
        return true;
    }

    /** Opens the profile chooser; a choice is the active profile, and the values above follow it. */
    private void chooseProfile() {
        if (profileSheet != null && profileSheet.isShowing()) return;
        showProfileSheet(StreamProfilePicker.chooser(activity, activity::rerender));
    }

    private void showProfileSheet(ActionSheet picker) {
        if (profileSheet != null && profileSheet.isShowing()) return;
        if (picker != null) {
            profileSheet = picker;
            picker.setOnDismissListener(d -> {
                if (profileSheet == picker) profileSheet = null;
            });
            picker.show();
        }
    }

    void destroy() {
        if (rows != null) rows.picker.clear();
        if (picture != null) picture.destroy();
        if (profileSheet != null) {
            if (profileSheet.isShowing()) profileSheet.dismiss();
            profileSheet = null;
        }
    }
}
