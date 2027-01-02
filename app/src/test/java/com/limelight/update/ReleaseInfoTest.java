package com.limelight.update;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Pure-JVM tests for {@link ReleaseInfo} parsing and version matching via the test {@code org.json}
 * implementation; Android-runtime {@code org.json} compatibility is covered in
 * {@link HostUpdateCheckerTest}.
 */
public class ReleaseInfoTest {
    private static String asset(String name, long size) {
        return "{\"name\":\"" + name + "\",\"size\":" + size
                + ",\"browser_download_url\":\"https://github.com/RamazanKara/nightjar/releases/download/v0.7.0/" + name + "\"}";
    }

    private static String release(String tag, String body, boolean draft, boolean prerelease, String... assets) {
        return "{\"tag_name\":\"" + tag + "\",\"body\":" + body + ",\"draft\":" + draft + ",\"prerelease\":" + prerelease
                + ",\"assets\":[" + String.join(",", assets) + "],\"id\":1,\"url\":\"x\"}";
    }

    private static ReleaseInfo v070() throws Exception {
        return ReleaseInfo.parse(release("v0.7.0", "\"## Changes\\n- Faster\"", false, false,
                asset("nightjar-0.7.0-root.apk", 18008391), asset("nightjar-0.7.0.aab", 25129586),
                asset("nightjar-0.7.0.apk", 17987490), asset("SHA256SUMS-0.7.0.txt", 260)));
    }

    @Test
    public void reads_the_tag_notes_and_assets() throws Exception {
        ReleaseInfo release = v070();
        assertEquals("v0.7.0", release.tag);
        assertEquals("0.7.0", release.version());
        assertEquals("## Changes\n- Faster", release.body);
        assertFalse(release.draft);
        assertFalse(release.prerelease);
        assertEquals(4, release.assets.size());
        assertEquals(17987490, release.assets.get(2).size);
        assertTrue(release.assets.get(2).url.startsWith("https://github.com/"));
    }

    @Test
    public void null_notes_and_missing_fields_are_tolerated() throws Exception {
        ReleaseInfo release = ReleaseInfo.parse("{\"tag_name\":\"v1.0.0\",\"body\":null}");
        assertEquals("", release.body);
        assertTrue(release.assets.isEmpty());
        assertFalse(release.draft);
    }

    @Test(expected = org.json.JSONException.class)
    public void a_release_without_a_tag_is_rejected() throws Exception {
        ReleaseInfo.parse("{\"name\":\"x\"}");
    }

    @Test
    public void only_a_newer_final_release_is_an_update() throws Exception {
        assertTrue(v070().isUpdateFor("0.6.0"));
        assertTrue(v070().isUpdateFor("0.6.9-debug"));
        assertFalse(v070().isUpdateFor("0.7.0"));
        assertFalse(v070().isUpdateFor("0.7.1"));
        assertFalse(v070().isUpdateFor("not a version"));
        assertFalse(ReleaseInfo.parse(release("v0.8.0", "null", true, false)).isUpdateFor("0.7.0"));
        assertFalse(ReleaseInfo.parse(release("v0.8.0", "null", false, true)).isUpdateFor("0.7.0"));
        assertFalse(ReleaseInfo.parse(release("v0.8.0-rc.1", "null", false, false)).isUpdateFor("0.7.0"));
        assertFalse(ReleaseInfo.parse(release("nightly", "null", false, false)).isUpdateFor("0.7.0"));
    }

    @Test
    public void a_3_0_release_candidate_user_is_offered_only_the_final_3_0() throws Exception {
        assertFalse(ReleaseInfo.parse(release("v3.0.0-rc.1", "null", false, true)).isUpdateFor("0.8.0"));
        assertFalse(ReleaseInfo.parse(release("v0.8.1", "null", false, false)).isUpdateFor("3.0.0-rc.1"));
        assertTrue(ReleaseInfo.parse(release("v3.0.0", "null", false, false)).isUpdateFor("3.0.0-rc.1"));
        assertTrue(ReleaseInfo.parse(release("v3.0.0", "null", false, false)).isUpdateFor("0.8.0"));
    }

