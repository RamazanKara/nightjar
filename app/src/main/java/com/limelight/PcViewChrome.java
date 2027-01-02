package com.limelight;

import android.content.res.Configuration;
import android.content.res.Resources;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
import android.text.TextUtils;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.GridView;
import android.widget.TextView;

import androidx.core.widget.TextViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.computers.HostMenu;
import com.limelight.console.HomeHints;
import com.limelight.grid.PcGridAdapter;
import com.limelight.tips.TipCard;
import com.limelight.ui.AdaptiveGridView;
import com.limelight.ui.FirstRunView;
import com.limelight.ui.GlassButton;
import com.limelight.ui.GlassForm;
import com.limelight.ui.InputSource;
import com.limelight.ui.Motion;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.ScanPulseView;
import com.limelight.ui.ShellFocus;
import com.limelight.ui.ShellFrame;

/**
 * The PCs page in the frame, for {@link PcView}: the title with Add PC and the list, or on the first run the words over the scan and
 * the PCs it has found under them. It has the place of each, the way they scroll, the footer under the list, the keys' line and the
 * focus after a stream or another screen.
 */
final class PcViewChrome {
    /** What the page shows. */
    enum Page {
        /** No PC yet. */
        SEARCHING,
        /** A few PCs, none of them paired: they stand under the first run's words. */
        FOUND,
        /** The user's PCs. */
        LIST
    }

    private final PcView view;

    /** Past this many PCs found it is a list, whatever their state. */
    private static final int MOST_FOUND = 3;
    /** A PC's card: the words, or a title that stands still, leave the page at least this. */
    private static final int CARD_DP = 164;

    /** From the frame's bar to the head, from the head to the list, and the keys' line at the foot. */
    private static final int OVER_HEAD_DP = 8, UNDER_HEAD_DP = 12;
    /** A phone too low for the scan over its words has them alone. */
    private static final int LOW_PHONE_DP = 560;

    private FirstRunView noPcFoundLayout;
    private TextView discoveryMessage;
    private GlassButton discoveryAdd;
    private final FirstRunWords firstRun;
    /** PCs are being looked for: the poller runs. */
    private boolean discovering;
    private ScanPulseView pulse;
    private AbsListView pcList;
    private Page page;
    /** Resumed and not yet back in the window's focus: the first focus after a stream or another screen. */
    private boolean resumedFocusPending;
    // What the keys do on the selected PC shows once a key or button was the last input, not a touch; a TV has only keys.
    private boolean keysAreLastInput;
    private InputSource hintSource;
    private int hintVendor;
    /** Set with the page's views: the activity makes this object before it has a window to ask. */
    private GlassForm form;
    private PageMetrics metrics;
    private ShellFrame frame;
    private View head, listFrame;
    /** A stream tip under the title, for a player who comes back here instead of Home. */
    private TipCard tip;
    /** What the frame's bars and the window take from each side. */
    private int left, top, right, bottom;
    /** What the list keeps free under its last row. */
    private int listFoot;
    private final androidx.activity.OnBackPressedCallback unmarkBack =
            new androidx.activity.OnBackPressedCallback(false) {
                @Override
                public void handleOnBackPressed() {
                    if (pcList instanceof AdaptiveGridView) ((AdaptiveGridView) pcList).clearMarkedAction();
                    setEnabled(false);
                }
            };

    PcViewChrome(PcView view) {
        this.view = view;
        firstRun = new FirstRunWords(view);
    }

    void bindViews() {
        discoveryMessage = view.findViewById(R.id.discovery_message);
        discoveryAdd = view.findViewById(R.id.discovery_add);
        HomeHints.fade(view.findViewById(R.id.pc_options_hint));
        // A sentence of its own size in each form; the scan beside it needs the room on a wide window.
        TextViewCompat.setTextAppearance(discoveryMessage, form == GlassForm.PHONE ? R.style.TextAppearance_Nightjar_Stage_Phone
                : metrics.large ? R.style.TextAppearance_Nightjar_Stage_Handheld : R.style.TextAppearance_Nightjar_PageTitle);
        discoveryMessage.setTextColor(MaterialColors.getColor(discoveryMessage, com.google.android.material.R.attr.colorOnSurface));
        firstRun.bind();
        noPcFoundLayout.setOnScrolled(this::follow);
        // Translated words can wrap differently without resizing the window, and the list starts under them.
        View.OnLayoutChangeListener under = (v, l, t, r, b, ol, ot, or, ob) -> {
            if (b - t != ob - ot) v.post(this::place);
        };
        view.findViewById(R.id.first_run).addOnLayoutChangeListener(under);
        head.addOnLayoutChangeListener(under);
        // A PC that pairs, or goes away, while the page is open.
        view.pcGridAdapter.registerDataSetObserver(new android.database.DataSetObserver() {
            @Override public void onChanged() {
                if (page != Page.SEARCHING && !view.knownComputers().isEmpty()) showPage();
            }
        });
        setDiscovering(discovering);
    }

