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
    private final String pc, uuid, current;
    private final int app;
    private final StreamProfiles.Snapshot profiles;
    final String name;

    static GameProfilePicker forGame(Context context, String pc, ConsoleSnapshot.Source source, String stable, int app) {
        StreamProfiles.Snapshot profiles = StreamProfiles.saved(context);
        if (profiles.names.size() < 2) return null;
        String uuid = source == null ? stable : TextUtils.isEmpty(source.appUuid) ? source.stableId() : source.appUuid;
        return new GameProfilePicker(context, pc, uuid, app, profiles);
    }

    private GameProfilePicker(Context context, String pc, String uuid, int app, StreamProfiles.Snapshot profiles) {
        this.context = context;
        this.pc = pc;
        this.uuid = uuid;
        this.app = app;
        this.profiles = profiles;
        current = AppStreamSettings.profile(context, pc, uuid, null, app, profiles);
        name = current == null ? context.getString(R.string.ui_mode_auto) : profiles.name(current);
    }

    String description() {
        return context.getString(R.string.profiles_subtitle) + ", " + name;
    }

    ActionSheet sheet(Runnable refresh) {
        ActionSheet sheet = ActionSheet.centered(context, context.getString(R.string.profiles_subtitle));
        add(sheet, null, context.getString(R.string.ui_mode_auto), refresh);
        for (Map.Entry<String, String> entry : profiles.names.entrySet()) {
            add(sheet, entry.getKey(), entry.getValue(), refresh);
        }
        sheet.addPageRow(context.getString(R.string.profiles_manage)).setOnClickListener(row -> {
            sheet.dismiss();
            context.startActivity(new Intent(context, StreamProfilesActivity.class));
        });
        return sheet;
    }

    private void add(ActionSheet sheet, String id, String label, Runnable refresh) {
        boolean chosen = TextUtils.equals(current, id);
        MaterialButton row = sheet.addChoice(label, null, chosen);
        row.setMaxLines(Integer.MAX_VALUE);
        if (chosen) sheet.setFirstAction(row);
        row.setOnClickListener(v -> {
            AppStreamSettings.chooseProfile(context, pc, uuid, app, id);
            refresh.run();
            sheet.dismiss();
        });
    }
}
