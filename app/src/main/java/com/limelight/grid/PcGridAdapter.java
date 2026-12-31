package com.limelight.grid;

import android.content.Context;
import android.graphics.drawable.Drawable;
import android.util.SparseIntArray;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.AdapterView;
import android.widget.GridView;
import android.widget.ImageView;
import android.widget.ProgressBar;
import android.widget.TextView;

import androidx.appcompat.content.res.AppCompatResources;
import androidx.core.view.ViewCompat;
import androidx.core.view.accessibility.AccessibilityNodeInfoCompat.AccessibilityActionCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.PcView;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.nvstream.wol.WakeTargets;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AppTheme;
import com.limelight.ui.GlassButton;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PcRow;
import com.limelight.ui.TouchTargets;
import com.limelight.update.HostUpdateChecker;

import java.util.Collections;
import java.util.Comparator;
import java.util.List;

/**
 * Grid adapter presenting paired and discovered PCs grouped by live status, one card each on every form: the running game's
 * cover or the PC's glyph, name and state, one action, the PC's settings and More.
 */
public class PcGridAdapter extends GenericGridAdapter<PcView.ComputerObject> {
    /** What a PC row says, in the order rows are listed. */
    public enum RowState {
        RUNNING, READY, NOT_PAIRED, CHECKING, WAKING, OFFLINE;

        /** Rows sort in groups: running, online and paired, unpaired, then the PCs that don't answer. */
        int group() {
            return this == WAKING ? OFFLINE.ordinal() : ordinal();
        }
    }

    public PcGridAdapter(Context context, PreferenceConfiguration prefs) {
        super(context, R.layout.pc_grid_item);
    }

    public void addComputer(PcView.ComputerObject computer) {
        holdSelection();
        itemList.add(computer);
        sortList();
    }

    private void sortList() {
        Collections.sort(itemList, Comparator.comparingInt((PcView.ComputerObject computer) -> computer.rowState().group())
                .thenComparing(computer -> computer.details.displayName(), String.CASE_INSENSITIVE_ORDER));
    }

    public void showComputers(java.util.Collection<PcView.ComputerObject> computers, boolean showHidden) {
        holdSelection();
        itemList.clear();
        for (PcView.ComputerObject pc : computers) {
            if (!pc.hidden || showHidden) itemList.add(pc);
        }
        notifyDataSetChanged();
    }

    @Override
    public void notifyDataSetChanged() {
        holdSelection();
        // A PC changes group when it starts a game, pairs or stops answering.
        sortList();
        // The ring stays on its PC, not on the slot the PC left. The grid is given the PC's new position before it hears
        // of the change, which it then keeps as it would have kept the old one. A PC that is gone leaves the grid's own.
        int position = held == null || list == null ? -1 : itemList.indexOf(held);
        if (position >= 0) list.setSelection(position);
        held = null;
        rowsMoved = false;
        rowHeights.clear();
        super.notifyDataSetChanged();
    }

    @Override
    public View getView(int position, View convertView, ViewGroup parent) {
        View card = super.getView(position, convertView, parent);
        ((PcRow) card).setRowHeight(parent instanceof GridView ? width -> rowHeight((GridView) parent, position, width) : null);
        return card;
    }

    /** What the tallest of the cards beside {@code position} needs at this width; measured once until the PCs change. */
    private int rowHeight(GridView grid, int position, int width) {
        int columns = grid.getNumColumns();
        if (columns < 2) return 0;
        if (width != measuredWidth || columns != measuredColumns) {
            measuredWidth = width;
            measuredColumns = columns;
            rowHeights.clear();
        }
        int row = position / columns, known = rowHeights.get(row, -1);
        if (known >= 0) return known;
        if (measured == null) measured = LayoutInflater.from(context).inflate(R.layout.pc_grid_item, grid, false);
        int tallest = 0;
        for (int i = row * columns; i < Math.min(itemList.size(), (row + 1) * columns); i++) {
            bindWords(measured, itemList.get(i));
            measured.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            tallest = Math.max(tallest, measured.getMeasuredHeight());
        }
        rowHeights.put(row, tallest);
        return tallest;
    }

