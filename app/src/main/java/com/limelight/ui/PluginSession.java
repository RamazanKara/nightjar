/** One launcher choice per process. Only the shared policy decides what to save or when to fall back. */
package com.limelight.ui;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.preference.PreferenceManager;
import android.view.accessibility.AccessibilityManager;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.console.PluginViews;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.HashSet;
import java.util.Locale;
import java.util.Set;

public final class PluginSession {
    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final Set<NightjarActivity> visible = new HashSet<>();
    private static JSONObject state;
    private static JSONObject active = new JSONObject();
    private static JSONObject look;
    private static String key;
    private static int revision;
    private static long pausedAt, away;
    private static boolean background, restoring;

    private PluginSession() {}

    public static boolean supported() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.R;
    }

    public static String form(Context c) {
        Configuration config = c.getResources().getConfiguration();
        if (GlassForm.of(c) == GlassForm.TELEVISION) return "tv";
        return config.screenWidthDp >= 600 ? "tablet" : "phone";
    }

    static JSONObject options(Context c) throws JSONException {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(c);
        Locale locale = c.getResources().getConfiguration().getLocales().get(0);
        String language = locale.getLanguage();
        if ("pt".equals(language)) language = "pt-BR";
        if ("zh".equals(language)) language = "Hant".equals(locale.getScript())
                || "TW".equals(locale.getCountry()) || "HK".equals(locale.getCountry()) ? "zh-Hant" : "zh-Hans";
        return new JSONObject().put("form", form(c)).put("language", language)
                .put("day", AppTheme.look(c) == AppTheme.Look.DAY).put("oled", AppTheme.isOledBlack(c))
                .put("high_contrast", AppTheme.isHighContrast(c)).put("reduced_motion", Motion.reduced(c))
                .put("muted", !prefs.getBoolean(PreferenceConfiguration.UI_SOUNDS_PREF_STRING, true))
                .put("library", PluginViews.layout(c));
    }

    private static JSONObject call(JSONObject request) throws JSONException {
        JSONObject result = new JSONObject(NightjarPolicyJni.plugin(request.toString()));
        if (result.has("error")) throw new JSONException(result.optString("error"));
        return result;
    }

    public static JSONArray cards(Context c) throws JSONException {
        return call(new JSONObject().put("op", "cards").put("options", options(c))).getJSONArray("cards");
    }

    static JSONArray corrections(Context c, String id, String palette) throws JSONException {
        JSONObject choice = new JSONObject().put("id", id).put("palette", palette);
        return call(new JSONObject().put("op", "resolve").put("choice", choice)
                .put("options", options(c))).getJSONObject("look").getJSONArray("corrections");
    }

    public static String id() { return active.optString("id"); }
    public static String name() { return active.optString("name"); }
    public static String palette() { return active.optString("palette"); }
    static int revision() { return revision; }

    public static boolean trial() {
        return state != null && state.optJSONObject("trial") != null;
    }

    static boolean reader(Context c) {
        AccessibilityManager a = c.getSystemService(AccessibilityManager.class);
        return a != null && (a.isTouchExplorationEnabled() || a.isEnabled()
                && !a.getEnabledAccessibilityServiceList(android.accessibilityservice.AccessibilityServiceInfo.FEEDBACK_SPOKEN).isEmpty());
    }

    // Idle time belongs to the foreground launcher. A call or a stream can last longer than the trial.
    private static long now() {
        return (pausedAt == 0 ? SystemClock.elapsedRealtime() : pausedAt) - away;
    }

    static void start(Context c) {
        if (!supported() || restoring || state != null && !background) return;
        background = false;
        if (state == null) state = PluginStore.read(c);
        if (trial()) return;
        JSONObject saved = state.optJSONObject("saved");
        if (saved != null && !saved.optString("id").isEmpty()) event(c, "start", null);
    }

    /** The restore worker replaces several stores. No outgoing event may overwrite a restored choice. */
    public static void beginRestore(Context c) {
        // The next start rereads the device-local guard, even when the backup has no look.
        leave(c);
        restoring = true;
        MAIN.removeCallbacks(DEADLINE);
    }

    public static void endRestore(Context c) {
        restoring = false;
        if (!supported()) return;
        PluginViews.finish(c, "");
        state = null;
        active = new JSONObject();
        start(c);
        if (c instanceof Activity && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            PluginTrial.shortcut(c, !id().isEmpty());
        }
        changed();
        schedule();
        if (visible.isEmpty()) leave(c);
    }

    public static void choose(Context c, String action, String id, String palette) {
        if (!supported()) return;
        start(c);
        try {
            event(c, action, new JSONObject().put("id", id).put("palette", palette));
        } catch (JSONException e) {
            fail(c);
        }
    }

    static void event(Context c, String action, JSONObject choice) {
        if (restoring || state == null) return;
        boolean trying = trial();
        String previous = id(), color = palette();
        try {
            JSONObject request = new JSONObject().put("op", "event").put("state", state)
                    .put("event", new JSONObject().put("action", action).put("choice", choice))
                    .put("now_ms", now()).put("screen_reader", reader(c));
            JSONObject response = call(request);
            JSONObject next = response.getJSONObject("state");
            boolean choiceChanged = !state.optJSONObject("saved").optString("id")
                    .equals(next.getJSONObject("saved").optString("id"));
            boolean persistent = "start".equals(action) || "use".equals(action) || "keep".equals(action)
                    || "own".equals(action) || "healthy".equals(action) || "exit".equals(action);
            if (persistent && (!state.optString("saved").equals(next.optString("saved"))
                    || !state.optString("guard").equals(next.optString("guard")))) {
                if (!PluginStore.write(c, next)) {
                    // A guard we could not save cannot protect the player. Keep this process on the own look.
                    PluginViews.finish(c, "");
                    state = new JSONObject().put("saved", new JSONObject()).put("guard", new JSONObject());
                    active = new JSONObject();
                    removeShortcut(c);
                    changed();
                    schedule();
                    Toast.makeText(c, R.string.plugin_invalid, Toast.LENGTH_LONG).show();
                    return;
                }
            }
            state = next;
            active = response.getJSONObject("active");
            if (trying && (!trial() || !previous.equals(id()))) {
                PluginViews.finish(c, "keep".equals(action) && previous.equals(id()) ? id() : "");
            }
            if (choiceChanged && c instanceof Activity && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                PluginTrial.shortcut(c, !id().isEmpty());
            }
            JSONObject notice = response.optJSONObject("notice");
            if (notice != null) {
                int message = "crashes".equals(notice.optString("reason")) ? R.string.plugin_crashes : R.string.plugin_missing;
                Toast.makeText(c, c.getString(message, notice.optString("name")), Toast.LENGTH_LONG).show();
            } else if ("keep".equals(action) && !id().isEmpty()) {
                Toast.makeText(c, c.getString(R.string.plugin_enabled, name()), Toast.LENGTH_LONG).show();
            }
            if (trying != trial() || !previous.equals(id()) || !color.equals(palette())) changed();
            schedule();
        } catch (JSONException | RuntimeException | LinkageError e) {
            android.util.Log.w("Plugins", "Plugin state unavailable", e);
            fail(c);
        }
    }

    private static void changed() {
        revision++;
        key = null;
        look = null;
        if (id().isEmpty()) UiSoundscape.chooseSet("facet");
        for (NightjarActivity a : visible) MAIN.post(a::refreshPlugin);
    }

    private static void removeShortcut(Context c) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) PluginTrial.shortcut(c, false);
    }

    static void fail(Context c) {
        PluginViews.finish(c, "");
        state = PluginStore.read(c);
        try {
            state.put("guard", new JSONObject()).put("saved", new JSONObject());
        } catch (JSONException ignored) { }
        active = new JSONObject();
        PluginStore.write(c, state);
        removeShortcut(c);
        changed();
        schedule();
        Toast.makeText(c, R.string.plugin_invalid, Toast.LENGTH_LONG).show();
    }

    static Context wrap(Context c) {
        if (Build.VERSION.SDK_INT < 30 || id().isEmpty()) return c;
        try {
            JSONObject options = options(c);
            if (!options.toString().equals(key)) {
                look = call(new JSONObject().put("op", "resolve").put("choice", active)
                        .put("options", options)).getJSONObject("look");
                key = options.toString();
                UiSoundscape.chooseSet(look.getJSONObject("parts").getString("sounds"));
            }
            return new PluginContext(c, look);
        } catch (Exception | LinkageError e) {
            android.util.Log.w("Plugins", "Cannot load look", e);
            fail(c);
            return c;
        }
    }

    /** Prepare before Game starts a connection. Dialogs created later only read this prepared context. */
    public static Context prepareControls(Activity owner) {
        if (Build.VERSION.SDK_INT < 30 || state == null) return null;
        try {
            if (id().isEmpty()) return null;
            return controls(owner);
        } catch (Exception | LinkageError failure) {
            android.util.Log.w("Plugins", "Cannot prepare Control Center", failure);
            return null;
        } finally {
            // A process death in resource setup must leave the startup guard armed.
            leave(owner);
        }
    }

    @androidx.annotation.RequiresApi(30)
    private static Context controls(Activity owner) throws Exception {
        JSONObject night = look == null || look.getBoolean("day") ? call(new JSONObject().put("op", "resolve")
                .put("choice", active).put("options", options(owner).put("day", false))).getJSONObject("look") : look;
        return PluginContext.controls(AppTheme.wrapControlCenter(owner, R.style.ControlCenterWindow), night);
    }

    // One callback for the process. A stream, a call or a hidden activity owns no deadline.
    private static final Runnable DEADLINE = () -> {
        if (visible.isEmpty()) return;
        Context c = visible.iterator().next();
        event(c, "healthy", null);
    };

    private static void schedule() {
        MAIN.removeCallbacks(DEADLINE);
        if (visible.isEmpty() || background || restoring || state == null) return;
        long at = Long.MAX_VALUE;
        JSONObject guard = state.optJSONObject("guard");
        if (guard != null && !guard.isNull("started_ms")) at = guard.optLong("started_ms") + 60000;
        if (trial() && !reader(visible.iterator().next())) {
            at = Math.min(at, state.optJSONObject("trial").optLong("last_input_ms") + 30000);
        }
        if (at != Long.MAX_VALUE) MAIN.postDelayed(DEADLINE, Math.max(0, at - now()));
    }

    static void resume(NightjarActivity a) {
        if (!supported()) return;
        if (pausedAt != 0) {
            away += SystemClock.elapsedRealtime() - pausedAt;
            pausedAt = 0;
        }
        start(a);
        visible.add(a);
        if (trial()) event(a, "tick", null);
        else if (!id().isEmpty()) schedule();
    }

    static void pause(NightjarActivity a) {
        if (!visible.remove(a) || !visible.isEmpty()) return;
        if (trial()) pausedAt = SystemClock.elapsedRealtime();
        MAIN.removeCallbacks(DEADLINE);
    }

    static void stop(NightjarActivity a) {
        if (visible.isEmpty() && !a.isChangingConfigurations()) leave(a);
    }

    private static void leave(Context c) {
        if (background || state == null || restoring || id().isEmpty()) return;
        MAIN.removeCallbacks(DEADLINE);
        background = true;
        event(c, "exit", null);
    }
}
