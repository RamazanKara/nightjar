package com.limelight.ui;

import android.content.Context;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;

import com.limelight.R;

/**
 * The search of a page with games (view_home_search_bar), the same on Home, on All games and in a PC's library. On a phone the field
 * has the place of the page's top row, elsewhere it stands under the frame's bar. The page narrows its games as you type. Back, or the
 * arrow in the field, ends the search and gives focus back to what opened it.
 */
public final class SearchField {
    /** The page the field searches. */
    public interface Page {
        /** The search opened or ended: the page makes room for it, or comes back. */
        void onSearch(boolean open);

        /** What is typed now. */
        void onQuery(String query);

        /** Down, or the keyboard's own key: on to the first game found. False when there is none. */
        boolean toResults();
    }

    private static final int WIDTH_DP = 640, PAGE_WIDE_DP = 840, UNDER_BAR_DP = 8;
    private final ComponentActivity activity;
    private final PageMetrics metrics;
    private final Page page;
    private final GlassSurface bar;
    private final EditText field;
    private final View clear;
    /** A phone's own top row makes way for the field. */
    private final View topRow;
    private final OnBackPressedCallback back = new OnBackPressedCallback(false) {
        @Override public void handleOnBackPressed() {
            close();
        }
    };
    /** A page that opens with the search has no window focus yet, and without it no keyboard comes. */
    private final ViewTreeObserver.OnWindowFocusChangeListener inFront = focused -> {
        if (focused) showKeyboard();
    };
    private View opener;
    private boolean open;
    private int from;
    private Runnable onMoved = () -> { };

    public SearchField(ComponentActivity activity, Page page) {
        this.activity = activity;
        this.page = page;
        metrics = PageMetrics.of(activity);
        bar = activity.findViewById(R.id.home_search_bar);
        field = activity.findViewById(R.id.home_search_field);
        clear = activity.findViewById(R.id.home_search_clear);
        topRow = metrics.phone() ? activity.findViewById(R.id.home_top_row) : null;
        boolean television = metrics.form == GlassForm.TELEVISION;
        View close = activity.findViewById(R.id.home_search_close);
        // A remote has a key for the way back.
        close.setVisibility(television ? View.GONE : View.VISIBLE);
        activity.findViewById(R.id.home_search_glyph).setVisibility(television ? View.VISIBLE : View.GONE);
        close.setOnClickListener(v -> close());
        activity.getOnBackPressedDispatcher().addCallback(activity, back);
        bar.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            // Large type makes the field higher: what follows moves down with its foot.
            if (b != ob) bar.post(() -> onMoved.run());
        });
        field.setOnFocusChangeListener((v, focused) -> bar.setFocusShown(focused && !v.isInTouchMode()));
        field.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) { }
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) { }
            @Override public void afterTextChanged(Editable text) {
                clear.setVisibility(text.length() == 0 ? View.GONE : View.VISIBLE);
                if (isOpen()) page.onQuery(text.toString());
            }
        });
        field.setOnEditorActionListener((v, action, event) -> {
            if (action != EditorInfo.IME_ACTION_SEARCH) return false;
            hideKeyboard();
            page.toResults();
            return true;
        });
        field.setOnKeyListener((v, keyCode, event) -> {
            if (keyCode != KeyEvent.KEYCODE_DPAD_DOWN || event.getAction() != KeyEvent.ACTION_DOWN) return false;
            hideKeyboard();
            return page.toResults();
        });
        clear.setOnClickListener(v -> {
            field.setText("");
            field.requestFocus();
        });
    }

    /** Called when the field's foot moves: the page starts there. */
    public void setOnMoved(Runnable moved) {
        onMoved = moved;
    }

    /** Where the frame leaves off: the window's side insets and the foot of its bar, or of a phone's top row. */
    public void place(int left, int top, int right) {
        int target = activity.getResources().getDimensionPixelSize(R.dimen.touch_target), margin = metrics.marginPx();
        from = metrics.phone() ? top - target : top + metrics.px(UNDER_BAR_DP);
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) bar.getLayoutParams();
        params.gravity = Gravity.TOP | Gravity.START;
        int page = activity.getResources().getDisplayMetrics().widthPixels - left - right - 2 * margin;
        // On an opened foldable a look's field ends where the covers under it end.
        boolean whole = metrics.phone() || page <= metrics.px(PAGE_WIDE_DP) && PluginContext.of(bar.getContext()) != null;
        params.width = whole ? ViewGroup.LayoutParams.MATCH_PARENT : Math.min(metrics.px(WIDTH_DP), page);
        params.setMargins(left + margin, from, right + margin, 0);
        bar.setLayoutParams(params);
    }

    /** Where the open field ends: what it finds starts under it. */
    public int foot() {
        return from + Math.max(bar.getHeight(), activity.getResources().getDimensionPixelSize(R.dimen.touch_target));
    }

    public boolean isOpen() {
        return open;
    }

    private void show() {
        bar.setVisibility(open ? View.VISIBLE : View.GONE);
        if (topRow != null) topRow.setVisibility(open ? View.INVISIBLE : View.VISIBLE);
        back.setEnabled(open);
    }

    public String query() {
        return isOpen() ? field.getText().toString() : "";
    }

    public void setQuery(String query) {
        field.setText(query);
        field.setSelection(query.length());
    }

    public boolean focus() {
        return field.requestFocus();
    }

    public boolean hasFocus() {
        return bar.hasFocus();
    }

    /** {@code from} gets focus back at the end; {@code query} is what stands in the field at the start. */
    public void open(View from, String query) {
        if (isOpen()) return;
        opener = from;
        field.setText(query);
        field.setSelection(query.length());
        open = true;
        show();
        page.onSearch(true);
        page.onQuery(query);
        Motion.arrive(bar);
        field.requestFocus();
        showKeyboard();
        field.getViewTreeObserver().addOnWindowFocusChangeListener(inFront);
    }

    public void close() {
        if (!isOpen()) return;
        hideKeyboard();
        field.getViewTreeObserver().removeOnWindowFocusChangeListener(inFront);
        open = false;
        show();
        page.onSearch(false);
        if (opener != null && !opener.isInTouchMode()) opener.requestFocus();
        opener = null;
    }

    private InputMethodManager keyboard() {
        return (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE);
    }

    private void showKeyboard() {
        if (keyboard() != null && field.isFocused()) keyboard().showSoftInput(field, InputMethodManager.SHOW_IMPLICIT);
    }

    private void hideKeyboard() {
        if (keyboard() != null) keyboard().hideSoftInputFromWindow(field.getWindowToken(), 0);
    }
}
