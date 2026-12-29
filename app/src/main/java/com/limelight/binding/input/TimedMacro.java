/** A validated shortcut and the absolute down/up deadlines compiled by nightjar-policy. */
package com.limelight.binding.input;

import com.limelight.nvstream.jni.NightjarInputJni;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

public final class TimedMacro {
    public static final int MAX_STEPS = 16;
    public static final int DEFAULT_HOLD = 40;
    public static final int CLASSIC_HOLD = 100;

    private final int[][] keys;
    private final int[] deadlines;
    private final int[] waits;
    private final String json;
    final String binding;

    private TimedMacro(JSONObject plan) throws JSONException {
        JSONArray steps = plan.getJSONArray("steps");
        binding = plan.getString("binding");
        json = steps.toString();
        keys = new int[steps.length()][];
        waits = new int[keys.length];
        deadlines = new int[2 * keys.length];
        for (int i = 0; i < deadlines.length; i++) deadlines[i] = plan.getJSONArray("deadlines").getInt(i);
        for (int i = 0; i < steps.length(); i++) {
            JSONObject step = steps.getJSONObject(i);
            keys[i] = KeyboardShortcuts.parseKeys(step.getJSONArray("keys"));
            waits[i] = step.getInt("delay_ms");
        }
    }

    public static TimedMacro parse(JSONArray steps) {
        try {
            return new TimedMacro(new JSONObject(NightjarInputJni.macroSchedule(steps.toString())));
        } catch (JSONException e) {
            throw new IllegalArgumentException("Invalid macro", e);
        }
    }

    public int size() { return keys.length; }
    public int[] keys(int step) { return keys[step].clone(); }
    public int hold(int step) { return deadlines[2 * step + 1] - deadlines[2 * step]; }
    public int delay(int step) { return waits[step]; }
    public int deadline(int edge) { return deadlines[edge]; }
    JSONArray steps() throws JSONException { return new JSONArray(json); }

    public String summary() {
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < size(); i++) {
            if (i > 0) text.append(" → ");
            text.append(KeyboardShortcuts.format(keys[i]));
            if (hold(i) != DEFAULT_HOLD) text.append(" (").append(hold(i)).append(" ms)");
            if (delay(i) != 0) text.append(" → ").append(delay(i)).append(" ms");
        }
        return text.toString();
    }
}