    /** Discovery started or stopped. */
    void setDiscovering(boolean discovering) {
        this.discovering = discovering;
        if (discoveryMessage != null) {
            boolean spins = discovering && !Motion.reduced(view);
            view.findViewById(R.id.pc_list_spinner).setVisibility(spins ? View.VISIBLE : View.GONE);
            // Without the spinner the footer's words start on the page's edge.
            Resources res = view.getResources();
            startMargin(R.id.pc_list_searching, spins ? res.getDimensionPixelSize(R.dimen.nj_space_m) : 0);
            startMargin(R.id.pc_list_help, res.getDimensionPixelSize(spins ? R.dimen.pc_list_help_start : R.dimen.pair_link_start));
            view.findViewById(R.id.first_run_searching).setVisibility(discovering ? View.VISIBLE : View.GONE);
        }
        showScan();
        firstRun.search(discovering && view.knownComputers().isEmpty());
    }

    private int count() {
        return view.pcGridAdapter == null ? 0 : view.pcGridAdapter.getCount();
    }

    /** The scan runs while PCs are looked for and none is listed; the view itself rests while it is not on screen. */
    private void showScan() {
        if (pulse == null) return;
        pulse.setScanning(discovering && view.knownComputers().isEmpty());
        pulse.setFound(page == Page.FOUND ? count() : 0);
    }

    void onResume() {
        resumedFocusPending = true;
    }

    private void setUpTip() {
        if (tip != null) tip.pause();
        tip = view.findViewById(R.id.stream_tip_card);
        tip.setOnButtonFocus(this::bringHeadBack);
        tip.attach(new TipCard.Page() {
            @Override public boolean hasRoom() { return page == Page.LIST; }
            @Override public boolean blank() { return page == null || page == Page.SEARCHING; }
            @Override public void changed() {
                orderForReader();
                place();
            }
            @Override public void takeFocus() { if (pcList != null) pcList.requestFocus(); }
        });
    }

    /** The page is in front; not until its views are there. */
    void resumeTip() {
        if (tip != null) tip.resume();
    }

    void pauseTip() {
        if (tip != null) tip.pause();
    }

    void stopTip() {
        if (tip != null) tip.stop();
    }

    void onDestroy() {
        firstRun.stop();
    }

