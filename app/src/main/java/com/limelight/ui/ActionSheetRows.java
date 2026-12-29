package com.limelight.ui;

import android.content.Context;
import android.view.Gravity;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * The header, rows and small controls of {@link ActionSheet} and the Control Center's pages: rows stand straight on the sheet,
 * without boxes or lines, and focus is the app's one ring around the whole row.
 */
final class ActionSheetRows {
    private ActionSheetRows() { }

    static final class HeaderViews {
        final LinearLayout header;
        final TextView heading;
        final TextView subtitle;
        final ImageButton back;

        HeaderViews(LinearLayout header, TextView heading, TextView subtitle, ImageButton back) {
            this.header = header;
            this.heading = heading;
            this.subtitle = subtitle;
            this.back = back;
        }
    }

    static HeaderViews buildHeader(Context context, CharSequence title, boolean panel, int spacing, int edge,
                                   Runnable onBack, Runnable onDismiss) {
        LinearLayout header = new LinearLayout(context);
        header.setClipChildren(false);
        header.setClipToPadding(false);
        header.setGravity(Gravity.CENTER_VERTICAL);
        header.setPadding(edge, panel ? edge : spacing, panel ? edge : spacing * 3 / 2, spacing);
        TextView heading = new TextView(context);
        // A panel's title is the game's name over a compact grid: a size down from a sheet's, on one line.
        heading.setTextAppearance(context, panel ? R.style.TextAppearance_Nightjar_StreamMenuTitle : R.style.TextAppearance_Nightjar_ScreenTitle);
        heading.setText(title);
        heading.setMaxLines(panel ? 1 : 2);
        heading.setEllipsize(android.text.TextUtils.TruncateAt.END);
        heading.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        heading.setPadding(0, panel ? 0 : spacing, spacing, panel ? 0 : spacing);
        ViewCompat.setAccessibilityHeading(heading, true);
        TextView subtitle = new TextView(context);
        subtitle.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        subtitle.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        subtitle.setSingleLine(true);
        subtitle.setEllipsize(android.text.TextUtils.TruncateAt.END);
        subtitle.setPadding(0, panel ? spacing / 4 : 0, spacing, panel ? 0 : spacing);
        subtitle.setVisibility(android.view.View.GONE);
        // Shown on a page: touch gets the same way back to the first page as Back, Escape and B.
        ImageButton back = new androidx.appcompat.widget.AppCompatImageButton(context, null, 0);
        back.setId(R.id.action_sheet_back);
        back.setImageResource(R.drawable.ic_arrow_back);
        back.setImageTintList(android.content.res.ColorStateList.valueOf(
                MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0)));
        back.setPadding(spacing * 3 / 2, spacing * 3 / 2, spacing * 3 / 2, spacing * 3 / 2);
        back.setBackgroundResource(R.drawable.button_quiet);
        back.setContentDescription(context.getString(R.string.sheet_back));
        back.setOnClickListener(view -> onBack.run());
        back.setVisibility(android.view.View.GONE);
        LinearLayout.LayoutParams backParams = new LinearLayout.LayoutParams(spacing * 6, spacing * 6);
        // Its box starts where the rows' do, and its ring ends short of the title.
        if (!panel) backParams.setMarginStart(-spacing);
        backParams.setMarginEnd(panel ? spacing : PageMetrics.ringReach(context) + spacing);
        header.addView(back, backParams);
        if (panel) {
            int disc = context.getResources().getDimensionPixelSize(R.dimen.stream_menu_close);
            back.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.CONTROL, disc));
            backParams.width = backParams.height = disc;
        }
        LinearLayout titles = new LinearLayout(context);
        titles.setOrientation(LinearLayout.VERTICAL);
        titles.addView(heading);
        titles.addView(subtitle);
        header.addView(titles, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        ImageButton close = new androidx.appcompat.widget.AppCompatImageButton(context, null, 0);
        close.setId(R.id.action_sheet_close);
        close.setImageResource(R.drawable.ic_close);
        close.setImageTintList(android.content.res.ColorStateList.valueOf(
                MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0)));
        close.setPadding(spacing * 3 / 2, spacing * 3 / 2, spacing * 3 / 2, spacing * 3 / 2);
        close.setBackgroundResource(R.drawable.button_quiet);
        close.setContentDescription(context.getString(R.string.sheet_close));
        close.setOnClickListener(view -> onDismiss.run());
        header.addView(close, new LinearLayout.LayoutParams(spacing * 6, spacing * 6));
        // A panel's way out is its round X, in the header on every page.
        if (panel) {
            close.setVisibility(android.view.View.GONE);
            int disc = context.getResources().getDimensionPixelSize(R.dimen.stream_menu_close);
            MaterialButton panelClose = new MaterialButton(context, null, androidx.appcompat.R.attr.borderlessButtonStyle);
            panelClose.setId(R.id.stream_menu_close);
            panelClose.setIconResource(R.drawable.ic_close);
            panelClose.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
            panelClose.setIconPadding(0);
            panelClose.setIconSize(spacing * 5 / 2);
            panelClose.setIconTint(android.content.res.ColorStateList.valueOf(
                    MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0)));
            panelClose.setInsetTop(0);
            panelClose.setInsetBottom(0);
            panelClose.setMinWidth(0);
            panelClose.setMinimumWidth(0);
            panelClose.setMinHeight(0);
            panelClose.setMinimumHeight(0);
            panelClose.setPadding(0, 0, 0, 0);
            panelClose.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.CONTROL, disc));
            panelClose.setContentDescription(context.getString(R.string.sheet_close));
            panelClose.setOnClickListener(view -> onDismiss.run());
            LinearLayout.LayoutParams closeParams = new LinearLayout.LayoutParams(disc, disc);
            closeParams.gravity = Gravity.TOP;
            header.addView(panelClose, closeParams);
            TouchTargets.apply(header, back, panelClose);
        }
        return new HeaderViews(header, heading, subtitle, back);
    }

    static void addGrabber(LinearLayout body, Context context, int spacing) {
        android.view.View grabber = new android.view.View(context);
        grabber.setBackgroundResource(R.drawable.glass_grabber);
        LinearLayout.LayoutParams grabberParams = new LinearLayout.LayoutParams(spacing * 9 / 2, spacing / 2);
        grabberParams.gravity = Gravity.CENTER_HORIZONTAL;
        grabberParams.topMargin = spacing;
        body.addView(grabber, 0, grabberParams);
    }

    static LinearLayout[] addColumns(LinearLayout content, Context context, int count) {
        LinearLayout columns = new LinearLayout(context);
        columns.setOrientation(LinearLayout.HORIZONTAL);
        LinearLayout[] parts = new LinearLayout[count];
        for (int i = 0; i < count; i++) {
            parts[i] = new LinearLayout(context);
            parts[i].setOrientation(LinearLayout.VERTICAL);
            columns.addView(parts[i], new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        }
        content.addView(columns, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return parts;
    }

    static MaterialButton addToggle(Context context, LinearLayout row, int icon, CharSequence label, boolean checked,
                                    int spacing, boolean compact, int minTileHeight, boolean television) {
        MaterialButton button = new MaterialButton(context, null, androidx.appcompat.R.attr.borderlessButtonStyle);
        // Before the background: a button with its own one no longer takes the flag.
        button.setCheckable(true);
        button.setChecked(checked);
        button.setText(label);
        button.setAllCaps(false);
        button.setTextAppearance(context, R.style.TextAppearance_Nightjar_Name);
        button.setSingleLine(false);
        button.setMaxLines(2);
        button.setIconResource(icon);
        button.setIconGravity(MaterialButton.ICON_GRAVITY_TOP);
        button.setIconSize(spacing * 11 / 4);
        button.setIconPadding(spacing / 2);
        button.setInsetTop(0);
        button.setInsetBottom(0);
        button.setMinHeight(minTileHeight);
        // The icon sits above the label, so the label can use nearly the whole width of its share.
        int side = compact ? spacing * 3 / 2 : spacing, top = compact ? spacing * 5 / 4 : spacing * 3 / 2;
        button.setPaddingRelative(side, top, side, top);
        int ink = MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0);
        button.setTextColor(ink);
        button.setIconTint(android.content.res.ColorStateList.valueOf(ink));
        button.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.CONTROL,
                context.getResources().getDimension(R.dimen.nj_radius_control)));
        button.setStateListAnimator(Motion.press(context));
        row.addView(button, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1));
        return button;
    }

    static MaterialButton addFooterAction(Context context, android.view.ViewGroup footer, int icon, CharSequence label,
                                          boolean destructive, String hotkey, int spacing, boolean capsShown, boolean television) {
        android.content.res.Resources res = context.getResources();
        TileGrid.Tile button = new TileGrid.Tile(context, androidx.appcompat.R.attr.borderlessButtonStyle);
        int ink = MaterialColors.getColor(StreamGlass.themed(context),
                destructive ? R.attr.nightjarDangerText : com.google.android.material.R.attr.colorOnSurface, 0);
        button.setText(label);
        button.setAllCaps(false);
        button.setTextAppearance(context, R.style.TextAppearance_Nightjar_Label);
        button.setTextColor(ink);
        button.setSingleLine(false);
        button.setMaxLines(2);
        button.setEllipsize(android.text.TextUtils.TruncateAt.END);
        button.setIconResource(icon);
        button.setIconTint(android.content.res.ColorStateList.valueOf(ink));
        button.setIconSize(res.getDimensionPixelSize(R.dimen.stream_menu_footer_icon));
        button.setIconPadding(spacing);
        button.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
        int height = res.getDimensionPixelSize(R.dimen.stream_menu_exit_height);
        button.setMinHeight(height);
        button.setMinimumHeight(height);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setInsetTop(0);
        button.setInsetBottom(0);
        // The cap sits at the end, so the end padding makes room for it.
        boolean cap = hotkey != null && capsShown;
        button.setPaddingRelative(spacing * 3 / 2, spacing / 2, cap ? spacing * 5 : spacing * 3 / 2, spacing / 2);
        button.setHotkey(hotkey);
        button.setHotkeyAtEnd(true);
        button.setCapShown(capsShown);
        if (cap) button.setContentDescription(label + ", " + hotkey);
        button.setBackground(new GlassControlDrawable(context,
                destructive ? GlassControlDrawable.Kind.DANGER : GlassControlDrawable.Kind.CONTROL, height));
        button.setStateListAnimator(Motion.press(context));
        footer.addView(button);
        return button;
    }

    static LinearLayout addRowGroup(LinearLayout content, Context context, int spacing) {
        LinearLayout group = new LinearLayout(context);
        group.setOrientation(LinearLayout.VERTICAL);
        group.setClipChildren(false);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        params.topMargin = spacing / 2;
        content.addView(group, params);
        return group;
    }

    /** A switch in a row group, as Settings has one: its name at the start, the switch at the end, the whole row one target. */
    static com.google.android.material.materialswitch.MaterialSwitch addSwitchRow(Context context, LinearLayout group,
                                                                                 CharSequence label, boolean checked) {
        android.content.res.Resources res = context.getResources();
        com.google.android.material.materialswitch.MaterialSwitch row =
                new com.google.android.material.materialswitch.MaterialSwitch(context);
        row.setText(label);
        row.setTextAppearance(R.style.TextAppearance_Nightjar_RowName);
        row.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        row.setMaxLines(2);
        row.setEllipsize(android.text.TextUtils.TruncateAt.END);
        row.setMinimumHeight(res.getDimensionPixelSize(R.dimen.stream_menu_row_height));
        int inset = spacing(context);
        row.setPaddingRelative(inset, 0, inset, 0);
        row.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.SWITCH, res.getDimension(R.dimen.nj_radius_control)));
        row.setChecked(checked);
        group.addView(row, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return row;
    }

    /** The one ruby action of a sheet, as the Control Center has Return to stream. */
    static MaterialButton addPrimary(Context context, LinearLayout content, CharSequence label, int spacing) {
        MaterialButton button = (MaterialButton) android.view.LayoutInflater.from(context)
                .inflate(R.layout.control_center_primary, content, false);
        button.setText(label);
        LinearLayout.LayoutParams params = (LinearLayout.LayoutParams) button.getLayoutParams();
        params.setMargins(spacing, spacing * 2, spacing, 0);
        content.addView(button, params);
        return button;
    }

    static TextView addSliderRow(Context context, LinearLayout group, CharSequence label, CharSequence value,
                                 StepSlider slider, int spacing) {
        android.content.res.Resources res = context.getResources();
        boolean tv = ControlCenterCards.television(context);
        LinearLayout row = new LinearLayout(context);
        row.setOrientation(LinearLayout.VERTICAL);
        row.setAddStatesFromChildren(true);
        row.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.ROW, res.getDimension(R.dimen.nj_radius_control)));
        row.setPadding(spacing, tv ? spacing : spacing * 3 / 2, spacing, tv ? spacing / 4 : spacing / 2);
        // The slider below reaches into this padding (its negative margins); unclipped, its thumb stays whole at either end.
        row.setClipToPadding(false);
        LinearLayout line = new LinearLayout(context);
        line.setGravity(Gravity.CENTER_VERTICAL);
        TextView name = new TextView(context);
        name.setText(label);
        name.setTextAppearance(context, R.style.TextAppearance_Nightjar_RowName);
        name.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        name.setMaxLines(2);
        name.setEllipsize(android.text.TextUtils.TruncateAt.END);
        TextView shown = new TextView(context);
        shown.setText(value);
        shown.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        shown.setFontFeatureSettings("tnum");
        shown.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        shown.setGravity(Gravity.END);
        shown.setSingleLine(true);
        // Label flexes and wraps up to 2 lines so the live numeric value never crushes under German or 2.0x text.
        line.addView(name, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        LinearLayout.LayoutParams shownParams = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        shownParams.setMarginStart(spacing);
        line.addView(shown, shownParams);
        row.addView(line);
        addSliderTrack(context, row, label, slider);
        group.addView(row, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        return shown;
    }

    static void addSliderTrack(Context context, LinearLayout row, CharSequence label, StepSlider slider) {
        boolean tv = ControlCenterCards.television(context);
        slider.setRingOnRow();
        slider.setContentDescription(label);
        // The track starts under the name: the slider keeps a margin for its thumb that the row need not pay twice.
        int sliderHeight = tv ? Math.round(context.getResources().getDisplayMetrics().density * 32) : LinearLayout.LayoutParams.WRAP_CONTENT;
        if (tv) {
            slider.setPadding(slider.getPaddingLeft(), 0, slider.getPaddingRight(), 0);
        }
        LinearLayout.LayoutParams sliderParams = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                sliderHeight);
        sliderParams.setMarginStart(-slider.getTrackSidePadding());
        sliderParams.setMarginEnd(-slider.getTrackSidePadding());
        row.addView(slider, sliderParams);
    }

    static MaterialButton wrapPageAction(android.view.ViewGroup content, Context context, MaterialButton button, int spacing) {
        content.removeView(button);
        android.widget.FrameLayout frame = new android.widget.FrameLayout(context);
        // The focus ring stands outside the row, and a controller works on every device.
        frame.setClipChildren(false);
        frame.addView(button, new android.widget.FrameLayout.LayoutParams(
                android.widget.FrameLayout.LayoutParams.MATCH_PARENT, android.widget.FrameLayout.LayoutParams.WRAP_CONTENT));
        android.widget.ImageView chevron = new android.widget.ImageView(context);
        chevron.setImageResource(R.drawable.settings_chevron);
        chevron.setImportantForAccessibility(android.view.View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        android.widget.FrameLayout.LayoutParams chevronParams = new android.widget.FrameLayout.LayoutParams(
                spacing * 3, spacing * 3, Gravity.END | Gravity.CENTER_VERTICAL);
        chevronParams.setMarginEnd(spacing);
        frame.addView(chevron, chevronParams);
        button.setPaddingRelative(button.getPaddingStart(), button.getPaddingTop(), spacing * 5, button.getPaddingBottom());
        content.addView(frame, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return button;
    }

    static int spacing(Context context) {
        return Math.round(8 * context.getResources().getDisplayMetrics().density);
    }

    static boolean isTelevision(Context context) {
        return (context.getResources().getConfiguration().uiMode & android.content.res.Configuration.UI_MODE_TYPE_MASK)
                == android.content.res.Configuration.UI_MODE_TYPE_TELEVISION;
    }

    static TextView addSection(Context context, android.view.ViewGroup parent, int title, int spacing, boolean compact) {
        TextView heading = sectionHeading(context, context.getText(title), spacing, compact);
        parent.addView(heading);
        return heading;
    }

    static MaterialButton addAction(Context context, android.view.ViewGroup parent, int icon, CharSequence label,
                                    int spacing, boolean television) {
        return addAction(context, parent, icon, label, com.google.android.material.R.attr.colorOnSurface,
                com.google.android.material.R.attr.colorOnSurface, spacing, television);
    }

    static void setActionText(Context context, MaterialButton action, CharSequence label, CharSequence note) {
        action.setText(withNote(context, label, note));
    }

    static TextView sectionHeading(Context context, CharSequence title, int spacing, boolean compact) {
        TextView heading = new TextView(context);
        heading.setText(title);
        heading.setTextAppearance(context, R.style.TextAppearance_Nightjar_Name);
        heading.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        heading.setPadding(spacing, compact ? spacing / 2 : spacing * 2, spacing, compact ? spacing / 2 : spacing);
        ViewCompat.setAccessibilityHeading(heading, true);
        return heading;
    }

    static LinearLayout addGroup(LinearLayout content, Context context, boolean television) {
        LinearLayout group = new LinearLayout(context);
        group.setOrientation(LinearLayout.VERTICAL);
        group.setClipChildren(false);
        content.addView(group, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return group;
    }

    static TextView addNote(Context context, android.view.ViewGroup parent, CharSequence text, boolean error, int spacing) {
        TextView note = new TextView(context);
        note.setText(text);
        note.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        note.setTextColor(MaterialColors.getColor(context, error ?
                androidx.appcompat.R.attr.colorError : com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        note.setPadding(spacing, 0, spacing, spacing);
        parent.addView(note, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return note;
    }

    static LinearLayout addInfo(Context context, android.view.ViewGroup parent, CharSequence label, CharSequence value, int spacing) {
        LinearLayout row = new LinearLayout(context);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(spacing, spacing / 2, spacing, spacing / 2);
        TextView name = new TextView(context);
        name.setText(label);
        name.setTextAppearance(context, R.style.TextAppearance_Nightjar_Supporting);
        name.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurfaceVariant, 0));
        TextView text = new TextView(context);
        text.setText(value);
        text.setTextAppearance(context, R.style.TextAppearance_Nightjar_Name);
        text.setFontFeatureSettings("tnum");
        text.setTextColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, 0));
        text.setGravity(Gravity.END);
        row.addView(name, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        LinearLayout.LayoutParams valueParams = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        valueParams.setMarginStart(spacing * 2);
        row.addView(text, valueParams);
        row.setContentDescription(label + ": " + value);
        parent.addView(row, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        return row;
    }

    static void styleRow(Context context, boolean television, MaterialButton button) {
        button.setBackground(new GlassControlDrawable(context, GlassControlDrawable.Kind.ROW,
                context.getResources().getDimension(R.dimen.nj_radius_control)));
        button.setStateListAnimator(Motion.press(context));
    }

    static CharSequence withNote(Context context, CharSequence label, CharSequence note) {
        android.text.SpannableStringBuilder text = new android.text.SpannableStringBuilder(label).append('\n');
        int start = text.length();
        text.append(note);
        text.setSpan(new android.text.style.TextAppearanceSpan(context, R.style.TextAppearance_Nightjar_Supporting),
                start, text.length(), 0);
        text.setSpan(new android.text.style.ForegroundColorSpan(MaterialColors.getColor(context,
                com.google.android.material.R.attr.colorOnSurfaceVariant, 0)), start, text.length(), 0);
        return text;
    }

    static MaterialButton addAction(Context context, android.view.ViewGroup parent, int icon, CharSequence label,
                                    int textColor, int iconColor, int spacing, boolean television) {
        MaterialButton button = new ChoiceButton(context, null, androidx.appcompat.R.attr.borderlessButtonStyle);
        button.setText(label);
        button.setTextAppearance(context, R.style.TextAppearance_Nightjar_RowName);
        button.setTextColor(MaterialColors.getColor(context, textColor, 0));
        button.setAllCaps(false);
        button.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        button.setMinHeight(context.getResources().getDimensionPixelSize(
                television ? R.dimen.nj_size_row_height_tv : R.dimen.nj_size_row_height));
        button.setInsetTop(0);
        button.setInsetBottom(0);
        // Let translated labels and accessibility font sizes grow instead of truncating actions.
        button.setSingleLine(false);
        button.setPaddingRelative(spacing, spacing, spacing, spacing);
        button.setIconResource(icon);
        button.setIconTint(android.content.res.ColorStateList.valueOf(MaterialColors.getColor(context, iconColor, 0)));
        button.setIconPadding(spacing * 2);
        button.setIconSize(spacing * 11 / 4);
        parent.addView(button, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT));
        styleRow(context, television, button);
        return button;
    }

    static void addDivider(LinearLayout content, Context context, int spacing) {
        com.google.android.material.divider.MaterialDivider divider =
                new com.google.android.material.divider.MaterialDivider(context);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT);
        params.setMargins(spacing, spacing, spacing, spacing);
        content.addView(divider, params);
    }
}
