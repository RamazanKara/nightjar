/** The same reference colors and parts that the Rust JNI tests check. */
package com.limelight.nvstream.jni;

import org.json.JSONObject;
import org.junit.Test;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.Iterator;

import static org.junit.Assert.assertEquals;

public final class PluginVectorsTest {
    @Test public void allReferenceLooksCrossJni() throws Exception {
        try (BufferedReader in = new BufferedReader(new InputStreamReader(
                getClass().getResourceAsStream("/protocol/plugin-vectors.jsonl"), StandardCharsets.UTF_8))) {
            int n = 0;
            for (String line; (line = in.readLine()) != null; n++) {
                JSONObject expected = new JSONObject(line);
                String request = expected.getJSONObject("request").toString();
                JSONObject look = new JSONObject(NightjarPolicyJni.plugin(request)).getJSONObject("look");
                JSONObject colors = expected.getJSONObject("colors");
                JSONObject actual = look.getJSONObject("colors");
                assertEquals(colors.length(), actual.length());
                for (Iterator<String> keys = colors.keys(); keys.hasNext(); ) {
                    String key = keys.next();
                    assertEquals(request + " " + key, colors.getInt(key), actual.getInt(key));
                }
                JSONObject home = look.getJSONObject("parts").getJSONObject("home");
                assertEquals(expected.getString("stage"), home.getString("stage"));
                assertEquals(expected.getString("bar"), home.getString("bar"));
                assertEquals(0, look.getJSONArray("corrections").length());
            }
            assertEquals(18, n);
        }
    }
}
