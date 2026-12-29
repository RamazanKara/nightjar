/**
 * The modules behind More ({@link ControlCenterDock}): a grid of up to nine, three to a row, each with its icon, its name and what it says
 * about the stream now. A press opens the module's page, where the triggers step on to the next; Back returns to the module's own
 * tile here. The grid is made when it is first asked for: a stream whose More stays closed never has it.
 */
package com.limelight.ui;

import android.content.Context;
import android.view.View;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Consumer;

final class ControlCenterModules {
    private static final int COLUMNS = 3;
    /** The least width a module's tile keeps three to a row with: larger type has two. */
    private static final int LEAST_DP = 80;

    private final Context context;
    private final Map<String, TileGrid.Tile> entries = new LinkedHashMap<>();
    private Map<String, CharSequence> states = Map.of();
    private List<String> modules = new ArrayList<>();
    private Grid grid;
    private String selected;
    private Consumer<String> onSelect;

    ControlCenterModules(Context context) {
        this.context = context;
    }

    /** The grid, made now if it was not yet. */
    View view() {
        if (grid == null) {
            grid = new Grid(context);
            rebuild();
        }
        return grid;
    }

    boolean made() {
        return grid != null;
    }

    void setOnSelect(Consumer<String> onSelect) {
        this.onSelect = onSelect;
    }

    /** What stands there, in order, the module last opened, and what each says: only what the stream really reports. */
    void setModules(List<String> shown, String selected, Map<String, CharSequence> states) {
        boolean others = !shown.equals(modules);
        this.selected = selected;
        this.states = states;
        modules = new ArrayList<>(shown);
        if (grid == null) return;
        if (others) rebuild();
        else mark();
    }

    MaterialButton entry(String module) {
        view();
        return entries.get(module);
    }

    /** The tile of the module last opened: More returns to where it was. */
    MaterialButton current() {
        return entry(selected);
    }

    private void rebuild() {
        grid.removeAllViews();
        entries.clear();
        for (String module : modules) {
            int name = ControlCenterCards.label(module);
            TileGrid.Tile tile = ControlCenterCards.stacked(context, icon(module), name == 0 ? module : context.getString(name), null, null, null, false);
            int high = context.getResources().getDimensionPixelSize(R.dimen.control_center_module_tile);
            tile.setMinHeight(high);
            tile.setMinimumHeight(high);
            tile.setTag(module);
            tile.setId(View.generateViewId());
            tile.setOnClickListener(pressed -> {
                Haptics.feedback(pressed, Haptics.Event.CONFIRM);
                if (onSelect != null) onSelect.accept(module);
            });
            grid.addView(tile);
            entries.put(module, tile);
        }
        mark();
    }

    private void mark() {
        for (Map.Entry<String, TileGrid.Tile> item : entries.entrySet()) {
            CharSequence state = states.get(item.getKey());
            TileGrid.Tile tile = item.getValue();
            if (!android.text.TextUtils.equals(state, tile.state())) ControlCenterCards.write(tile, tile.label(), state);
        }
    }

    private static int icon(String module) {
        switch (module) {
            case ControlCenterModel.PICTURE: return R.drawable.ic_picture;
            case ControlCenterModel.AUDIO: return R.drawable.ic_speaker;
            case ControlCenterModel.CLIPS: return R.drawable.ic_video;
            case ControlCenterModel.PC: return R.drawable.ic_computer;
            case ControlCenterModel.CONTROLLER: return R.drawable.ic_gamepad;
            case ControlCenterModel.GUESTS: return R.drawable.ic_guests;
            case ControlCenterModel.POWER: return R.drawable.ic_power;
            case ControlCenterModel.SPLIT: return R.drawable.ic_split_screen;
            default: return R.drawable.ic_tune;
        }
    }

    /** The names have one size, the largest at which each stands whole in its column. */
    private static final class Grid extends TileGrid {
        Grid(Context context) {
            super(context, context.getResources().getDimensionPixelSize(R.dimen.control_center_gap), COLUMNS, LEAST_DP);
            setClipChildren(false);
            setClipToPadding(false);
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            int width = MeasureSpec.getSize(widthSpec) - getPaddingLeft() - getPaddingRight(), columns = columnsFor(width);
            float size = Float.MAX_VALUE;
            for (int i = 0; i < getChildCount(); i++) {
                size = Math.min(size, ((Tile) getChildAt(i)).wholeAt((width - gap() * (columns - 1)) / columns));
            }
            for (int i = 0; i < getChildCount(); i++) ((Tile) getChildAt(i)).setNameSize(size);
            super.onMeasure(widthSpec, heightSpec);
        }
    }
}