    /** The page's parts in the frame. */
    void setUpGlass() {
        form = GlassForm.of(view);
        metrics = PageMetrics.of(view);
        frame = view.findViewById(R.id.glass_host);
        head = view.findViewById(R.id.pc_head);
        listFrame = view.findViewById(R.id.pc_list_frame);
        noPcFoundLayout = view.findViewById(R.id.no_pc_found_layout);
        pulse = view.findViewById(R.id.first_run_pulse);
        MaterialButton add = view.findViewById(R.id.manuallyAddPc);
        if (add.getPaint().measureText(add.getText().toString()) > view.getResources().getDisplayMetrics().widthPixels * .4f) {
            // A long translation in large type would leave the title no room.
            add.setText(null);
            add.setIconPadding(0);
        }
        View.OnFocusChangeListener back = (v, focused) -> {
            if (focused && !v.isInTouchMode()) bringHeadBack();
        };
        add.setOnFocusChangeListener(back);
        for (int id : new int[] {R.id.show_hidden_devices, R.id.discovery_reveal}) {
            View reveal = view.findViewById(id);
            reveal.setOnFocusChangeListener(back);
            reveal.setOnClickListener(v -> {
                view.showHiddenDevices = !view.showHiddenDevices;
                view.refreshVisibility();
            });
        }
        for (int id : new int[] {R.id.discovery_settings, R.id.discovery_scan, R.id.discovery_add, R.id.discovery_help, R.id.discovery_vpn, R.id.first_run_transfer_action, R.id.first_run_headset_alpha_report, R.id.pc_head_headset_alpha_report}) {
            view.findViewById(id).setOnFocusChangeListener(back);
        }
        setUpTip();
        hintSource = InputSource.last() != null ? InputSource.last() : com.limelight.ui.StreamMenuHint.hasGamepad() ? InputSource.PAD : InputSource.REMOTE;
        keysAreLastInput = form == GlassForm.TELEVISION;
        listFrame.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            // Rings reach out of the page's parts; the rows under a TV's fixed title end where it does.
            v.setClipBounds(isHeadFixed() ? new Rect(0, 0, r - l, b - t) : null);
        });
        // Last: the frame reports the safe area at once, and that needs everything in its place.
        frame.setSafeAreaListener(this::layOutInFrame);
    }

    /** The content's place, inside what the frame's bars and the window leave. */
    void layOutInFrame(int left, int top, int right, int bottom) {
        this.left = left;
        this.top = top;
        this.right = right;
        this.bottom = bottom;
        placeFirstRun();
        // Whether the first PCs fit under the words depends on the window too.
        if (page == Page.FOUND || page == Page.LIST) showPage();
        place();
    }

    /**
     * A TV's title stands still over its rows, as on All games. Everywhere else, over the first PCs, and where large type leaves no
     * room for a whole card under it, the head leaves with the rows.
     */
    private boolean isHeadFixed() {
        if (form != GlassForm.TELEVISION || page == Page.FOUND) return false;
        Configuration config = view.getResources().getConfiguration();
        int above = top + metrics.px(OVER_HEAD_DP + UNDER_HEAD_DP) + view.getResources().getDimensionPixelSize(R.dimen.touch_target);
        View headsetAlpha = view.findViewById(R.id.pc_head_headset_alpha);
        if (headsetAlpha != null && headsetAlpha.getVisibility() == View.VISIBLE) {
            above += headsetAlpha.getHeight() + ((ViewGroup.MarginLayoutParams) headsetAlpha.getLayoutParams()).topMargin;
        }
        if (tip != null && tip.getVisibility() == View.VISIBLE) above += tip.getHeight() + ((ViewGroup.MarginLayoutParams) tip.getLayoutParams()).topMargin;
        return metrics.px(config.screenHeightDp) - above - bottom - keysFoot() - metrics.px(UNDER_HEAD_DP) >= card(config);
    }

    /** What a TV's keys take at the page's foot. */
    private int keysFoot() {
        return HomeHints.foot(metrics, view.findViewById(R.id.pc_options_hint));
    }

    private int card(Configuration config) {
        return Math.round(metrics.px(CARD_DP) * Math.max(1f, config.fontScale));
    }

    /** The words' and the scan's place: the desktop app's first run has the same. */
    private void placeFirstRun() {
        Configuration config = view.getResources().getConfiguration();
        int width = metrics.px(config.screenWidthDp), height = metrics.px(config.screenHeightDp);
        int side = metrics.marginPx(), over = top + metrics.px(OVER_HEAD_DP);
        float x, y, step;
        int foot = 0;
        if (form == GlassForm.PHONE) {
            // Larger words need the room the bird has.
            step = Math.max(metrics.px(36), Math.min(metrics.px(96),
                    Math.min(height * .083f, width * .18f) / Math.max(1f, config.fontScale)));
            if (config.screenHeightDp < LOW_PHONE_DP) {
                x = width - right - side - step;
                y = top + step;
            } else {
                x = left + (width - left - right) / 2f;
                y = top + 1.35f * step;
                over = Math.round(y + 1.05f * step);
            }
        } else {
            step = Math.max(metrics.px(40), Math.min(metrics.px(104), height * .096f));
            x = width * (FirstRunView.isNarrow(view) ? .8f : .73f);
            y = frame.windowTop() + height * .34f;
            // The actions stand where Play stands on Home.
            foot = frame.windowTop() + (metrics.large ? metrics.px(Math.max(400, Math.min(760, config.screenHeightDp * .56f)) - 24)
                    : Math.round(height * .5f) - metrics.px(12));
        }
        int beside = Math.round(x - step) - metrics.px(UNDER_HEAD_DP) - left - side;
        if (config.getLayoutDirection() == View.LAYOUT_DIRECTION_RTL) x = width - x;
        pulse.place(x, y, step);
        noPcFoundLayout.setBird(beside, Math.round(pulse.birdFoot()));
        noPcFoundLayout.place(left + side, over, right + side, foot, metrics.px(UNDER_HEAD_DP));
        bottomMargin(noPcFoundLayout, bottom);
    }

    private void startMargin(int id, int margin) {
        View part = view.findViewById(id);
        ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) part.getLayoutParams();
        if (params.getMarginStart() == margin) return;
        params.setMarginStart(margin);
        part.setLayoutParams(params);
    }

    private static void bottomMargin(View part, int margin) {
        ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) part.getLayoutParams();
        if (params.bottomMargin == margin) return;
        params.bottomMargin = margin;
        part.setLayoutParams(params);
    }

    /** The head, then the list under it: as the list's own padding while the two scroll together. */
    private void place() {
        if (frame == null) return;
        int start = left + metrics.marginPx(), end = right + metrics.marginPx();
        int over = top + metrics.px(OVER_HEAD_DP);
        if (head.getPaddingLeft() != start || head.getPaddingTop() != over || head.getPaddingRight() != end) head.setPadding(start, over, end, 0);
        int foot = page == Page.FOUND ? view.findViewById(R.id.first_run).getHeight()
                : Math.max(head.getHeight(), over + view.getResources().getDimensionPixelSize(R.dimen.touch_target)) + metrics.px(UNDER_HEAD_DP);
        boolean fixed = isHeadFixed(), television = form == GlassForm.TELEVISION;
        ViewGroup.MarginLayoutParams list = (ViewGroup.MarginLayoutParams) listFrame.getLayoutParams();
        // A fixed head's rows keep the room for the first one's ring inside their own frame.
        int ring = metrics.px(UNDER_HEAD_DP), listTop = fixed ? foot - ring : 0;
        int listBottom = bottom + (television ? keysFoot() : 0);
        if (list.topMargin != listTop || list.bottomMargin != listBottom) {
            list.topMargin = listTop;
            list.bottomMargin = listBottom;
            listFrame.setLayoutParams(list);
        }
        listFoot = television ? metrics.px(UNDER_HEAD_DP) : HomeHints.room(metrics);
        if (pcList != null) {
            int above = fixed ? ring : foot;
            if (pcList.getPaddingLeft() != start || pcList.getPaddingTop() != above || pcList.getPaddingRight() != end
                    || pcList.getPaddingBottom() != listFoot) {
                boolean atStart = pcList.getChildCount() > 0 && scrolledAway() == 0;
                pcList.setPadding(start, above, end, listFoot);
                // The grid keeps its rows where they were: at its start it would begin a little scrolled.
                if (atStart) pcList.setSelection(Math.max(0, pcList.getSelectedItemPosition()));
            }
        }
        View footer = view.findViewById(R.id.pc_list_footer);
        TextView hint = view.findViewById(R.id.pc_options_hint);
        footer.setPadding(start, 0, end, 0);
        HomeHints.place(hint, metrics, left, right, bottom);
        follow();
    }

    /** The head and the scan leave with the page as it scrolls, and the canvas comes up behind the bar. */
    private void follow() {
        if (frame == null) return;
        int away = scrolledAway();
        head.setTranslationY(page == Page.LIST ? -Math.min(away, head.getHeight()) : 0f);
        View words = view.findViewById(R.id.first_run);
        words.setTranslationY(page == Page.FOUND ? -Math.min(away, words.getHeight()) : 0f);
        pulse.setTranslationY(-Math.min(away, frame.getHeight() + metrics.px(LOW_PHONE_DP)));
        frame.setScroll(away);
        // A TV's list ends over the keys: rows go out under the fade only where there are more of them.
        Drawable fade = view.findViewById(R.id.pc_options_hint).getBackground();
        if (fade != null && form == GlassForm.TELEVISION) fade.setAlpha(pcList != null && pcList.canScrollList(1) ? 255 : 0);
    }

    private int scrolledAway() {
        if (page == null || page == Page.SEARCHING) return noPcFoundLayout.getScrollY();
        if (pcList == null || pcList.getChildCount() == 0 || isHeadFixed()) return 0;
        // Past the first row the head has long gone.
        if (pcList.getFirstVisiblePosition() > 0) return frame.getHeight() + metrics.px(LOW_PHONE_DP);
        return Math.max(0, pcList.getPaddingTop() - pcList.getChildAt(0).getTop());
    }

    /** The first card is whole before any key: where the head leaves it too little room, the page starts a little scrolled. */
    private void revealSelected() {
        if (pcList == null || !pcList.hasFocus() || pcList.isInTouchMode() || isHeadFixed()) return;
        View card = pcList.getSelectedView();
        if (card == null) return;
        int below = card.getBottom() - (pcList.getHeight() - pcList.getPaddingBottom());
        int over = card.getTop() - top - metrics.px(UNDER_HEAD_DP);
        if (Math.min(below, over) > 0) pcList.scrollListBy(Math.min(below, over));
    }

    /** The head may have scrolled away when a key goes to its button. */
    private void bringHeadBack() {
        if (pcList != null && page != Page.SEARCHING && scrolledAway() > 0) pcList.setSelection(0);
    }

    /** Which page these PCs make. A PC being checked or gone away stays in the list, with what can be done about it. */
    private Page pageNow() {
        // Filtering the grid must not change which page the discovered PCs belong to.
        java.util.Collection<PcView.ComputerObject> known = view.knownComputers();
        if (known.isEmpty()) return Page.SEARCHING;
        if (known.size() > MOST_FOUND) return Page.LIST;
        for (PcView.ComputerObject pc : known) {
            if (pc.rowState() != PcGridAdapter.RowState.NOT_PAIRED) return Page.LIST;
        }
        Configuration config = view.getResources().getConfiguration();
        int width = noPcFoundLayout.getWidth() > 0 ? noPcFoundLayout.getWidth() : metrics.px(config.screenWidthDp);
        int height = frame.getHeight() > 0 ? frame.getHeight() : metrics.px(config.screenHeightDp);
        int room = height - bottom - (form == GlassForm.TELEVISION ? keysFoot() : 0);
        return room - noPcFoundLayout.headHeight(width) >= card(config) ? Page.FOUND : Page.LIST;
    }

    /** Shows the page these PCs make, if it is another one than before. */
    private void showPage() {
        // First: the room for the PCs under the words depends on what these say.
        firstRun.setFound(!view.knownComputers().isEmpty());
        Page next = pageNow(), before = page;
        if (next == before) {
            showScan();
            return;
        }
        page = next;
        View add = view.findViewById(R.id.manuallyAddPc);
        boolean onAdd = add.isFocused() || discoveryAdd.isFocused();
        boolean words = next != Page.LIST;
        noPcFoundLayout.setHead(next == Page.FOUND);
        noPcFoundLayout.setVisibility(words ? View.VISIBLE : View.GONE);
        pulse.setVisibility(words ? View.VISIBLE : View.GONE);
        view.findViewById(R.id.first_run_found).setVisibility(next == Page.FOUND ? View.VISIBLE : View.GONE);
        head.setVisibility(words ? View.GONE : View.VISIBLE);
        add.setVisibility(words ? View.GONE : View.VISIBLE);
        view.findViewById(R.id.pcFragmentContainer).setVisibility(next == Page.SEARCHING ? View.GONE : View.VISIBLE);
        if (form != GlassForm.PHONE) ShellFocus.setTabsNextFocusDown(view, words ? R.id.discovery_add : R.id.fragmentView);
        orderForReader();
        if (next == Page.SEARCHING && before != null) {
            // Removing the last PC starts a fresh search with the same help as first run.
            setDiscovering(discovering);
        } else {
            showScan();
        }
        tip.roomChanged();
        place();
        // Add PC is another button on the other page: it keeps the focus.
        if (onAdd && before != null && before != Page.SEARCHING) (words ? discoveryAdd : add).requestFocus();
    }

    /** A screen reader reads the page's head before its PCs. */
    private void orderForReader() {
        if (pcList == null) return;
        View firstRunAlpha = view.findViewById(R.id.first_run_headset_alpha_report);
        View listAlpha = view.findViewById(R.id.pc_head_headset_alpha_report);
        int afterId;
        if (page == Page.FOUND) {
            afterId = firstRunAlpha != null && firstRunAlpha.isShown()
                    ? R.id.first_run_headset_alpha_report : R.id.first_run_transfer_action;
        } else if (tip.getVisibility() == View.VISIBLE) {
            afterId = tip.last().getId();
        } else if (listAlpha != null && listAlpha.isShown()) {
            afterId = R.id.pc_head_headset_alpha_report;
        } else {
            afterId = R.id.manuallyAddPc;
        }
        pcList.setAccessibilityTraversalAfter(afterId);
    }

    /** What the keys do on the selected PC. */
    void showSelection() {
        if (pcList == null) return;
        Object item = pcList.getSelectedItem();
        PcView.ComputerObject computer = item instanceof PcView.ComputerObject ? (PcView.ComputerObject) item : null;
        TextView hint = view.findViewById(R.id.pc_options_hint);
        if (hintSource == null) return;
        String more = view.getString(R.string.console_hint_options);
        boolean marked = form == GlassForm.TELEVISION && pcList instanceof AdaptiveGridView
                && ((AdaptiveGridView) pcList).isActionMarked();
        CharSequence go = computer == null ? null : marked ? more : goWord(computer);
        // Where OK opens the options, the key for them has nothing to add.
        CharSequence line = computer == null ? null : HomeHints.line(view, hintSource, hintVendor, go, more.contentEquals(go == null ? "" : go) ? null : more);
        setSelectionText(hint, line != null ? line : "");
    }

    private static void setSelectionText(TextView label, CharSequence text) {
        if (TextUtils.equals(text, label.getText())) return;
        label.setText(text);
        // A selection may arrive during grid layout, after the title and key caps were measured.
        if (label.isInLayout()) label.post(label::requestLayout);
    }

    /** What OK does on this PC, which is what a tap does: the word must not promise anything else. */
    private CharSequence goWord(PcView.ComputerObject computer) {
        PcGridAdapter.RowState state = computer.rowState();
        boolean quickResume = false;
        try {
            quickResume = android.preference.PreferenceManager.getDefaultSharedPreferences(view)
                    .getBoolean("checkbox_quick_resume", false);
        } catch (ClassCastException ignored) {
        }
        if (LaunchPolicy.resumesOnPcTap(quickResume, state == PcGridAdapter.RowState.RUNNING)) {
            return view.getString(R.string.applist_menu_resume);
        }
        if (state == PcGridAdapter.RowState.RUNNING) {
            return view.getString(PcGridAdapter.opensMenu(view, state) ? R.string.console_hint_options : R.string.console_hint_open);
        }
        int word = PcGridAdapter.actionWord(view, computer);
        return word == 0 ? null : view.getString(word);
    }

    boolean onKeyEvent(KeyEvent event) {
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            InputSource source = InputSource.of(event);
            if (source != null) {
                InputSource.remember(source);
                hintSource = source;
                hintVendor = InputSource.vendorOf(event);
            }
            setKeysAreLastInput(true);
        }
        if (form == null) return false;
        if (betweenWordsAndList(event) || passTip(event)) return true;
        // Up from the page goes to the current item of the bar, as on Home; on a phone that one is at the foot.
        if (form == GlassForm.PHONE) return false;
        View bar = frame.topRow(), list = pcList != null ? pcList : view.findViewById(R.id.fragmentView);
        // Words that have scrolled come back first.
        if (!noPcFoundLayout.canScrollVertically(-1) && ShellFocus.upToCurrentTab(view, event, noPcFoundLayout, bar)) return true;
        if (page != Page.LIST) return ShellFocus.downFromTopRow(event, bar, firstRun.first());
        return ShellFocus.upToCurrentTab(view, event, list, bar) || ShellFocus.upToCurrentTab(view, event, head, bar)
                || ShellFocus.downFromTopRow(event, bar, list) || ShellFocus.downFromHead(event, head, list);
    }

    /** Up and Down between the first run's words and the PCs under them; the focus search can't tell, since the list has the whole page. */
    private boolean betweenWordsAndList(KeyEvent event) {
        if (page != Page.FOUND || pcList == null || event.getAction() != KeyEvent.ACTION_DOWN || !event.hasNoModifiers()) return false;
        View transfer = view.findViewById(R.id.first_run_transfer_action);
        View alphaReport = view.findViewById(R.id.first_run_headset_alpha_report);
        boolean alphaShown = alphaReport != null && alphaReport.isShown();
        if (event.getKeyCode() == KeyEvent.KEYCODE_DPAD_DOWN && noPcFoundLayout.hasFocus()) {
            View help = view.findViewById(R.id.discovery_help);
            // When the actions wrap, visit the next row before the transfer card and the PC cards.
            if (discoveryAdd.isFocused() && help.getTop() > discoveryAdd.getTop()) return help.requestFocus();
            View reveal = view.findViewById(R.id.discovery_reveal);
            if (reveal.isShown() && !reveal.isFocused() && !transfer.isFocused()
                    && !(alphaShown && alphaReport.isFocused()) && reveal.getTop() > help.getTop()) {
                return reveal.requestFocus();
            }
            if (transfer.isShown() && !transfer.isFocused() && !(alphaShown && alphaReport.isFocused())) {
                return transfer.requestFocus();
            }
            if (alphaShown && !alphaReport.isFocused()) {
                return alphaReport.requestFocus();
            }
            if (!pcList.requestFocus()) return false;
            pcList.setSelection(0);
            return true;
        }
        if (event.getKeyCode() == KeyEvent.KEYCODE_DPAD_UP) {
            if (pcList.hasFocus() && pcList.getSelectedItemPosition() < Math.max(1, ((GridView) pcList).getNumColumns())) {
                if (pcList instanceof AdaptiveGridView) ((AdaptiveGridView) pcList).clearMarkedAction();
                if (alphaShown) return alphaReport.requestFocus();
                return transfer.isShown() ? transfer.requestFocus() : discoveryAdd.requestFocus();
            }
            if (alphaShown && alphaReport.isFocused()) {
                return transfer.isShown() ? transfer.requestFocus() : discoveryAdd.requestFocus();
            }
            if (transfer.isFocused()) {
                return discoveryAdd.requestFocus();
            }
        }
        return false;
    }

    /** Up and Down through a stream tip, between Add PC and the list: the focus search can't tell here either. */
    private boolean passTip(KeyEvent event) {
        boolean up = event.getKeyCode() == KeyEvent.KEYCODE_DPAD_UP;
        View entry = tip.entry();
        if (entry == null || page != Page.LIST || pcList == null || event.getAction() != KeyEvent.ACTION_DOWN || !event.hasNoModifiers()
                || !up && event.getKeyCode() != KeyEvent.KEYCODE_DPAD_DOWN) return false;
        View add = view.findViewById(R.id.manuallyAddPc);
        if (tip.hasFocus()) {
            View line = tip.nextLine(up);
            return (line != null ? line : up ? add : pcList).requestFocus();
        }
        if (!up) return (add.isFocused() || form != GlassForm.PHONE && scrolledAway() == 0 && frame.topRow().hasFocus()) && entry.requestFocus();
        if (!pcList.hasFocus() || pcList.getSelectedItemPosition() >= (pcList instanceof GridView ? Math.max(1, ((GridView) pcList).getNumColumns()) : 1)) {
            return false;
        }
        if (pcList instanceof AdaptiveGridView) ((AdaptiveGridView) pcList).clearMarkedAction();
        return entry.requestFocus();
    }

    void onTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            setKeysAreLastInput(false);
        }
    }

    private void setKeysAreLastInput(boolean keys) {
        keysAreLastInput = keys;
        updateOptionsHint();
        showSelection();
    }

    private void updateOptionsHint() {
        View hint = view.findViewById(R.id.pc_options_hint);
        if (hint != null && view.pcGridAdapter != null) {
            // Invisible, not gone, while a pointer is in use: the list must not resize on every input switch.
            boolean onList = form != GlassForm.TELEVISION || (pcList != null && pcList.hasFocus());
            hint.setVisibility(view.pcGridAdapter.getCount() == 0 ? View.GONE
                    : keysAreLastInput && onList ? View.VISIBLE : View.INVISIBLE);
        }
    }

    private View revealButton() {
        return view.findViewById(page == Page.FOUND ? R.id.discovery_reveal : R.id.show_hidden_devices);
    }

    private void updateReveal(MaterialButton reveal, int hidden) {
        reveal.setVisibility(hidden == 0 ? View.GONE : View.VISIBLE);
        if (hidden > 0) {
            reveal.setText(view.getString(view.showHiddenDevices ? R.string.show_fewer_devices : R.string.show_hidden_devices, hidden));
            reveal.setIconResource(view.showHiddenDevices ? R.drawable.ic_visibility_off : R.drawable.ic_visibility);
        }
    }

    void updateEmptyState() {
        int hidden = view.hiddenCount();
        updateReveal(view.findViewById(R.id.show_hidden_devices), hidden);
        updateReveal(view.findViewById(R.id.discovery_reveal), hidden);
        View listAlpha = view.findViewById(R.id.pc_head_headset_alpha_report);
        boolean alphaShown = listAlpha != null && listAlpha.getVisibility() == View.VISIBLE
                && view.findViewById(R.id.pc_head_headset_alpha).getVisibility() == View.VISIBLE;
        int afterAdd = hidden > 0 ? R.id.show_hidden_devices
                : alphaShown ? R.id.pc_head_headset_alpha_report : R.id.fragmentView;
        view.findViewById(R.id.manuallyAddPc).setNextFocusDownId(afterAdd);
        view.findViewById(R.id.show_hidden_devices).setNextFocusDownId(
                alphaShown ? R.id.pc_head_headset_alpha_report : R.id.fragmentView);
        if (listAlpha != null) {
            listAlpha.setNextFocusUpId(hidden > 0 ? R.id.show_hidden_devices : R.id.manuallyAddPc);
            listAlpha.setNextFocusDownId(R.id.fragmentView);
        }
        View listAlphaCard = view.findViewById(R.id.pc_head_headset_alpha);
        if (listAlphaCard instanceof android.widget.LinearLayout && listAlphaCard.getVisibility() == View.VISIBLE && metrics != null) {
            int avail = Math.max(1, view.getResources().getDisplayMetrics().widthPixels - left - right);
            FirstRunView.fitHeadsetAlphaCard(
                    (android.widget.LinearLayout) listAlphaCard,
                    view.findViewById(R.id.pc_head_headset_alpha_text),
                    listAlpha, avail, metrics.px(400),
                    view.getResources().getDimensionPixelSize(R.dimen.space_m));
        }
        boolean wasEmpty = page == null || page == Page.SEARCHING;
        showPage();
        updateOptionsHint();
        if (form != GlassForm.PHONE) showSelection();
        placeListFooter();
        if (form != GlassForm.PHONE && page == Page.LIST) {
            ShellFocus.setTabsNextFocusDown(view, count() == 0 ? R.id.show_hidden_devices : R.id.fragmentView);
        }
        if (hidden > 0 && count() == 0) {
            View reveal = revealButton();
            if (!reveal.isInTouchMode()) reveal.requestFocus();
        } else if (wasEmpty && page != Page.SEARCHING && pcList != null && !pcList.isInTouchMode()) {
            // The first PC replaced the empty state, which held focus; give it to the list, not the shell bar.
            claimListFocus();
        }
    }

    /**
     * Puts the footer just under the last PC, as long as every PC shows and the footer fits above the tab bar; otherwise it
     * waits, invisible. It fills the screen a few PCs leave empty with what a new user needs next: the list is still
     * looking, and how to connect a PC that does not appear. A TV has none, and over the first PCs the words say both.
     * <p>It is placed by its top margin, not a translation, which focus search ignores; while it shows, Down from the
     * last row goes through its link.
     */
    void placeListFooter() {
        View footer = view.findViewById(R.id.pc_list_footer);
        View container = view.findViewById(R.id.pcFragmentContainer);
        if (footer == null || pcList == null || view.pcGridAdapter == null) return;
        int count = view.pcGridAdapter.getCount();
        boolean show = false;
        if (form != GlassForm.TELEVISION && page == Page.LIST && count > 0 && container.getVisibility() == View.VISIBLE
                && pcList.getFirstVisiblePosition() == 0 && pcList.getChildCount() == count) {
            View last = pcList.getChildAt(count - 1);
            int top = container.getTop() + pcList.getTop() + last.getBottom()
                    + view.getResources().getDimensionPixelSize(R.dimen.space_l);
            int room = ((View) footer.getParent()).getHeight() - listFoot;
            ViewGroup.MarginLayoutParams params = (ViewGroup.MarginLayoutParams) footer.getLayoutParams();
            if (params.topMargin != top) {
                params.topMargin = top;
                footer.setLayoutParams(params);
            }
            show = top + footer.getHeight() <= room;
        }
        int visibility = show ? View.VISIBLE : View.INVISIBLE;
        if (footer.getVisibility() != visibility) footer.setVisibility(visibility);
        linkListFooter(show);
    }

    /** With the footer shown its link sits under the PCs, for the D-pad and for a screen reader. */
    private void linkListFooter(boolean shown) {
        View help = view.findViewById(R.id.pc_list_help);
        pcList.setNextFocusDownId(shown ? R.id.pc_list_help : View.NO_ID);
        help.setNextFocusUpId(R.id.fragmentView);
        // A screen reader reads the views in layout order, footer last, unless told where the footer comes.
        help.setAccessibilityTraversalAfter(R.id.fragmentView);
    }

    private boolean focusIsLoose() {
        View focus = view.getCurrentFocus();
        return focus == null || isInside(focus, R.id.shell_bar) || isInside(focus, R.id.no_pc_found_layout);
    }

    void onWindowFocusChanged(boolean hasFocus) {
        if (!hasFocus || !resumedFocusPending) return;
        resumedFocusPending = false;
        // Back from a stream a pad or a remote drove (its menu's Disconnect), the PC that runs the game takes the ring, so A
        // acts at once. This window can still be in the touch mode its last tap left: the keys of the screen before end it.
        if (pcList == null || view.pcGridAdapter == null || view.pcGridAdapter.getCount() == 0) return;
        // Back from adding a PC to the button that led there.
        if (page == Page.FOUND && noPcFoundLayout.hasFocus()) return;
        boolean touch = pcList.isInTouchMode();
        InputSource last = InputSource.last();
        if (touch && (last == null || last == InputSource.NONE)) return;
        boolean ringShown = !touch && pcList.hasFocus() && pcList.getSelectedItemPosition() != android.widget.AdapterView.INVALID_POSITION;
        if (ringShown || (!pcList.hasFocus() && !focusIsLoose())) return;
        // Out of touch mode first: a list in touch mode keeps no selection.
        if (touch) pcList.requestFocusFromTouch();
        for (int i = 0; i < view.pcGridAdapter.getCount(); i++) {
            Object item = view.pcGridAdapter.getItem(i);
            if (item instanceof PcView.ComputerObject && ((PcView.ComputerObject) item).rowState() == PcGridAdapter.RowState.RUNNING) {
                pcList.setSelection(i);
                break;
            }
        }
        if (!touch) claimListFocus();
    }

    private void claimListFocus() {
        if (!focusIsLoose() || pcList.requestFocus()) return;
        // The list cannot take focus yet; it tries again after its next layout. Not from inside that layout: the grid asks
        // for a layout of its own to mark the selected PC, and a request made while its layout runs is lost.
        pcList.addOnLayoutChangeListener(new View.OnLayoutChangeListener() {
            @Override
            public void onLayoutChange(View v, int l, int t, int r, int b, int ol, int ot, int or, int ob) {
                v.removeOnLayoutChangeListener(this);
                v.post(() -> {
                    if (!v.isInTouchMode() && focusIsLoose()) v.requestFocus();
                });
            }
        });
    }

    private boolean isInside(View target, int containerId) {
        if (target.getId() == containerId) return true;
        android.view.ViewParent p = target.getParent();
        while (p != null) {
            if (p instanceof View && ((View) p).getId() == containerId) return true;
            p = p.getParent();
        }
        return false;
    }

    void bindListView(AbsListView listView, PcViewActions actions) {
        pcList = listView;
        listView.setAdapter(view.pcGridAdapter);
        view.pcGridAdapter.setList(listView);
        orderForReader();
        place();
        view.pcGridAdapter.setActions(new PcGridAdapter.Actions() {
            @Override public void onResume(PcView.ComputerObject computer) { actions.onComputerAction(computer, HostMenu.RESUME); }
            @Override public void onMain(PcView.ComputerObject computer) { actions.onComputerTapped(computer); }
            @Override public void onSettings(PcView.ComputerObject computer) { actions.onComputerAction(computer, HostMenu.PC_SETTINGS); }
            @Override public void onUpdateHost(PcView.ComputerObject computer) { actions.onComputerAction(computer, HostMenu.UPDATE_HOST); }
        });
        listView.setOnItemSelectedListener(new android.widget.AdapterView.OnItemSelectedListener() {
            @Override public void onItemSelected(android.widget.AdapterView<?> parent, View v, int position, long id) { showSelection(); }
            @Override public void onNothingSelected(android.widget.AdapterView<?> parent) { showSelection(); }
        });
        listView.setOnItemClickListener((parent, v, position, id) ->
                actions.onComputerTapped((PcView.ComputerObject) view.pcGridAdapter.getItem(position)));
        listView.setOnItemLongClickListener((parent, v, position, id) -> {
            view.showComputerMenu((PcView.ComputerObject) view.pcGridAdapter.getItem(position));
            return true;
        });
        if (listView instanceof AdaptiveGridView) {
            AdaptiveGridView grid = (AdaptiveGridView) listView;
            grid.setEndFocusTarget(view.findViewById(R.id.manuallyAddPc));
            unmarkBack.remove();
            unmarkBack.setEnabled(grid.isActionMarked());
            grid.setOnMarkChanged(() -> {
                unmarkBack.setEnabled(grid.isActionMarked());
                if (form == GlassForm.TELEVISION) showSelection();
            });
            view.getOnBackPressedDispatcher().addCallback(view, unmarkBack);
        } else {
            unmarkBack.setEnabled(false);
        }
        if (form == GlassForm.TELEVISION) listView.setOnFocusChangeListener((v, focused) -> updateOptionsHint());
        listView.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            follow();
            placeListFooter();
            v.post(this::revealSelected);
            // A game title can arrive after selection, without moving the D-pad.
            if (form == GlassForm.TELEVISION) showSelection();
        });
        listView.setOnScrollListener(new AbsListView.OnScrollListener() {
            @Override public void onScrollStateChanged(AbsListView v, int state) { }
            @Override public void onScroll(AbsListView v, int first, int visible, int total) {
                follow();
                placeListFooter();
            }
        });
        if (count() == 0) (view.hiddenCount() > 0 ? revealButton() : firstRun.first()).requestFocus();
        else if (!listView.isInTouchMode()) listView.requestFocus(); // content first, not the shell bar
    }
}