    /** The grid that shows these rows; a refresh keeps its selection on the same PC. */
    public void setList(AbsListView list) {
        this.list = list;
        held = null;
        rowsMoved = false;
    }

    /**
     * Notes the PC the D-pad's ring is on before the rows first change since the grid last heard of them; afterwards the
     * grid's selected position no longer names it. A grid without focus, or in touch mode, shows no ring and keeps none.
     */
    private void holdSelection() {
        if (rowsMoved) return;
        rowsMoved = true;
        held = null;
        if (list == null || list.isInTouchMode() || !list.hasFocus()) return;
        int position = list.getSelectedItemPosition();
        if (position >= 0 && position < itemList.size()) held = itemList.get(position);
    }

    public static RowState rowState(ComputerDetails details, boolean waking) {
        if (details.state == ComputerDetails.State.ONLINE) {
            if (details.pairState != PairingManager.PairState.PAIRED) {
                return RowState.NOT_PAIRED;
            }
            return details.hasRunningGame() ? RowState.RUNNING : RowState.READY;
        }
        if (waking) {
            return RowState.WAKING;
        }
        return details.state == ComputerDetails.State.OFFLINE ? RowState.OFFLINE : RowState.CHECKING;
    }

    /** The game the host reports as running, from its app list, or null when the list doesn't have it. */
    public static NvApp runningApp(List<NvApp> apps, ComputerDetails details) {
        if (apps == null || !details.hasRunningGame()) {
            return null;
        }
        for (NvApp app : apps) {
            if (app.getControl() == NvApp.Control.NONE &&
                    app.matchesRunningApp(details.runningGameId, details.runningGameUuid)) {
                return app;
            }
        }
        return null;
    }

    /** The row's one status line, such as "Playing Racing Game" or "Offline". */
    public static String statusText(Context context, PcView.ComputerObject computer) {
        switch (computer.rowState()) {
            case RUNNING:
                return computer.runningGame != null ?
                        context.getString(R.string.pc_status_playing, computer.runningGame.getAppName()) :
                        context.getString(R.string.pc_status_playing_unknown);
            case READY: {
                // Away from home, the line names the internet path in use.
                String path = com.limelight.computers.InternetPlay.pathLabel(context, computer.details.internetPath);
                return path != null ? context.getString(R.string.internet_path_label, path) :
                        context.getString(R.string.pc_status_online);
            }
            case NOT_PAIRED:
                return context.getString(R.string.pc_status_not_paired);
            case WAKING:
                return context.getString(R.string.pc_status_waking);
            case OFFLINE:
                return computer.checking ? context.getString(R.string.pc_checking)
                        : offlineReason(context, computer.details, context.getString(R.string.pc_offline));
            default:
                return context.getString(com.limelight.computers.Away.checkingText(computer.details));
        }
    }

    /**
     * A running game's cover was not on disk when its row looked for it. Only a bind looks again, so the grid has to
     * keep refreshing until it is there.
     */
    public boolean awaitsCover() {
        if (tiles == null) {
            return false;
        }
        for (PcView.ComputerObject computer : itemList) {
            if (computer.runningGame != null && computer.rowState() == RowState.RUNNING
                    && tiles.missed(computer.details.uuid, computer.runningGame)) {
                return true;
            }
        }
        return false;
    }

    /** On a TV no key reaches the Resume on a PC's card: OK on a PC that runs a game opens its menu, which starts with Resume. */
    public static boolean opensMenu(Context context, RowState state) {
        return state == RowState.RUNNING && GlassForm.of(context) == GlassForm.TELEVISION;
    }

    /** What tapping the row does, named for screen readers. */
    public static int mainActionLabel(Context context, PcView.ComputerObject computer) {
        if (opensMenu(context, computer.rowState())) return R.string.pc_accessibility_actions;
        switch (computer.rowState()) {
            case RUNNING:
            case READY:
                return R.string.library_open;
            case NOT_PAIRED:
                return R.string.pcview_menu_pair_pc;
            case WAKING:
                return wakes(context, computer) ? R.string.pcview_menu_send_wol : R.string.pc_accessibility_actions;
            case OFFLINE:
                return computer.details.anotherCertificate ? R.string.pair_again
                        : wakes(context, computer) ? R.string.pcview_menu_send_wol : R.string.files_refresh;
            default:
                return R.string.pc_accessibility_actions;
        }
    }