    @Test
    public void headset_alpha_only_offers_releases_carrying_a_headset_alpha_apk() throws Exception {
        ReleaseInfo ordinaryFull = ReleaseInfo.parse(release("v8.3.2", "null", false, false,
                asset("nightjar-8.3.2.apk", 18000000), asset("nightjar.apk", 18000000)));
        ReleaseInfo ordinaryBeta = ReleaseInfo.parse(release("v8.3.2-beta.5", "null", false, true,
                asset("nightjar-8.3.2-beta.5.apk", 18000000)));
        ReleaseInfo wrongTag = ReleaseInfo.parse(release("v8.3.2-beta.4", "null", false, true,
                asset("nightjar-8.3.2-beta.4.apk", 18000000),
                asset("nightjar-headset-alpha-8.3.2-beta.4.apk", 20000000),
                asset("SHA256SUMS-8.3.2-beta.4-headset.txt", 200)));
        ReleaseInfo headsetWithoutSums = ReleaseInfo.parse(release("headset-alpha-8.3.2-beta.4", "null", false, true,
                asset("nightjar-headset-alpha-8.3.2-beta.4.apk", 20000000),
                asset("SHA256SUMS-8.3.2-beta.4.txt", 400)));
        ReleaseInfo headsetBeta = ReleaseInfo.parse(release("headset-alpha-8.3.2-beta.4", "null", false, true,
                asset("nightjar-headset-alpha-8.3.2-beta.4.apk", 20000000),
                asset("SHA256SUMS-8.3.2-beta.4-headset.txt", 200)));

        assertFalse(ordinaryFull.hasHeadsetAlphaApk());
        assertFalse(ordinaryBeta.hasHeadsetAlphaApk());
        assertFalse(wrongTag.hasHeadsetAlphaApk());
        assertFalse(headsetWithoutSums.hasHeadsetAlphaApk());
        assertTrue(headsetBeta.hasHeadsetAlphaApk());
        assertEquals("8.3.2-beta.4", headsetBeta.version());
        // Ordinary updater must completely ignore headset-alpha-* tags even with beta=true.
        assertFalse(headsetBeta.isUpdateFor("0.0.1", false));
        assertFalse(headsetBeta.isUpdateFor("0.0.1", true));

        UpdateFlow.headsetAlphaOverride = Boolean.TRUE;
        try {
            assertFalse("Headset alpha must never accept an ordinary full release",
                    UpdateFlow.isEligibleUpdate(ordinaryFull, "8.3.2-beta.3", false));
            assertFalse("Headset alpha must never accept a beta without a headset APK",
                    UpdateFlow.isEligibleUpdate(ordinaryBeta, "8.3.2-beta.3", true));
            assertFalse("Headset alpha auto-offer must reject ordinary-only releases",
                    UpdateFlow.shouldAutoOffer(ordinaryFull, "8.3.2-beta.3", "", true));
            assertTrue("Headset alpha accepts the next headset alpha beta even with beta switch off",
                    UpdateFlow.isEligibleUpdate(headsetBeta, "8.3.2-beta.3", false));
            assertTrue(UpdateFlow.shouldAutoOffer(headsetBeta, "8.3.2-beta.3", "", false));
            assertFalse(UpdateFlow.shouldAutoOffer(headsetBeta, "8.3.2-beta.4", "", false));
            assertFalse(UpdateFlow.shouldAutoOffer(headsetBeta, "8.3.2-beta.3", "8.3.2-beta.4", false));
        } finally {
            UpdateFlow.headsetAlphaOverride = null;
        }
    }

    @Test
    public void to_json_returns_consistent_cached_payload() throws Exception {
        ReleaseInfo info = v070();
        String first = info.toJson();
        String second = info.toJson();
        assertEquals(first, second);
        assertEquals("v0.7.0", new org.json.JSONObject(first).getString("tag"));
    }
}
