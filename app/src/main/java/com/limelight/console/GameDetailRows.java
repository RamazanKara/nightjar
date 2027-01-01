package com.limelight.console;

import android.text.TextUtils;
import android.view.View;
import android.widget.CompoundButton;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.AppQuitOnLeave;
import com.limelight.preferences.HostStreamSettings;
import com.limelight.preferences.RowPage;
import com.limelight.preferences.StreamProfilePicker;
import com.limelight.ui.GlassForm;
import com.limelight.ui.RowGroup;
import com.limelight.utils.PlayLinks;

import java.util.function.Consumer;

/**
 * How a game streams, as rows of one surface on its page: its stream settings, the controller, the active profile, whether leaving
 * quits it, a link to it, a shortcut to it, and hiding it. A row shows only where it can do something.
 */
final class GameDetailRows {
    private final GameDetailActivity activity;
    private final MaterialButton expand;
    private final LinearLayout column;
    private final RowGroup group;
    private final View settings, controller, profile, quitOnLeave, link, shortcut, hide;
    /** Opens the game's own settings at the row of a key, or at the top for null. */
    private final Consumer<String> openSettings;
    private final View gameProfile;
    final GameProfilePicker picker;
    /** The game the switches are for; null while they are not offered. */
    private GameDetailModel game;
    private ComputerDetails pc;

    GameDetailRows(GameDetailActivity activity, LinearLayout column, Consumer<String> openSettings, Runnable chooseProfile) {
        picker = new GameProfilePicker(activity);
        this.activity = activity;
        this.openSettings = openSettings;
        this.column = column;
        RowPage page = new RowPage(column);
        group = page.surface();
        expand = column.findViewById(R.id.detail_stream_controls);
        // Its words stand on the column's edge, as the heading beside it does; its touch and its ring reach past them.
        if (com.limelight.ui.PluginContext.of(column.getContext()) != null) {
            android.view.ViewGroup.MarginLayoutParams reach = (android.view.ViewGroup.MarginLayoutParams) expand.getLayoutParams();
            reach.setMarginStart(-expand.getPaddingStart());
            reach.setMarginEnd(-expand.getPaddingEnd());
        }
        expand.setOnClickListener(v -> showControls(group.getVisibility() != View.VISIBLE));
        settings = name(page.action(group, text(R.string.console_detail_profile), "", page.open(group), () -> { }), R.id.detail_profile);
        controller = name(page.action(group, text(R.string.settings_section_controller), "", page.open(group), () -> { }), R.id.detail_controller);
        com.limelight.ui.PluginContext plugin = com.limelight.ui.PluginContext.of(column.getContext());
        gameProfile = plugin != null && "foot".equals(plugin.home.optString("stage"))
                ? name(page.action(group, text(R.string.profiles_subtitle), "", page.open(group), () -> { }), R.id.detail_game_profile)
                : null;
        profile = name(page.action(group, text(R.string.detail_active_profile), "", page.open(group), chooseProfile), R.id.detail_profile_choose);
        quitOnLeave = name(page.toggle(group, text(R.string.detail_quit_on_leave), "", false, this::setQuitOnLeave), R.id.detail_quit_on_leave);
        link = name(page.action(group, text(R.string.play_link_copy), text(R.string.play_link_copy_note), null, this::copyLink), R.id.detail_copy_link);
        shortcut = name(page.action(group, text(R.string.applist_menu_scut), null, null, this::createShortcut), R.id.detail_create_shortcut);
        hide = name(page.toggle(group, text(R.string.applist_menu_hide_app), null, false, this::setHidden), R.id.detail_hide);
        clear();
    }

    private static View name(View row, int id) {
        row.setId(id);
        return row;
    }

    private String text(int id) {
        return activity.getString(id);
    }

    private String join(CharSequence first, CharSequence second) {
        return activity.getString(R.string.settings_joined, first, second);
    }