    /** Whether this device can wake the PC. */
    public static boolean wakes(Context context, PcView.ComputerObject computer) {
        return WakeOnLanSender.isEnabled(context) && WakeTargets.hasMac(context, computer.details);
    }

    /** What a PC's visible action does. */
    public interface Actions {
        /** The running PC's Resume. */
        void onResume(PcView.ComputerObject computer);

        /** What a tap on the row does: Open, Wake, Check again or Pair. */
        void onMain(PcView.ComputerObject computer);

        /** The settings kept for this PC. */
        default void onSettings(PcView.ComputerObject computer) { }

        /** One-tap host update from the PC card's update line, when the host offers in-app updates. */
        default void onUpdateHost(PcView.ComputerObject computer) { }
    }

    public void setActions(Actions actions) {
        this.actions = actions;
    }

    /**
     * Why an away PC is away, or {@code otherwise}. Another certificate at its address comes first: its fix (pair
     * again, if the PC was set up again) is the user's to make. From another network, what to do about
     * it comes next; else a PC that gave this device internet play details says which paths failed and why.
     */
    public static String offlineReason(Context context, ComputerDetails details, String otherwise) {
        if (details.anotherCertificate) {
            return context.getString(R.string.pc_another_answers);
        }
        int advice = com.limelight.computers.Away.adviceText(details, 0);
        if (advice != 0) {
            return context.getString(advice);
        }
        return details.unreachable != null ? details.unreachable : otherwise;
    }

    /** The short line under a PC's name, real data only: the game it plays, or its state in a word. */
    public static String shortStatus(Context context, PcView.ComputerObject computer) {
        switch (computer.rowState()) {
            case RUNNING:
                return computer.runningGame != null ? computer.runningGame.getAppName() :
                        context.getString(R.string.pc_status_playing_unknown);
            case READY:
                return context.getString(R.string.pc_status_online);
            case NOT_PAIRED:
                return context.getString(R.string.pc_status_not_paired);
            case WAKING:
                return context.getString(R.string.pc_status_waking);
            case OFFLINE:
                return context.getString(computer.checking ? R.string.pc_checking
                        : com.limelight.computers.Away.offlineText(computer.details));
            default:
                return context.getString(com.limelight.computers.Away.checkingText(computer.details));
        }
    }

    /** The word on a PC's action, or 0 for none (a PC being checked or waking). */
    public static int actionWord(Context context, PcView.ComputerObject computer) {
        switch (computer.rowState()) {
            case RUNNING:
                return R.string.applist_menu_resume;
            case READY:
                return R.string.console_hint_open;
            case NOT_PAIRED:
                return R.string.pcview_menu_pair_pc;
            case OFFLINE:
                return computer.details.anotherCertificate ? R.string.pair_again
                        : wakes(context, computer) ? R.string.pc_action_wake : R.string.files_refresh;
            default:
                return 0;
        }
    }

    @Override
    public void populateView(View parentView, ImageView imgView, ProgressBar prgView, TextView txtView, PcView.ComputerObject obj) {
        RowState state = obj.rowState();
        boolean checking = state == RowState.CHECKING;
        // The running game's cover lies over the PC's glyph, which shows until the cover is there and when there is none.
        imgView.setVisibility(checking ? View.INVISIBLE : View.VISIBLE);
        prgView.setVisibility(checking ? View.VISIBLE : View.GONE);
        if (tiles == null) tiles = new TileBackdrops(context);
        tiles.show(parentView.findViewById(R.id.grid_backdrop), obj.details.uuid, obj.runningGame, state);
        String status = bindWords(parentView, obj);

        parentView.setContentDescription(context.getString(R.string.library_item_description, obj.details.displayName(), status));
        // The grid owns taps and long presses; name both for screen readers and route them back to it.
        ViewCompat.replaceAccessibilityAction(parentView, AccessibilityActionCompat.ACTION_CLICK,
                context.getString(mainActionLabel(context, obj)), (view, arguments) -> {
                    AdapterView<?> grid = grid(view);
                    int position = grid == null ? AdapterView.INVALID_POSITION : grid.getPositionForView(view);
                    return position != AdapterView.INVALID_POSITION &&
                            grid.performItemClick(view, position, grid.getItemIdAtPosition(position));
                });
        ViewCompat.replaceAccessibilityAction(parentView, AccessibilityActionCompat.ACTION_LONG_CLICK,
                context.getString(R.string.pc_accessibility_actions), (view, arguments) -> openOptions(view));
    }

