package com.limelight.preferences;

import android.app.Application;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.text.InputType;
import android.view.MotionEvent;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.core.view.ViewCompat;
import com.google.android.material.color.MaterialColors;
import com.limelight.files.FileShareIntents;
import com.limelight.ui.NightjarActivity;
import androidx.lifecycle.AndroidViewModel;
import androidx.lifecycle.MutableLiveData;
import androidx.lifecycle.ViewModelProvider;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.R;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.KeyboardShortcuts;
import com.limelight.binding.input.KeyboardShortcuts.Shortcut;
import com.limelight.binding.input.PadShortcuts;
import com.limelight.binding.input.WheelSlots;
import com.limelight.ui.RowGroup;
import com.limelight.ui.TopAppBar;
import com.limelight.ui.WrapRow;
import com.limelight.utils.UiHelper;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Edits chords without sending any input; imports are bounded and reviewed before replacement. */
public final class KeyboardShortcutsActivity extends NightjarActivity {
    private static final int IMPORT = 1;
    private static final int EXPORT = 2;
    private static final String STATE_DRAFT = "shortcutDraft";
    private LinearLayout content;
    private ShortcutWork work;
    private AlertDialog importDialog;
    private AlertDialog editDialog, comboDialog;
    private EditText editName, editChord;
    private MaterialButton editComboRow;
    private int editCombo = PadShortcuts.NONE;
    private String editId;
    /** The shortcut picked up with the keys to move with up and down, or null. */
    private String heldId;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        UiHelper.setLocale(this);
        android.widget.FrameLayout page = SubPage.inFrame(this, R.string.keyboard_shortcuts_title, this::finish);
        content = new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        TopAppBar.addScrollingBody(page, content);
        work = new ViewModelProvider(this).get(ShortcutWork.class);
        work.busy.observe(this, ignored -> refresh());
        work.message.observe(this, ignored -> refresh());
        work.imported.observe(this, entries -> {
            if (entries == null || importDialog != null) return;
            importDialog = new NavigationDialogBuilder(this).startOnCancel()
                    .setTitle(R.string.keyboard_shortcuts_import)
                    .setMessage(getString(R.string.keyboard_shortcuts_replace, entries.size()))
                    .setPositiveButton(R.string.keyboard_shortcuts_replace_button, (dialog, which) -> {
                        PadShortcuts.clear(this);
                        WheelSlots.retain(this, entries);
                        KeyboardShortcuts.save(this, entries);
                        work.imported.setValue(null);
                        refresh();
                    })
                    .setNegativeButton(android.R.string.cancel, (dialog, which) -> work.imported.setValue(null))
                    .setOnCancelListener(dialog -> work.imported.setValue(null))
                    .create();
            importDialog.setOnDismissListener(dialog -> importDialog = null);
            importDialog.show();
        });
        refresh();
        Bundle draft = state == null ? null : state.getBundle(STATE_DRAFT);
        if (draft != null) {
            Shortcut existing = null;
            String id = draft.getString("id");
            for (Shortcut entry : KeyboardShortcuts.load(this)) {
                if (entry.id.equals(id)) existing = entry;
            }
            if (id == null || existing != null) {
                edit(existing);
                editName.setText(draft.getString("name", ""));
                editChord.setText(draft.getString("chord", ""));
                // Last: the keys above took the combo away.
                showCombo(draft.getInt("combo", PadShortcuts.NONE));
            }
        }
        UiHelper.notifyNewRootView(this);
    }

    private void refresh() {
        content.removeAllViews();
        RowPage page = new RowPage(content);
        page.text(getText(R.string.keyboard_shortcuts_help));
        boolean busy = Boolean.TRUE.equals(work.busy.getValue());
        List<Shortcut> entries = KeyboardShortcuts.load(this);
        LinearLayout last = null;
        if (!entries.isEmpty()) {
            RowGroup rows = page.group(null);
            // The lines start at the names, behind the handles.
            rows.setSeparatorStart(getResources().getDimensionPixelSize(R.dimen.touch_target) + 2 * getResources().getDimensionPixelSize(R.dimen.space_s));
            for (int i = 0; i < entries.size(); i++) {
                last = shortcutRow(page, rows, entries.get(i), !busy, i, entries.size());
                rows.addView(last);
            }
        }
        WrapRow buttons = page.buttons();
        View add = page.button(buttons, R.string.keyboard_shortcuts_add, true, () -> edit(null));
        add.setEnabled(!busy && entries.size() < KeyboardShortcuts.MAX_SHORTCUTS);
        if (last != null) for (int i = 0; i < last.getChildCount(); i++) RowPage.downTo(last.getChildAt(i), add);
        page.button(buttons, R.string.keyboard_shortcuts_import, false, () -> chooseFile(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("application/json")
                .putExtra(Intent.EXTRA_MIME_TYPES, new String[] {"application/json", "text/plain", "application/octet-stream"}), IMPORT)).setEnabled(!busy);
        page.button(buttons, R.string.keyboard_shortcuts_export, false, () -> chooseFile(new Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("application/json")
                .putExtra(Intent.EXTRA_TITLE, "nightjar-keyboard-shortcuts.json"), EXPORT)).setEnabled(!busy);
        if (work.message.getValue() != null) {
            page.text(work.message.getValue()).setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        }
        com.limelight.ui.SubPageFocus.apply(this, findViewById(R.id.page_content));
    }

    /**
     * A shortcut's row: its handle, which drags the row, or with the keys picks it up on select, moves it with up and
     * down and puts it down on select or back, and the button that edits it.
     */
    @android.annotation.SuppressLint("ClickableViewAccessibility") // TalkBack has Move up and Move down instead of the drag.
    private LinearLayout shortcutRow(RowPage page, RowGroup rows, Shortcut entry, boolean enabled, int index, int count) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(android.view.Gravity.CENTER_VERTICAL);
        row.setClipChildren(false);
        MaterialButton handle = (MaterialButton) getLayoutInflater().inflate(R.layout.settings_button_quiet, row, false);
        handle.setIconResource(R.drawable.ic_drag_handle);
        handle.setIconPadding(0);
        handle.setContentDescription(getString(R.string.keyboard_shortcuts_reorder));
        handle.setTag(entry.id);
        handle.setEnabled(enabled);
        handle.setOnTouchListener(new RowDrag(row, entry.id));
        handle.setOnKeyListener((view, keyCode, event) -> {
            boolean held = entry.id.equals(heldId);
            if (isSelect(keyCode) || (held && (keyCode == android.view.KeyEvent.KEYCODE_BACK
                    || keyCode == android.view.KeyEvent.KEYCODE_BUTTON_B))) {
                if (event.getAction() == android.view.KeyEvent.ACTION_UP) {
                    heldId = held ? null : entry.id;
                    showHeld(row, !held);
                }
                return true;
            }
            // Not picked up, up and down move the focus as from any other control.
            if (!held || (keyCode != android.view.KeyEvent.KEYCODE_DPAD_UP && keyCode != android.view.KeyEvent.KEYCODE_DPAD_DOWN)) {
                return false;
            }
            // Picked up, they move the row; at either end it stays, and so does the focus.
            if (event.getAction() == android.view.KeyEvent.ACTION_DOWN) {
                moveBy(entry.id, keyCode == android.view.KeyEvent.KEYCODE_DPAD_UP ? -1 : 1);
            }
            return true;
        });
        handle.setOnFocusChangeListener((view, focused) -> {
            if (focused || !entry.id.equals(heldId)) return;
            // A move rebuilds the page and focuses the new handle; only a focus that went elsewhere puts the row down.
            content.post(() -> {
                View now = heldId == null ? null : content.findViewWithTag(heldId);
                if (now != null && !now.isFocused()) {
                    heldId = null;
                    showHeld((View) now.getParent(), false);
                }
            });
        });
        if (index > 0) {
            ViewCompat.addAccessibilityAction(handle, getString(R.string.keyboard_shortcuts_move_up),
                    (view, arguments) -> moveBy(entry.id, -1));
        }
        if (index + 1 < count) {
            ViewCompat.addAccessibilityAction(handle, getString(R.string.keyboard_shortcuts_move_down),
                    (view, arguments) -> moveBy(entry.id, 1));
        }
        if (entry.id.equals(heldId)) showHeld(row, true);
        handle.setIconGravity(MaterialButton.ICON_GRAVITY_TEXT_START);
        LinearLayout.LayoutParams grip = new LinearLayout.LayoutParams(getResources().getDimensionPixelSize(R.dimen.touch_target), LinearLayout.LayoutParams.WRAP_CONTENT);
        // The handle's focus ring has room on both sides.
        grip.setMarginStart(getResources().getDimensionPixelSize(R.dimen.space_s));
        grip.setMarginEnd(getResources().getDimensionPixelSize(R.dimen.space_s));
        handle.setPaddingRelative(0, handle.getPaddingTop(), 0, handle.getPaddingBottom());
        row.addView(handle, grip);
        View edit = page.action(row, entry.name, KeyboardShortcuts.format(entry.keys()), page.open(row), () -> edit(entry));
        edit.setPaddingRelative(0, edit.getPaddingTop(), edit.getPaddingEnd(), edit.getPaddingBottom());
        RowPage.enable(edit, enabled);
        edit.setLayoutParams(new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1));
        return row;
    }

    /**
     * Drags a row by its handle: the row follows the finger and swaps places with the neighbour it passes, and the new
     * order is saved when the finger lifts. The neighbours move and not the row, since a removed view loses the touch.
     */
    private final class RowDrag implements View.OnTouchListener {
        private final LinearLayout row;
        private final String id;
        private float lastY;
        /** Where the row is drawn, from the top of the rows; the layout lags behind the swaps. */
        private float top;

        RowDrag(LinearLayout row, String id) {
            this.row = row;
            this.id = id;
        }

        @Override public boolean onTouch(View handle, MotionEvent event) {
            LinearLayout rows = (LinearLayout) row.getParent();
            if (rows == null || !handle.isEnabled()) return false;
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    lastY = event.getRawY();
                    top = slotTop(rows, rows.indexOfChild(row)) + row.getTranslationY();
                    rows.requestDisallowInterceptTouchEvent(true);
                    showHeld(row, true);
                    return true;
                case MotionEvent.ACTION_MOVE:
                    top += event.getRawY() - lastY;
                    lastY = event.getRawY();
                    swapPassed(rows);
                    return true;
                case MotionEvent.ACTION_UP:
                    showHeld(row, false);
                    row.setTranslationY(0);
                    KeyboardShortcuts.move(KeyboardShortcutsActivity.this, id, rows.indexOfChild(row));
                    // The rebuild waits for the touch's dispatch to end: inside it the tree the page walks had a null child.
                    content.post(KeyboardShortcutsActivity.this::refresh);
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    content.post(KeyboardShortcutsActivity.this::refresh);
                    return true;
                default:
                    return false;
            }
        }

        /** Swaps the row past every neighbour whose middle it passed: a fast finger passes several in one move. */
        private void swapPassed(LinearLayout rows) {
            float center = top + row.getHeight() / 2f;
            for (int index = rows.indexOfChild(row), passed; (passed = passedIndex(index, center, rows)) != index; index = passed) {
                View neighbour = rows.getChildAt(passed);
                rows.removeViewAt(passed);
                rows.addView(neighbour, index);
            }
            // The row keeps its place on screen while the layout puts it in the new slot.
            row.setTranslationY(top - slotTop(rows, rows.indexOfChild(row)));
        }
    }

    /**
     * Where the child at {@code index} goes once the rows are laid out: views moved since the last layout still report
     * their old place, so this adds up the heights before it.
     */
    private static float slotTop(LinearLayout rows, int index) {
        float top = rows.getPaddingTop();
        for (int i = 0; i < index; i++) top += rows.getChildAt(i).getHeight();
        return top;
    }

    /** The neighbour of {@code index} whose middle a row centred at {@code center} has passed, or {@code index}. */
    private static int passedIndex(int index, float center, LinearLayout rows) {
        if (index + 1 < rows.getChildCount()) {
            View next = rows.getChildAt(index + 1);
            if (center > slotTop(rows, index + 1) + next.getHeight() / 2f) return index + 1;
        }
        if (index > 0) {
            View previous = rows.getChildAt(index - 1);
            if (center < slotTop(rows, index - 1) + previous.getHeight() / 2f) return index - 1;
        }
        return index;
    }

    private static boolean isSelect(int keyCode) {
        return keyCode == android.view.KeyEvent.KEYCODE_DPAD_CENTER || keyCode == android.view.KeyEvent.KEYCODE_ENTER
                || keyCode == android.view.KeyEvent.KEYCODE_NUMPAD_ENTER || keyCode == android.view.KeyEvent.KEYCODE_BUTTON_A;
    }

    /** A row picked up with the keys stands out as one being dragged does. */
    private void showHeld(View row, boolean held) {
        GradientDrawable lifted = new GradientDrawable();
        lifted.setColor(MaterialColors.getColor(row, R.attr.glassSelectedFill));
        lifted.setCornerRadius(getResources().getDimension(R.dimen.nj_radius_control));
        row.setBackground(held ? lifted : null);
        row.setElevation(held ? 8 * getResources().getDisplayMetrics().density : 0);
    }

    /**
     * Moves the shortcut {@code id} one place up ({@code -1}) or down, keeping the focus on its handle; false at either
     * end, where nothing moves.
     */
    private boolean moveBy(String id, int step) {
        List<Shortcut> entries = KeyboardShortcuts.load(this);
        int index = -1;
        for (int i = 0; i < entries.size(); i++) {
            if (entries.get(i).id.equals(id)) index = i;
        }
        int to = index + step;
        if (index < 0 || to < 0 || to >= entries.size()) return false;
        KeyboardShortcuts.move(this, id, to);
        refresh();
        View moved = content.findViewWithTag(id);
        if (moved != null) {
            moved.requestFocus();
            moved.sendAccessibilityEvent(android.view.accessibility.AccessibilityEvent.TYPE_VIEW_FOCUSED);
        }
        return true;
    }

    private void chooseFile(Intent intent, int request) {
        try {
            startActivityForResult(intent, request);
        } catch (ActivityNotFoundException e) {
            work.message.setValue(getString(R.string.keyboard_shortcuts_file_error));
        }
    }

    private void edit(Shortcut existing) {
        if (editDialog != null) return;
        LinearLayout fields = new LinearLayout(this);
        fields.setOrientation(LinearLayout.VERTICAL);
        int padding = Math.round(24 * getResources().getDisplayMetrics().density);
        fields.setPadding(padding, 0, padding, 0);
        EditText name = new EditText(this);
        name.setHint(R.string.keyboard_shortcuts_name);
        name.setSingleLine(true);
        name.setFilters(new android.text.InputFilter[] {new android.text.InputFilter.LengthFilter(80)});
        com.limelight.ui.FieldLook.add(fields, name);
        EditText chord = new EditText(this);
        chord.setHint(R.string.keyboard_shortcuts_chord);
        chord.setSingleLine(true);
        chord.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        chord.setFilters(new android.text.InputFilter[] {new android.text.InputFilter.LengthFilter(256)});
        com.limelight.ui.FieldLook.add(fields, chord);
        if (existing != null) {
            name.setText(existing.name);
            chord.setText(KeyboardShortcuts.format(existing.keys()));
        }
        MaterialButton comboRow = new MaterialButton(this, null, R.attr.nightjarButtonTonalStyle);
        comboRow.setAllCaps(false);
        comboRow.setGravity(android.view.Gravity.START | android.view.Gravity.CENTER_VERTICAL);
        comboRow.setOnClickListener(view -> chooseCombo(existing == null ? null : existing.id));
        fields.addView(comboRow, com.limelight.ui.FieldLook.row(this));
        TextView comboHelp = new TextView(this);
        comboHelp.setTextAppearance(this, R.style.TextAppearance_Nightjar_Supporting);
        comboHelp.setText(R.string.keyboard_shortcuts_combo_help);
        fields.addView(comboHelp, com.limelight.ui.FieldLook.row(this));
        editComboRow = comboRow;
        showCombo(existing == null ? PadShortcuts.NONE
                : PadShortcuts.comboOf(PadShortcuts.owners(this, KeyboardShortcuts.load(this)), existing.id));
        // Other keys are another shortcut: its combo goes, and the row shows that before Save does it.
        chord.addTextChangedListener(new android.text.TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) { }
            @Override public void afterTextChanged(android.text.Editable s) { showCombo(PadShortcuts.NONE); }
        });
        android.widget.ScrollView scroll = new android.widget.ScrollView(this);
        scroll.addView(fields);
        MaterialAlertDialogBuilder builder = new NavigationDialogBuilder(this)
                .setTitle(existing == null ? R.string.keyboard_shortcuts_add : R.string.keyboard_shortcuts_edit)
                .setView(scroll).setPositiveButton(R.string.keyboard_shortcuts_save, null)
                .setNegativeButton(android.R.string.cancel, null);
        if (existing != null) builder.setNeutralButton(R.string.keyboard_shortcuts_delete, (dialog, which) -> {
            List<Shortcut> entries = KeyboardShortcuts.load(this);
            entries.removeIf(entry -> entry.id.equals(existing.id));
            KeyboardShortcuts.save(this, entries);
            refresh();
        });
        AlertDialog dialog = builder.create();
        editDialog = dialog;
        editName = name;
        editChord = chord;
        editId = existing == null ? null : existing.id;
        dialog.setOnDismissListener(ignored -> {
            editDialog = null;
            editName = editChord = null;
            editComboRow = null;
            editId = null;
        });
        dialog.setOnShowListener(ignored -> dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(view -> {
            try {
                Shortcut entry = new Shortcut(existing == null ? UUID.randomUUID().toString() : existing.id,
                        name.getText().toString(), KeyboardShortcuts.parseChord(chord.getText().toString()));
                List<Shortcut> entries = KeyboardShortcuts.load(this);
                int index = -1;
                for (int i = 0; i < entries.size(); i++) if (entries.get(i).id.equals(entry.id)) index = i;
                if (index >= 0) entries.set(index, entry);
                else entries.add(entry);
                KeyboardShortcuts.save(this, entries);
                PadShortcuts.assign(this, entry.id, editCombo);
                dialog.dismiss();
                refresh();
            } catch (IllegalArgumentException e) {
                chord.setError(getString(R.string.keyboard_shortcuts_invalid));
            }
        }));
        dialog.show();
    }

    private void showCombo(int combo) {
        editCombo = combo;
        editComboRow.setText(getString(R.string.keyboard_shortcuts_combo) + "\n" + (combo == PadShortcuts.NONE
                ? getString(R.string.keyboard_shortcuts_combo_none) : PadShortcuts.label(this, combo, padVendor())));
    }

    /** The combos as the connected controller labels them; one that another shortcut has names it and cannot be chosen. */
    private void chooseCombo(String id) {
        List<Shortcut> entries = KeyboardShortcuts.load(this);
        String[] owners = PadShortcuts.owners(this, entries);
        int vendor = padVendor();
        String[] rows = new String[PadShortcuts.COUNT + 1];
        boolean[] taken = new boolean[rows.length];
        rows[0] = getString(R.string.keyboard_shortcuts_combo_none);
        for (int combo = 0; combo < PadShortcuts.COUNT; combo++) {
            String label = PadShortcuts.label(this, combo, vendor);
            for (Shortcut entry : entries) {
                if (!entry.id.equals(owners[combo]) || entry.id.equals(id)) continue;
                taken[combo + 1] = true;
                label += " · " + getString(R.string.keyboard_shortcuts_combo_taken, entry.name);
            }
            rows[combo + 1] = label;
        }
        android.widget.ArrayAdapter<String> adapter = new android.widget.ArrayAdapter<>(this,
                com.google.android.material.R.layout.mtrl_alert_select_dialog_singlechoice, rows) {
            @Override public boolean areAllItemsEnabled() { return false; }
            @Override public boolean isEnabled(int position) { return !taken[position]; }
            @Override public View getView(int position, View reused, android.view.ViewGroup parent) {
                View row = super.getView(position, reused, parent);
                row.setEnabled(!taken[position]);
                return row;
            }
        };
        if (comboDialog != null) comboDialog.dismiss();
        comboDialog = new NavigationDialogBuilder(this).setTitle(R.string.keyboard_shortcuts_combo)
                .setSingleChoiceItems(adapter, editCombo + 1, (dialog, which) -> {
                    if (editComboRow != null) showCombo(which - 1);
                    dialog.dismiss();
                })
                .setNegativeButton(android.R.string.cancel, null).create();
        comboDialog.show();
    }

    /** The connected controller's USB vendor, for its own button names: a PlayStation or Nintendo one goes first. */
    private static int padVendor() {
        int vendor = 0;
        for (int id : android.view.InputDevice.getDeviceIds()) {
            android.view.InputDevice device = android.view.InputDevice.getDevice(id);
            if (device == null || !ControllerHandler.isGameControllerDevice(device)) continue;
            vendor = device.getVendorId();
            if (com.limelight.ui.InputSource.hasOwnLabels(vendor)) break;
        }
        return vendor;
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        if (editDialog != null && editDialog.isShowing()) {
            Bundle draft = new Bundle();
            draft.putString("id", editId);
            draft.putString("name", editName.getText().toString());
            draft.putString("chord", editChord.getText().toString());
            draft.putInt("combo", editCombo);
            state.putBundle(STATE_DRAFT, draft);
        }
        super.onSaveInstanceState(state);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (result != RESULT_OK || data == null || data.getData() == null) return;
        if (request == IMPORT) work.importFile(data.getData());
        else if (request == EXPORT) work.exportFile(data.getData());
    }

    @Override protected void onDestroy() {
        if (importDialog != null) importDialog.dismiss();
        if (comboDialog != null) comboDialog.dismiss();
        if (editDialog != null) editDialog.dismiss();
        super.onDestroy();
    }

    public static final class ShortcutWork extends AndroidViewModel {
        final MutableLiveData<Boolean> busy = new MutableLiveData<>(false);
        final MutableLiveData<String> message = new MutableLiveData<>();
        final MutableLiveData<List<Shortcut>> imported = new MutableLiveData<>();
        private final ExecutorService executor = Executors.newSingleThreadExecutor();

        public ShortcutWork(Application application) { super(application); }

        void importFile(Uri uri) {
            if (Boolean.TRUE.equals(busy.getValue())) return;
            busy.setValue(true);
            executor.execute(() -> {
                try (InputStream input = getApplication().getContentResolver().openInputStream(uri)) {
                    imported.postValue(KeyboardShortcuts.read(input));
                    message.postValue(null);
                } catch (IOException | IllegalArgumentException | SecurityException e) {
                    message.postValue(getApplication().getString(R.string.keyboard_shortcuts_file_error));
                } finally {
                    busy.postValue(false);
                }
            });
        }

        void exportFile(Uri uri) {
            if (Boolean.TRUE.equals(busy.getValue())) return;
            String json = KeyboardShortcuts.encode(KeyboardShortcuts.load(getApplication()));
            busy.setValue(true);
            executor.execute(() -> {
                try (OutputStream output = FileShareIntents.openEmptyOutput(getApplication().getContentResolver(), uri)) {
                    output.write(json.getBytes(StandardCharsets.UTF_8));
                    message.postValue(getApplication().getString(R.string.keyboard_shortcuts_exported));
                } catch (IOException | IllegalArgumentException | SecurityException e) {
                    message.postValue(getApplication().getString(R.string.keyboard_shortcuts_file_error));
                } finally {
                    busy.postValue(false);
                }
            });
        }

        @Override protected void onCleared() { executor.shutdownNow(); }
    }
}