    private void showControls(boolean open) {
        group.setVisibility(open ? View.VISIBLE : View.GONE);
        expand.setIconResource(open ? R.drawable.ic_glass_up : R.drawable.ic_glass_down);
        ViewCompat.setStateDescription(expand, text(open ? R.string.ws_state_expanded : R.string.ws_state_collapsed));
    }

    /** The game or its PC is not known: nothing here has a target. */
    void clear() {
        picker.clear();
        game = null;
        showControls(false);
        show(settings, false);
        // A press that was already on its way finds no game to set up.
        settings.setOnClickListener(null);
        // Never the main settings from here: a remap there would change every game.
        show(controller, false);
        controller.setOnClickListener(null);
        if (gameProfile != null) show(gameProfile, false);
        show(profile, false);
        show(quitOnLeave, false);
        show(link, false);
        show(shortcut, false);
        show(hide, false);
        showColumn();
    }

    /** No heading over an empty surface while no row is offered. */
    private void showColumn() {
        // The clips above the button belong to the game, even if it has no settings.
        column.setVisibility(game == null ? View.INVISIBLE : View.VISIBLE);
        boolean offered = settings.getVisibility() == View.VISIBLE || profile.getVisibility() == View.VISIBLE
                || quitOnLeave.getVisibility() == View.VISIBLE || link.getVisibility() == View.VISIBLE
                || shortcut.getVisibility() == View.VISIBLE || hide.getVisibility() == View.VISIBLE;
        show(expand, offered);
        if (!offered) showControls(false);
    }

    private static void show(View row, boolean shown) {
        row.setVisibility(shown ? View.VISIBLE : View.GONE);
        row.setEnabled(shown);
    }

    String profileStableId(GameDetailModel m) {
        String stable = m.source == null ? activity.stableId : m.source.stableId();
        // The PC's app list owns the spelling of a native UUID. A stale list for a
        // different game must never divert this game's choices to that other entry.
        if (TextUtils.isEmpty(stable) || stable.equalsIgnoreCase(activity.listedUuid)) return activity.listedUuid;
        return stable;
    }

    /** The id for override and remap keys: empty when the PC's app list has this game without a UUID. */
    String settingsStableId(GameDetailModel m) {
        String stable = profileStableId(m);
        return !TextUtils.isEmpty(stable) && stable.equalsIgnoreCase(activity.listedWithoutUuidFor) ? "" : stable;
    }

    void render(GameDetailModel m, ComputerDetails computer, boolean configurable, boolean hidden) {
        game = m;
        show(settings, configurable);
        settings.setOnClickListener(view -> openSettings.accept(null));
        StreamProfileSummary summary = StreamProfileSummary.of(activity, computer, m.source != null ? m.source.appUuid : null,
                settingsStableId(m), m.appId, m.title);
        String values = join(summary.layersOrMain(activity), summary.values);
        line(settings, values);
        settings.setContentDescription(join(text(R.string.game_settings_action), values));
        show(controller, configurable);
        line(controller, summary.controller);
        controller.setContentDescription(join(text(R.string.settings_section_controller), summary.controller));
        controller.setOnClickListener(view -> openSettings.accept(HostStreamSettings.CONTROLLER_ROW));
        if (gameProfile != null) {
            boolean visible = configurable && picker.bind(m.hostUuid, m.source, profileStableId(m), m.appId, m.title);
            show(gameProfile, visible);
            if (visible) {
                line(gameProfile, picker.name);
                gameProfile.setContentDescription(picker.description());
                gameProfile.setOnClickListener(view -> picker.show(activity::rerender, () -> { }));
            } else picker.clear();
        }
        String inUse = StreamProfilePicker.inUse(activity);
        show(profile, inUse != null);
        if (inUse != null) {
            line(profile, inUse);
            profile.setContentDescription(join(text(R.string.detail_active_profile), inUse));
        }
        // As the library's menu has it: the PC's desktop has no game to quit, but a choice made before can be turned off.
        boolean quits = offersQuitOnLeave(m, computer) && (!activity.listedDesktop || quitsOnLeave(m));
        show(quitOnLeave, quits);
        if (quits) drawQuitOnLeave();
        pc = computer;
        show(link, offersLink(m, computer));
        show(shortcut, (m.source != null || activity.classicListCache)
                && GameShortcut.offered(activity, computer, activity.shortcutApp(m), m.source, activity.listedApp));
        // A TV hides games from Options: its page is low.
        show(hide, offersHide(m) && GlassForm.of(activity) != GlassForm.TELEVISION);
        drawHidden(hidden);
        showColumn();
    }

