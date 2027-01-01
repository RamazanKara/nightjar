package com.limelight.ui;

import android.content.Context;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.activity.OnBackPressedCallback;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;
import androidx.core.widget.NestedScrollView;

import com.google.android.material.bottomsheet.BottomSheetBehavior;
import com.google.android.material.bottomsheet.BottomSheetDialog;
import com.google.android.material.button.MaterialButton;
import com.limelight.R;

/**
 * The bottom sheet and floating panel shared by the home screens and the in-stream menu, handling TV D-pad focus,
 * anchored placement, and controller/keyboard dismissal.
 */
public final class ActionSheet extends BottomSheetDialog {
    private final LinearLayout body;
    private final LinearLayout content;
    private final TextView heading;
    private final TextView subtitle;
    private final ImageButton back;
    private final NestedScrollView scroll;
    private final int spacing;
    // Where a panel's title and rows start, from its edge.
    private final int edge;
    private final boolean television;
    // A panel hanging under a control, as Home's PC sheet hangs under its capsule, instead of a sheet across the bottom. It
    // starts below the top row: its toggles and headings are a size tighter, so Home's View sheet fits a 1080p TV whole
    // instead of cutting its last part off at the panel's foot.
    private final boolean panel;
    // The page blurred behind a sheet, or behind a panel that stands on a page; never over a stream.
    private PageBlur pageBlur;
    private boolean pageBlurAsked;
    private PanelFrame frame;
    private android.view.View firstAction;
    private Runnable backHandler;
    private Runnable onClosed;
    // Enabled only while a page is shown, so Back returns to the page before instead of closing.
    private final OnBackPressedCallback pageBack = new OnBackPressedCallback(false) {
        @Override public void handleOnBackPressed() {
            InterfaceSounds.back(getContext(), ActionSheet.this::back);
        }
    };

    /** Back is moving the sheet out and had its sound; only once it is out does it end in {@link #cancel}. */
    private boolean leaving;

    private final DpadEchoFilter dpadEchoes = new DpadEchoFilter();

    @Override
    public boolean dispatchKeyEvent(android.view.KeyEvent event) {
        // The screen behind learns what chose here: a pad's Disconnect in the stream menu leaves a PC list a pad can act on.
        if (event.getAction() == android.view.KeyEvent.ACTION_DOWN) rememberInput(InputSource.of(event));
        return dpadEchoes.drop(event) || InterfaceSounds.key(getWindow(), event, super::dispatchKeyEvent);
    }

    @Override
    public boolean dispatchTouchEvent(android.view.MotionEvent event) {
        if (event.getActionMasked() == android.view.MotionEvent.ACTION_DOWN) rememberInput(InputSource.of(event));
        InterfaceSounds.touch(getWindow(), event);
        return super.dispatchTouchEvent(event);
    }

    private static void rememberInput(InputSource source) {
        if (source != null) InputSource.remember(source);
    }

    private boolean focusPlaced;