    /** Everything on the card that has words, and so its height. Returns its state as a screen reader says it. */
    private String bindWords(View parentView, PcView.ComputerObject obj) {
        RowState state = obj.rowState();
        ((TextView) parentView.findViewById(R.id.grid_text)).setText(obj.details.displayName());
        TextView statusView = parentView.findViewById(R.id.grid_status);
        String prefix = obj.hidden ? context.getString(R.string.console_filter_hidden) + " · " : "";
        statusView.setText(prefix + shortStatus(context, obj));
        mark(statusView, state == RowState.NOT_PAIRED ? R.drawable.ic_glass_lock : statusDot(state),
                state == RowState.NOT_PAIRED ? R.dimen.pc_state_lock : R.dimen.pc_state_dot, state == RowState.NOT_PAIRED);
        bindActions(parentView, obj);

        String status = prefix + statusText(context, obj);
        String installable = com.limelight.computers.HostMenu.updateOffer(obj.details, state);
        String update = installable != null
                ? installable
                : HostUpdateChecker.availableVersion(context, obj.details.uuid, obj.details.caps);
        TextView updateView = parentView.findViewById(R.id.grid_update);
        updateView.setVisibility(update == null ? View.GONE : View.VISIBLE);
        boolean touch = installable != null && GlassForm.of(context) != GlassForm.TELEVISION;
        updateView.setOnClickListener(!touch ? null : v -> {
            if (actions != null) actions.onUpdateHost(obj);
        });
        updateView.setClickable(touch);
        updateView.setEnabled(touch);
        updateView.setImportantForAccessibility(touch ? View.IMPORTANT_FOR_ACCESSIBILITY_YES : View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        if (update != null) {
            updateView.setText(context.getString(installable != null ? R.string.host_update_pill : R.string.host_update_available, update));
            updateView.setContentDescription(installable == null ? null
                    : context.getString(R.string.host_update_pill_a11y, obj.details.displayName(), update));
            // What can be pressed is in full ink and carries its mark; news alone is as quiet as the state above it.
            updateView.setTextColor(MaterialColors.getColor(updateView, touch ? com.google.android.material.R.attr.colorOnSurface
                    : com.google.android.material.R.attr.colorOnSurfaceVariant));
            updateView.setTypeface(touch ? AppTheme.strongFace(context) : AppTheme.face(context));
            mark(updateView, touch ? R.drawable.ic_download : 0, R.dimen.pc_state_lock, true);
            status += ". " + updateView.getText();
        }
        return status;
    }

    /** The dot or the glyph before a line, as large as it is drawn beside words, in the line's own ink when {@code tinted}. */
    private void mark(TextView line, int drawable, int sizeDimen, boolean tinted) {
        Drawable icon = drawable == 0 ? null : AppCompatResources.getDrawable(context, drawable);
        if (icon != null) {
            icon = icon.mutate();
            int size = context.getResources().getDimensionPixelSize(sizeDimen);
            icon.setBounds(0, 0, size, size);
            if (tinted) icon.setTint(line.getCurrentTextColor());
        }
        line.setCompoundDrawablesRelative(icon, null, null, null);
    }

    /**
     * Whether a PC's action is ruby: it is on every PC that is up (Resume, Open or Pair), wherever it stands in the list
     * (nightjar#445). Wake and Check again, on a PC that is away, are quiet.
     */
    static boolean leads(RowState state) {
        return state == RowState.RUNNING || state == RowState.READY || state == RowState.NOT_PAIRED;
    }

    /**
     * One action on a PC: the ruby fill while it is up, the quiet control while it is away. Resume resumes the
     * running game; every other word does what a tap on the PC does.
     */
    private void bindActions(View parent, PcView.ComputerObject obj) {
        RowState state = obj.rowState();
        GlassButton primary = parent.findViewById(R.id.grid_resume);
        GlassButton quiet = parent.findViewById(R.id.grid_action);
        View settings = parent.findViewById(R.id.grid_settings);
        // Touch is the only way into the update line, which is lower than a finger: it gets a 48dp touch area in its place.
        TouchTargets.apply((ViewGroup) parent, primary, quiet, settings, parent.findViewById(R.id.grid_more), parent.findViewById(R.id.grid_update));
        // No key of a remote reaches the gear; the PC's menu has the same settings.
        settings.setVisibility(obj.details.pairState == PairingManager.PairState.PAIRED
                && GlassForm.of(context) != GlassForm.TELEVISION ? View.VISIBLE : View.GONE);
        settings.setContentDescription(context.getString(R.string.library_item_description,
                context.getString(R.string.pc_menu_settings), obj.details.displayName()));
        settings.setOnClickListener(v -> {
            if (actions != null) actions.onSettings(obj);
        });
        int word = actionWord(context, obj);
        boolean leading = word != 0 && leads(state);
        primary.setVisibility(leading ? View.VISIBLE : View.GONE);
        quiet.setVisibility(!leading && word != 0 ? View.VISIBLE : View.GONE);
        if (word == 0) return;
        boolean resumes = state == RowState.RUNNING;
        GlassButton shown = leading ? primary : quiet;
        shown.setText(word);
        shown.setIconResource(resumes ? R.drawable.ic_glass_play : word == R.string.pc_action_wake ? R.drawable.ic_glass_power
                : word == R.string.files_refresh ? R.drawable.ic_refresh : 0);
        shown.setOnClickListener(v -> {
            if (actions == null) return;
            if (resumes) actions.onResume(obj);
            else actions.onMain(obj);
        });
    }

    /** The dot beside a PC's state; a PC that is not paired has a lock instead. */
    static int statusDot(RowState state) {
        return state == RowState.NOT_PAIRED ? 0 : state == RowState.RUNNING || state == RowState.READY ? R.drawable.pc_dot_on : R.drawable.pc_dot_off;
    }

    private Actions actions;
    private TileBackdrops tiles;
    private AbsListView list;
    /** The PC the ring was on when the rows began to change, or null. */
    private PcView.ComputerObject held;
    /** The rows changed since the grid last heard of them. */
    private boolean rowsMoved;
    /** A card that is never shown, to measure what each PC's words need, and what each row came to. */
    private View measured;
    private final SparseIntArray rowHeights = new SparseIntArray();
    private int measuredWidth, measuredColumns;

    /** The PC sheet's status dot: the theme's ok colour for a PC that is up, the neutral dots otherwise. */
    public static int phoneDot(RowState state) {
        int dot = dot(state);
        return dot == R.drawable.tv_dot_live ? R.drawable.status_dot_ok : dot;
    }

    /** Green for a PC that is up, a filled neutral dot for one waiting on something, an outlined one for a PC that is offline. */
    public static int dot(RowState state) {
        switch (state) {
            case RUNNING:
            case READY:
                return R.drawable.tv_dot_live;
            case OFFLINE:
                return R.drawable.tv_dot_idle;
            default:
                return R.drawable.tv_dot_suspended;
        }
    }

    /** Opens the options of the PC on this card, as a long press does. */
    private static boolean openOptions(View card) {
        AdapterView<?> grid = grid(card);
        int position = grid == null ? AdapterView.INVALID_POSITION : grid.getPositionForView(card);
        AdapterView.OnItemLongClickListener listener = grid == null ? null : grid.getOnItemLongClickListener();
        return position != AdapterView.INVALID_POSITION && listener != null &&
                listener.onItemLongClick(grid, card, position, grid.getItemIdAtPosition(position));
    }

    private static AdapterView<?> grid(View card) {
        return card.getParent() instanceof AdapterView ? (AdapterView<?>) card.getParent() : null;
    }
}