    void drawHidden(boolean hidden) {
        control(hide).setChecked(hidden);
    }

    static boolean offersHide(GameDetailModel m) {
        return m.source != null && m.source.added;
    }

    /**
     * Only for a game the host has added and this device may start: without the launch permission every Disconnect would
     * ask the PC to quit and fail. It also needs the game's entry in the library, whose UUID is the key the library,
     * AppQuitOnLeave and the stream check on a host that reports one; a page without it would write the id-only key.
     */
    static boolean offersQuitOnLeave(GameDetailModel m, ComputerDetails computer) {
        return computer != null && computer.hasPermission(ComputerDetails.PERMISSION_LAUNCH)
                && m.appId > 0 && m.source != null && m.source.added;
    }

    /** A TV has no other app to paste a link in. */
    private boolean offersLink(GameDetailModel m, ComputerDetails computer) {
        return GlassForm.of(activity) != GlassForm.TELEVISION && (m.source != null || activity.classicListCache)
                && PlayLinks.offered(activity, computer);
    }

    private void copyLink() {
        if (game == null || !link.isEnabled()) return;
        if (game.source == null && !activity.stableId.isEmpty()) PlayLinks.copy(activity, pc, activity.stableId, game.title);
        else PlayLinks.copy(activity, pc, game.source, game.appId, game.title);
    }

    private void createShortcut() {
        if (game == null || !shortcut.isEnabled()) return;
        activity.createShortcut(pc);
    }

    private boolean quitsOnLeave(GameDetailModel m) {
        return AppQuitOnLeave.isEnabled(activity, activity.hostUuid, m.source.appUuid, activity.listedUuid, m.appId);
    }

    private void drawQuitOnLeave() {
        boolean on = quitsOnLeave(game);
        control(quitOnLeave).setChecked(on);
        String line = text(on ? R.string.library_quit_on_leave_on : R.string.library_quit_on_leave_off);
        line(quitOnLeave, line);
        quitOnLeave.setContentDescription(join(text(R.string.detail_quit_on_leave), line));
    }

    /** Flips it in place, as the library's menu does; the line and a spoken one say what leaving now does. */
    private void setQuitOnLeave(boolean on) {
        if (game == null || !quitOnLeave.isEnabled()) return;
        // Under the UUID too, which a start from the PC's own list looks at.
        AppQuitOnLeave.setEnabled(activity, activity.hostUuid,
                TextUtils.isEmpty(game.source.appUuid) ? activity.listedUuid : game.source.appUuid, game.appId, on);
        drawQuitOnLeave();
        quitOnLeave.announceForAccessibility(lineOf(quitOnLeave).getText());
    }

    private void setHidden(boolean hidden) {
        if (game != null && hide.isEnabled()) activity.setHidden(hidden);
    }

    private static CompoundButton control(View row) {
        return row.findViewById(R.id.preference_switch);
    }

    private static TextView lineOf(View row) {
        return row.findViewById(android.R.id.summary);
    }

    private static void line(View row, CharSequence words) {
        TextView line = lineOf(row);
        if (!TextUtils.equals(line.getText(), words)) line.setText(words);
        line.setVisibility(TextUtils.isEmpty(words) ? View.GONE : View.VISIBLE);
    }

    /** The row a remote reaches first from the stage. */
    View first() {
        return expand;
    }

    /** Whether a press on {@code view} leads further, which a hint can name; a switch says itself what it does. */
    boolean opens(View view) {
        return view == expand || view == settings || view == controller || view == profile;
    }
}