    /** Releases that arrive while another window has focus never reach this one. */
    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        if (!hasFocus) dpadEchoes.reset();
        super.onWindowFocusChanged(hasFocus);
        // A remote's first press must move the ring, not reveal it. A new window starts in touch mode even when a key opened
        // it, so ask the window behind: that is where the key landed.
        if (hasFocus && !focusPlaced) {
            focusPlaced = true;
            android.app.Activity owner = getOwnerActivity();
            boolean byKeys = owner != null && !owner.getWindow().getDecorView().isInTouchMode();
            if (byKeys && content.findFocus() == null && firstAction != null) firstAction.requestFocusFromTouch();
        }
    }

    public ActionSheet(Context context, CharSequence title) {
        this(context, title, false);
    }

    /**
     * A panel hanging under {@code anchor}, its end on the anchor's end, over a dimmed page: a TV's sheet opened from the top
     * row, as the PC sheet hangs under Home's capsule. A remote has no bottom edge to reach for.
     */
    public static ActionSheet under(Context context, CharSequence title, android.view.View anchor) {
        ActionSheet sheet = new ActionSheet(context, title, true);
        sheet.frame.setAnchor(anchor);
        return sheet;
    }

    /** A short menu in the middle of the page, like a game’s other actions. */
    public static ActionSheet centered(Context context, CharSequence title) {
        ActionSheet sheet = new ActionSheet(context, title, true);
        sheet.frame.centered = true;
        return sheet;
    }

    private ActionSheet(Context context, CharSequence title, boolean panel) {
        super(context);
        this.panel = panel;
        if (context instanceof android.app.Activity) setOwnerActivity((android.app.Activity) context);
        context = getContext();
        television = (context.getResources().getConfiguration().uiMode &
                android.content.res.Configuration.UI_MODE_TYPE_MASK) == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION;
        if (!Motion.canAnimate(context)) getWindow().setWindowAnimations(0);
        else if (!StreamGlass.overStream(context)) getWindow().setWindowAnimations(R.style.TvSheetAnimation);
        else if (television || panel) getWindow().setWindowAnimations(R.style.NightjarStreamSheetAnimation);
        spacing = Math.round(8 * context.getResources().getDisplayMetrics().density);
        // A panel lines its title and rows up on one edge, as desktop Nightjar's menu does.
        edge = panel ? context.getResources().getDimensionPixelSize(R.dimen.stream_menu_edge) : spacing * 3;
        body = new LinearLayout(context);
        body.setOrientation(LinearLayout.VERTICAL);
        ViewCompat.setAccessibilityPaneTitle(body, title);
        content = new LinearLayout(context);
        content.setOrientation(LinearLayout.VERTICAL);
        // The scroll cuts what is over its rows: it starts higher by the first row's ring, over the air under the header.
        int ring = PageMetrics.ringReach(context);
        content.setPadding(edge - spacing, ring, edge - spacing, panel ? spacing / 2 : spacing * 2);
        content.setClipToPadding(false);
        content.setClipChildren(false);
        ActionSheetRows.HeaderViews header = ActionSheetRows.buildHeader(context, title, panel, spacing, edge,
                () -> { if (backHandler != null) backHandler.run(); }, this::dismiss);
        heading = header.heading;
        subtitle = header.subtitle;
        back = header.back;
        body.addView(header.header);
        scroll = new StillScroll(context);
        scroll.setClipToPadding(false);
        // A panel's rows fade at its foot instead of ending on a cut edge.
        if (panel) {
            scroll.setVerticalFadingEdgeEnabled(true);
            scroll.setFadingEdgeLength(spacing * 3);
        }
        scroll.addView(content);
        LinearLayout.LayoutParams rows = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT, 1);
        rows.topMargin = -ring;
        body.addView(scroll, rows);
        if (panel) {
            body.setBackground(GlassPanelDrawable.menu(context, false));
            body.setClipToOutline(true);
            body.setElevation(spacing);
            frame = new PanelFrame(context, body, context.getResources().getDimensionPixelSize(R.dimen.stream_menu_margin));
            frame.setOnOutsideTap(this::cancel);
            setContentView(frame);
        } else {
            // A sheet along the bottom says so; a TV's fades in and has no edge to drag it from.
            if (!television) ActionSheetRows.addGrabber(body, context, spacing);
            setContentView(body);
        }
        setOnKeyListener((dialog, key, event) -> handleDialogKey(key, event));
        getOnBackPressedDispatcher().addCallback(pageBack);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            BackSounds.around(findViewById(com.google.android.material.R.id.container), own -> {
                leaving = true;
                InterfaceSounds.back(getContext(), own);
            });
        }
    }

    private boolean handleDialogKey(int key, android.view.KeyEvent event) {
        if (key != android.view.KeyEvent.KEYCODE_ESCAPE && key != android.view.KeyEvent.KEYCODE_BUTTON_B) {
            // A Y the sheet has no tile for would come back as Space and press the focused action (Nightjar #81).
            return UiNavigation.swallowsPadY(key, getCurrentFocus());
        }
        if (!event.hasNoModifiers()) return false;
        if (event.getAction() == android.view.KeyEvent.ACTION_UP && !event.isCanceled()) {
            if (pageBack.isEnabled()) pageBack.handleOnBackPressed();
            else dismiss();
        }
        return true;
    }

    /**
     * While set, Back, Escape and controller B run {@code handler} instead of closing the sheet, so a
     * page shown in the sheet returns to the one before it. Clear it on the first page.
     */
    public void setBackHandler(Runnable handler) {
        backHandler = handler;
        pageBack.setEnabled(handler != null);
        back.setVisibility(handler != null ? android.view.View.VISIBLE : android.view.View.GONE);
    }

    /** Returns from a page of the sheet to the one before it, as Back does. */
    public void back() {
        if (pageBack.isEnabled() && backHandler != null) backHandler.run();
    }

    @Override
    public void show() {
        // A stream that is finishing refuses a new window.
        android.app.Activity owner = getOwnerActivity();
        if (owner != null && (owner.isFinishing() || owner.isDestroyed())) {
            return;
        }
        StreamWindow.stand(getWindow(), owner);
        leaving = false;
        super.show();
        InterfaceSounds.opened(getContext());
    }

    /** Back, a tap beside the sheet and a swipe down all end here. */
    @Override
    public void cancel() {
        if (isShowing() && !leaving) InterfaceSounds.closed(getContext());
        super.cancel();
    }

    private void blurPage() {
        if (pageBlurAsked) {
            // Shown again: battery saver or the system's switch may have changed since.
            if (pageBlur != null) pageBlur.refresh();
            return;
        }
        pageBlurAsked = true;
        pageBlur = PageBlur.behind(this);
    }

    /** The blur of the page behind this sheet, where one may ever stand; null over a stream. */
    PageBlur pageBlur() {
        return pageBlur;
    }

    /** The sheet's title, for a page shown in place of the first one. */
    public void setHeading(CharSequence title) {
        heading.setText(title);
        ViewCompat.setAccessibilityPaneTitle(body, title);
    }

    /** A quieter line under the title, such as the stream's mode; null or empty for none. */
    public void setSubtitle(CharSequence text) {
        boolean shown = text != null && text.length() > 0;
        subtitle.setText(text);
        subtitle.setVisibility(shown ? android.view.View.VISIBLE : android.view.View.GONE);
        if (!panel) heading.setPadding(0, spacing, spacing, shown ? 0 : spacing);
    }

    /** What stays under the rows when they scroll, such as a question's two answers. They are its ways out, so the X goes. */
    void setFoot(android.view.View foot) {
        body.findViewById(R.id.action_sheet_close).setVisibility(android.view.View.GONE);
        body.addView(foot, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
    }

    CharSequence heading() {
        return heading.getText();
    }

    /** The line under the title; gone while there is none. */
    public TextView subtitle() {
        return subtitle;
    }

    /** True for a panel hanging {@link #under} a control. */
    public boolean isPanel() {
        return panel;
    }

    /** Removes every row so another page can be shown in the same sheet, scrolled back to its top. */
    public void clearActions() {
        content.removeAllViews();
        firstAction = null;
        scroll.scrollTo(0, 0);
        if (isShowing() && (television || !StreamGlass.overStream(getContext()))) Motion.arrive(content);
    }

    /**
     * Opened by a controller after a touch: the window leaves touch mode and the first action shows focus at once, as
     * after a D-pad press, instead of the first press only revealing it.
     */
    public void focusFirstActionFromController() {
        content.post(() -> {
            if (firstAction != null && isShowing()) firstAction.requestFocusFromTouch();
        });
    }

    /** Moves D-pad and keyboard focus to the first row, as when the sheet opens. */
    public void focusFirstAction() {
        if (!content.isInTouchMode() && firstAction != null) firstAction.requestFocus();
    }

    /** Makes another row the one D-pad focus starts on, such as one that doesn't end the stream. */
    public void setFirstAction(android.view.View view) {
        if (view == firstAction) return;
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
            if (firstAction != null) firstAction.setFocusedByDefault(false);
            if (view != null) view.setFocusedByDefault(true);
        }
        firstAction = view;
    }

    /** A row of equal toggle buttons above the actions, for settings changed without leaving the sheet. */
    public LinearLayout addToggleRow() {
        return addToggleRow(null);
    }

    /** {@link #addToggleRow()} in {@code group}, a column of {@link #addColumns}, or the sheet's own content for null. */
    public LinearLayout addToggleRow(android.view.ViewGroup group) {
        LinearLayout row = new ToggleRow(getContext(), spacing, compactTile());
        row.setPadding(spacing, spacing, spacing, spacing);
        row.setClipToPadding(false);
        row.setClipChildren(false);
        (group == null ? content : group).addView(row, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return row;
    }

    /**
     * {@code count} columns side by side, each an equal share of the sheet's width, for a page whose parts go across
     * instead of down: a TV's View sheet, whose panel hanging under its button has no room below.
     */
    public LinearLayout[] addColumns(int count) {
        if (frame != null) frame.setColumns(count);
        return ActionSheetRows.addColumns(content, getContext(), count);
    }

    /** A toggle in {@code row}, filled while on. A click flips {@code isChecked()} before its listener runs. */
    public MaterialButton addToggle(LinearLayout row, int icon, CharSequence label, boolean checked) {
        MaterialButton button = ActionSheetRows.addToggle(getContext(), row, icon, label, checked,
                spacing, panel, compactTile(), television);
        claimFirstAction(button);
        return button;
    }

    /** A toggle tile's least height: a size down in a panel under an anchor. */
    private int compactTile() {
        return panel ? spacing * 8 : spacing * 9;
    }

    /** Rows standing together, straight on the sheet. */
    LinearLayout addRowGroup(LinearLayout parent) {
        return ActionSheetRows.addRowGroup(parent, getContext(), spacing);
    }

    public LinearLayout addRowGroup() {
        return addRowGroup(content);
    }

    /** A row in {@link #addRowGroup()} that leads on: its name, a value at its end, a chevron. */
    public MenuRow addStatusRow(LinearLayout group, CharSequence label, CharSequence value) {
        MenuRow row = new MenuRow(getContext(), label, value);
        group.addView(row, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return row;
    }

    /** A link after a list of choices, with its chevron in the same column as the check. */
    public MenuRow addPageRow(CharSequence label) {
        MenuRow row = addStatusRow(content, label, null);
        claimFirstAction(row);
        return row;
    }

    /** One of several to choose from: a check stands on the chosen one. */
    public MenuRow addChoice(CharSequence label, CharSequence value, boolean chosen) {
        MenuRow row = addStatusRow(content, label, value);
        row.setChoice(chosen);
        claimFirstAction(row);
        return row;
    }

    /** The sheet's one ruby action, across its foot: what the choices over it are for. */
    public MaterialButton addPrimary(CharSequence label) {
        MaterialButton button = ActionSheetRows.addPrimary(getContext(), content, label, spacing);
        claimFirstAction(button);
        return button;
    }

    /** A switch in {@link #addRowGroup}, as Settings has one. A click flips {@code isChecked()} before its listener runs. */
    public com.google.android.material.materialswitch.MaterialSwitch addSwitchRow(LinearLayout group, CharSequence label,
                                                                                 boolean checked) {
        return ActionSheetRows.addSwitchRow(getContext(), group, label, checked);
    }

    /**
     * A slider in {@link #addRowGroup}, its name and value over it. The whole row takes the ring while the slider has the focus;
     * D-pad left and right move it. Answers the line showing the value.
     */
    public TextView addSliderRow(LinearLayout group, CharSequence label, CharSequence value, StepSlider slider) {
        return ActionSheetRows.addSliderRow(getContext(), group, label, value, slider, spacing);
    }

    /** An action that opens another page of this sheet, marked with a chevron at its end. */
    public MaterialButton addPageAction(int icon, CharSequence label) {
        return ActionSheetRows.wrapPageAction(content, getContext(), addAction(icon, label), spacing);
    }

    /** Give a page of full-width actions and its header 1.5 times the touch target on a TV. */
    public void sizeActionsForTelevision() {
        if (!television) return;
        int target = getContext().getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min) * 3 / 2;
        for (int id : new int[]{R.id.action_sheet_back, R.id.action_sheet_close}) {
            android.view.View button = body.findViewById(id);
            button.getLayoutParams().width = target;
            button.getLayoutParams().height = target;
            int inset = (target - spacing * 4) / 2;
            button.setPadding(inset, inset, inset, inset);
        }
        sizeActionRows(content, target);
    }

    private static void sizeActionRows(android.view.ViewGroup group, int target) {
        for (int i = 0; i < group.getChildCount(); i++) {
            android.view.View row = group.getChildAt(i);
            if (row instanceof MaterialButton) {
                MaterialButton action = (MaterialButton) row;
                action.setMinHeight(Math.max(target, action.getMinHeight()));
            } else if (row instanceof android.view.ViewGroup) {
                // Includes the chevron wrapper of a page action.
                sizeActionRows((android.view.ViewGroup) row, target);
            }
        }
    }

    /**
     * Opens a page of actions in place. Keep the parent title for context and put the original rows back
     * on Back, including their listeners, scroll position and the keyboard or controller's place.
     */
    public void showActionPage(android.view.View opener, CharSequence title, Runnable fill) {
        if (!isShowing() || !opener.isShown()) return;
        CharSequence parentTitle = heading.getText();
        CharSequence parentSubtitle = subtitle.getText();
        Runnable parentBack = backHandler;
        android.view.View parentFirst = firstAction;
        int position = scroll.getScrollY();
        android.view.View[] rows = new android.view.View[content.getChildCount()];
        for (int i = 0; i < rows.length; i++) rows[i] = content.getChildAt(i);
        content.removeAllViews();
        setFirstAction(null);
        scroll.scrollTo(0, 0);
        setHeading(title);
        setSubtitle(parentTitle);
        setBackHandler(() -> {
            content.removeAllViews();
            setBackHandler(parentBack);
            setHeading(parentTitle);
            setSubtitle(parentSubtitle);
            for (android.view.View row : rows) content.addView(row);
            setFirstAction(parentFirst);
            if (!content.isInTouchMode()) opener.requestFocus();
            // Until the restored rows are measured, the shorter page would clamp the old position.
            androidx.core.view.OneShotPreDrawListener.add(content, () -> {
                if (opener.isAttachedToWindow() && isShowing()) scroll.scrollTo(0, position);
            });
        });
        fill.run();
        focusFirstAction();
    }

    private void claimFirstAction(MaterialButton button) {
        if (firstAction == null) {
            firstAction = button;
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) button.setFocusedByDefault(true);
        }
    }

    /** A heading; returned so a sheet can hide it with what it heads. */
    public TextView addSection(int title) {
        TextView heading = ActionSheetRows.sectionHeading(getContext(), getContext().getText(title), spacing, panel);
        content.addView(heading);
        return heading;
    }

    /** A heading from the host's words, such as a session's game. */
    public void addSection(CharSequence title) {
        content.addView(ActionSheetRows.sectionHeading(getContext(), title, spacing, panel));
    }

    public int spacing() {
        return spacing;
    }

    /**
     * A vertical box in the sheet that a page can fill and refill by itself, for rows that change while
     * the sheet is open. Its rows come from the {@code ViewGroup} variants below.
     */
    public LinearLayout addGroup() {
        return ActionSheetRows.addGroup(content, getContext(), television);
    }

    public TextView addSection(android.view.ViewGroup parent, int title) {
        TextView heading = ActionSheetRows.sectionHeading(getContext(), getContext().getText(title), spacing, panel);
        parent.addView(heading);
        return heading;
    }

    public MaterialButton addAction(android.view.ViewGroup parent, int icon, CharSequence label) {
        return addAction(parent, icon, label, com.google.android.material.R.attr.colorOnSurface,
                com.google.android.material.R.attr.colorOnSurfaceVariant);
    }

    /** Text under a row, or on its own: quiet, or in the error colour. */
    public TextView addNote(android.view.ViewGroup parent, CharSequence text, boolean error) {
        return ActionSheetRows.addNote(getContext(), parent, text, error, spacing);
    }

    public void addInfo(CharSequence label, CharSequence value) {
        addInfo(content, label, value);
    }

    /** A fact with its label at the start and its value at the end. */
    public void addInfo(android.view.ViewGroup parent, CharSequence label, CharSequence value) {
        ActionSheetRows.addInfo(getContext(), parent, label, value, spacing);
    }

    /** Same as {@link #addInfo}, returning the row container for in-place text updates. */
    LinearLayout addInfoRow(android.view.ViewGroup parent, CharSequence label, CharSequence value) {
        return ActionSheetRows.addInfo(getContext(), parent, label, value, spacing);
    }

    /**
     * The focus look of a full-width row, also for rows a page adds itself: the one glass ring on every form, with no zoom, so
     * its edges stay in line with the rows around it.
     */
    public void styleRow(MaterialButton button) {
        ActionSheetRows.styleRow(getContext(), television, button);
    }

    public MaterialButton addAction(int icon, CharSequence label) {
        return addAction(icon, label, com.google.android.material.R.attr.colorOnSurface,
                com.google.android.material.R.attr.colorOnSurfaceVariant);
    }

    /** An action with a second, quieter line that says what will happen. */
    public MaterialButton addAction(int icon, CharSequence label, CharSequence note) {
        return addAction(icon, ActionSheetRows.withNote(getContext(), label, note));
    }

    /** Rewrites an action added with a note, for a row that changes a setting in place. */
    public void setActionText(MaterialButton action, CharSequence label, CharSequence note) {
        action.setText(ActionSheetRows.withNote(getContext(), label, note));
    }

    /** An action that removes something, in the error colour and kept last in the sheet. */
    public MaterialButton addDestructiveAction(int icon, CharSequence label) {
        return addAction(icon, label, androidx.appcompat.R.attr.colorError, androidx.appcompat.R.attr.colorError);
    }

    private MaterialButton addAction(int icon, CharSequence label, int textColor, int iconColor) {
        return addAction(content, icon, label, textColor, iconColor);
    }

    private MaterialButton addAction(android.view.ViewGroup parent, int icon, CharSequence label, int textColor, int iconColor) {
        MaterialButton button = ActionSheetRows.addAction(getContext(), parent, icon, label, textColor, iconColor, spacing, television);
        if (parent == content) claimFirstAction(button);
        return button;
    }

    public void addDivider() {
        ActionSheetRows.addDivider(content, getContext(), spacing);
    }

    /**
     * A dialog window that takes focus shows the system bars again unless it hides them too. Over an
     * immersive stream, hide them on the dialog as well so a menu does not bring the bars back.
     */
    public static void keepSystemBarsHidden(android.app.Dialog dialog, android.app.Activity owner) {
        android.view.Window window = dialog.getWindow();
        // Over a whole split screen the stream's own window says nothing of the bars yet; it never shows them.
        boolean overBoth = StreamWindow.dialogWindow(owner) != null;
        if (window == null || !overBoth
                && !hidesSystemBars(ViewCompat.getRootWindowInsets(owner.getWindow().getDecorView()))) return;
        WindowInsetsControllerCompat controller = WindowCompat.getInsetsController(window, window.getDecorView());
        controller.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        controller.hide(WindowInsetsCompat.Type.systemBars());
    }

    /** True only when both bars are hidden, as over an immersive stream. */
    static boolean hidesSystemBars(WindowInsetsCompat insets) {
        // systemBars() also covers the caption bar, which phones never show, so test the two bars separately.
        return insets != null && !insets.isVisible(WindowInsetsCompat.Type.statusBars())
                && !insets.isVisible(WindowInsetsCompat.Type.navigationBars());
    }

    /** Where a hinge or a crease leaves the shown sheet. */
    AdaptiveLayout layout() {
        return AdaptiveLayout.attachBottomSheet(getOwnerActivity(), body);
    }

    @Override
    protected void onStart() {
        super.onStart();
        blurPage();
        if (panel) {
            startPanel();
            return;
        }
        getBehavior().setState(BottomSheetBehavior.STATE_EXPANDED);
        getBehavior().setSkipCollapsed(true);
        // Material's sheet behavior owns system-bar insets. Consuming them on the dialog's
        // outer content view prevents its bottom padding and hides the last action under navigation.
        if (getOwnerActivity() != null) {
            AdaptiveLayout.attachBottomSheet(getOwnerActivity(), body);
            keepSystemBarsHidden(this, getOwnerActivity());
        }
        getBehavior().setMaxWidth(spacing * 75);
        android.view.View sheet = findViewById(com.google.android.material.R.id.design_bottom_sheet);
        if (sheet != null && television) {
            floatOnTelevision(sheet);
        } else if (sheet != null) {
            GlassPanelDrawable glass = GlassPanelDrawable.sheet(getContext());
            sheet.setBackground(glass);
            // Material installs its surface during the first layout, replacing any other.
            sheet.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
                if (view.getBackground() != glass) view.setBackground(glass);
            });
        }
        if (sheet != null && !television) FoldHalf.follow(this, half -> stand(sheet, half));
        if (getWindow() != null) getWindow().setDimAmount(GlassPanelDrawable.backdropDim(getContext()));
        if (!content.isInTouchMode() && firstAction != null) firstAction.requestFocus();
    }

    /** On a half-open screen the sheet rises in one half and ends below the fold. */
    private void stand(android.view.View sheet, android.graphics.Rect half) {
        android.view.View window = (android.view.View) sheet.getParent();
        android.util.DisplayMetrics screen = getContext().getResources().getDisplayMetrics();
        int width = window.getWidth() > 0 ? window.getWidth() : screen.widthPixels;
        android.view.ViewGroup.MarginLayoutParams at = (android.view.ViewGroup.MarginLayoutParams) sheet.getLayoutParams();
        at.leftMargin = half == null ? 0 : half.left;
        at.rightMargin = half == null ? 0 : Math.max(0, width - half.right);
        getBehavior().setMaxHeight(half == null || half.top == 0 ? -1 : half.height());
        sheet.setLayoutParams(at);
    }

    /** The gap a TV's sheet keeps from the screen's top and bottom edges. */
    int televisionGap() {
        return spacing * 4;
    }

    // A TV's sheet is a rounded panel lifted off the bottom edge, never taller than the screen less a gap above and below:
    // a long one (Home's Hold OK options) scrolls inside it and fades at its edge instead of running off the screen.
    private void floatOnTelevision(android.view.View sheet) {
        int gap = televisionGap();
        getBehavior().setDraggable(false);
        getBehavior().setMaxHeight(getContext().getResources().getDisplayMetrics().heightPixels - gap);
        sheet.setBackground(null);
        // Material installs its surface during the first layout, replacing the empty one.
        sheet.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (view.getBackground() != null) view.setBackground(null);
        });
        if (body.getLayoutParams() instanceof android.view.ViewGroup.MarginLayoutParams) {
            ((android.view.ViewGroup.MarginLayoutParams) body.getLayoutParams()).bottomMargin = gap;
        }
        body.setBackground(GlassPanelDrawable.dialog(getContext()));
        body.setClipToOutline(true);
        scroll.setVerticalFadingEdgeEnabled(true);
        scroll.setFadingEdgeLength(spacing * 3);
        sheet.requestLayout();
    }

    // The bottom sheet becomes a still, see-through layer over the whole window: the panel frame in it places the panel
    // and closes it on a tap beside it. Back, Escape and B close it as they close a sheet.
    private void startPanel() {
        if (getOwnerActivity() != null) keepSystemBarsHidden(this, getOwnerActivity());
        BottomSheetBehavior<?> behavior = getBehavior();
        behavior.setDraggable(false);
        behavior.setSkipCollapsed(true);
        behavior.setMaxWidth(Integer.MAX_VALUE);
        behavior.setState(BottomSheetBehavior.STATE_EXPANDED);
        if (getWindow() != null) getWindow().setDimAmount(GlassPanelDrawable.backdropDim(getContext()));
        android.view.View sheet = findViewById(com.google.android.material.R.id.design_bottom_sheet);
        FoldHalf.follow(this, frame::setHalf);
        if (sheet != null) {
            sheet.getLayoutParams().height = android.view.ViewGroup.LayoutParams.MATCH_PARENT;
            sheet.setBackground(null);
            // Material installs its surface during the first layout, replacing the empty one.
            sheet.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
                if (view.getBackground() != null) view.setBackground(null);
            });
            sheet.requestLayout();
        }
        if (!content.isInTouchMode() && firstAction != null) firstAction.requestFocus();
    }

    /** Runs whenever the rows move, for a page that loads what comes into sight. */
    public void setOnScrolled(Runnable moved) {
        scroll.setOnScrollChangeListener((NestedScrollView.OnScrollChangeListener) (view, x, y, oldX, oldY) -> moved.run());
    }

    /** How far {@code row} is from what shows of the sheet's rows, in heights of that: 0 while any of it shows. */
    public float away(android.view.View row) {
        int height = scroll.getHeight();
        // Rows of a page that another one stands in front of are taken out.
        if (height == 0 || !row.isAttachedToWindow()) return Float.MAX_VALUE;
        android.graphics.Rect place = new android.graphics.Rect(0, 0, row.getWidth(), row.getHeight());
        scroll.offsetDescendantRectToMyCoords(row, place);
        place.offset(0, -scroll.getScrollY());
        return Math.max(0, Math.max(place.top - height, -place.bottom)) / (float) height;
    }

    /** Runs when the sheet closes, however it closes; a page that polls the host stops there. */
    public void setOnClosed(Runnable onClosed) {
        this.onClosed = onClosed;
    }

    @Override
    protected void onStop() {
        super.onStop();
        if (onClosed != null) onClosed.run();
    }

    @Override
    public void onAttachedToWindow() {
        super.onAttachedToWindow();
        // The window hands focus to its first focusable, the close button, once the sheet is laid out.
        // D-pad users should start on the first action instead.
        content.post(() -> {
            if (!content.isInTouchMode() && firstAction != null && isShowing()) firstAction.requestFocus();
        });
    }

    static final class ToggleRow extends ActionSheetLayoutViews.ToggleRowBase {
        ToggleRow(Context context, int gap) {
            super(context, gap);
        }

        ToggleRow(Context context, int gap, int tileHeight) {
            super(context, gap, tileHeight);
        }
    }

    static final class PanelFrame extends ActionSheetLayoutViews.PanelFrameBase {
        PanelFrame(Context context, android.view.View panel, int margin) {
            super(context, panel, margin);
        }
    }

    static final class FooterBar extends ActionSheetLayoutViews.FooterBarBase {
        FooterBar(Context context, int gap) {
            super(context, gap);
        }
    }

    // Not final: a test records the sounds the scroll itself would play.
    static class StillScroll extends ActionSheetLayoutViews.StillScrollBase {
        StillScroll(Context context) {
            super(context);
        }
    }
}
