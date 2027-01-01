/** A local stream choice for one game on one PC, shared by Home and the chosen PC's game page. */
package com.limelight.console;

import android.content.Context;
import android.content.Intent;
import android.text.TextUtils;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nativeapi.ConsoleSnapshot;
import com.limelight.preferences.AppStreamSettings;
import com.limelight.preferences.StreamProfiles;
import com.limelight.preferences.StreamProfilesActivity;
import com.limelight.ui.ActionSheet;

import java.util.Map;

final class GameProfilePicker {
    private final Context context;
    private String pc, uuid, title, current;
    private int app;
    private StreamProfiles.Snapshot profiles;
    private ActionSheet sheet;
    String name;

    GameProfilePicker(Context context) {
        this.context = context;
    }

    /** Keep a sheet across a new snapshot of this game, including a rename or renumber. */
    boolean bind(String host, ConsoleSnapshot.Source source, String stable, int id, String gameTitle) {
        String key = source != null && !TextUtils.isEmpty(source.appUuid) ? source.appUuid : stable;
        boolean sameGame = TextUtils.isEmpty(uuid) ? app == id && TextUtils.equals(title, gameTitle) : uuid.equals(key);
        if (sheet != null && (!TextUtils.equals(host, pc) || !sameGame)) clear();
        profiles = StreamProfiles.saved(context);
        if (profiles.names.size() < 2) {
            clear();
            return false;
        }
        pc = host;
        uuid = key;
        app = id;
        title = gameTitle;
        current = AppStreamSettings.profile(context, pc, uuid, null, app, title, profiles);
        name = current == null ? context.getString(R.string.ui_mode_auto) : profiles.name(current);
        return true;
    }

    void clear() {
        if (sheet != null) {
            sheet.setOnDismissListener(null);
            sheet.dismiss();
            sheet = null;
        }
        profiles = null;
    }

    String description() {
        return context.getString(R.string.profiles_subtitle) + ", " + name;
    }

    void show(Runnable refresh, Runnable afterDismiss) {
        if (sheet != null || profiles == null) return;
        ActionSheet sheet = ActionSheet.centered(context, context.getString(R.string.profiles_subtitle));
        add(sheet, null, context.getString(R.string.ui_mode_auto), refresh);
        for (Map.Entry<String, String> entry : profiles.names.entrySet()) {
            add(sheet, entry.getKey(), entry.getValue(), refresh);
        }
        sheet.addPageRow(context.getString(R.string.profiles_manage)).setOnClickListener(row -> {
            if (this.sheet != sheet || !sheet.isShowing()) return;
            sheet.dismiss();
            context.startActivity(new Intent(context, StreamProfilesActivity.class));
        });
        this.sheet = sheet;
        sheet.setOnDismissListener(d -> {
            if (this.sheet != sheet) return;
            this.sheet = null;
            afterDismiss.run();
        });
        sheet.show();
    }

    private void add(ActionSheet sheet, String id, String label, Runnable refresh) {
        boolean chosen = TextUtils.equals(current, id);
        MaterialButton row = sheet.addChoice(label, null, chosen);
        row.setMaxLines(Integer.MAX_VALUE);
        if (chosen) sheet.setFirstAction(row);
        row.setOnClickListener(v -> {
            if (this.sheet != sheet || !sheet.isShowing()) return;
            AppStreamSettings.chooseProfile(context, pc, uuid, app, title, id);
            refresh.run();
            sheet.dismiss();
        });
    }
}
