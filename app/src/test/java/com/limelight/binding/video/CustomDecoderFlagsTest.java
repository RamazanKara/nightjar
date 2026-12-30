package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaFormat;
import android.os.Bundle;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;

/**
 * Unit tests for {@link CustomDecoderFlags} parsing, validation, {@link MediaFormat} application,
 * defensive type safety in low-latency/session helpers, and stream diagnostics reporting.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class CustomDecoderFlagsTest {

    @Test
    public void xringOnlyTriesDeclaredKeysAndCanFallBackToTheStreamRateThenDefaults() {
        String name = "c2.xring.hevc.decoder";
        String boost = "vendor.xiaomi-hyperos.codec.boost.value";
        String idr = "vendor.x.vdec.idr-output-immediately.value";
        String vpp = "vendor.x.ext.vdec.vpp.disabled.value";
        List<String> declared = Arrays.asList(boost, idr, "vendor.unrelated");
        Map<String, List<String>> cache = ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
        cache.put(name, declared);
        try {
            assertEquals(Arrays.asList(boost, idr), VendorLowLatencyKeys.reportedCapabilities(name, declared));
            assertTrue(VendorLowLatencyKeys.forSupported(name, declared).isEmpty());
            assertTrue(VendorLowLatencyKeys.reportedCapabilities("c2.qti.hevc.decoder", declared).isEmpty());
            assertTrue(CustomDecoderFlags.empty().forDecoder(name, "video/hevc", 120, true).isEmpty());
            CustomDecoderFlags flags = CustomDecoderFlags.parse("nightjar.xring-hevc=1");
            assertTrue(flags.forDecoder(name, "video/avc", 60, true).isEmpty());
            assertTrue(flags.forDecoder(name, "video/hevc", 60, false).isEmpty());
            assertTrue(flags.forDecoder("c2.qti.hevc.decoder", "video/hevc", 60, true).isEmpty());
            CustomDecoderFlags tuned = flags.forDecoder(name, "video/hevc", 120, true);
            MediaFormat format = new MediaFormat();
            tuned.apply(format);
            assertEquals(1, format.getInteger(boost));
            assertEquals(1, format.getInteger(idr));
            assertFalse(format.containsKey(vpp));
            assertFalse(format.containsKey("nightjar.xring-hevc"));
            assertEquals(32767f, format.getFloat(MediaFormat.KEY_OPERATING_RATE), 0);
            format = new MediaFormat();
            tuned.xringFallback.apply(format);
            assertEquals(120f, format.getFloat(MediaFormat.KEY_OPERATING_RATE), 0);
            assertFalse(format.containsKey(boost));
            assertFalse(format.containsKey(idr));
            assertTrue(tuned.xringFallback.xringFallback.isEmpty());
            assertNull(tuned.xringFallback.xringFallback.xringFallback);
            cache.put(name, Collections.emptyList());
            assertTrue(flags.forDecoder(name, "video/hevc", 60, true).isEmpty());
            cache.put(name, Collections.singletonList(vpp));
            assertTrue(flags.forDecoder(name, "video/hevc", 60, true).keys().contains(vpp));
        } finally {
            cache.remove(name);
        }
    }

    private static final class RecordingTarget implements CustomDecoderFlags.FormatTarget {
        final Map<String, Object> values = new LinkedHashMap<>();
        String failOnKey;

        @Override
        public void setInteger(String key, int value) {
            maybeFail(key);
            values.put(key, value);
        }

        @Override
        public void setLong(String key, long value) {
            maybeFail(key);
            values.put(key, value);
        }

        @Override
        public void setFloat(String key, float value) {
            maybeFail(key);
            values.put(key, value);
        }

        @Override
        public void setString(String key, String value) {
            maybeFail(key);
            values.put(key, value);
        }

        @Override
        public boolean containsKey(String key) {
            return values.containsKey(key);
        }

        @Override
        public void removeKey(String key) {
            maybeFail(key);
            values.remove(key);
        }

        private void maybeFail(String key) {
            if (key.equals(failOnKey)) {
                throw new IllegalArgumentException("simulated failure for " + key);
            }
        }
    }

    @Test
    public void emptyAndCommentOnlyInputsParseToEmpty() {
        assertTrue(CustomDecoderFlags.parse(null).isEmpty());
        assertTrue(CustomDecoderFlags.parse("").isEmpty());
        assertTrue(CustomDecoderFlags.parse("   \n\t ; , \r\n ").isEmpty());
        assertTrue(CustomDecoderFlags.parse("# full line comment\n// C++ comment\n  # indented").isEmpty());
    }

    @Test
    public void parsesAllSupportedScalarTypesAndUnsets() {
        String raw = "# Decoder overrides\n"
                + "low-latency = 1\n"
                + "priority = -1, operating-rate = 120.5; vendor.long.ts = 9876543210\n"
                + "vendor.explicit.long = 42L // trailing comment\n"
                + "vendor.sci.rate = 1.5e2\n"
                + "vendor.str.bare = fast_mode\n"
                + "vendor.str.quoted = \"a, b; c # not comment \\\"ok\\\"\"\n"
                + "vendor.str.empty = \"\"\n"
                + "vendor.typed.int = int:7\n"
                + "vendor.typed.long = long:8\n"
                + "vendor.typed.float = float:60\n"
                + "vendor.typed.str = str:123\n"
                + "-vdec-lowlatency\n"
                + "vendor.old.key = # trailing comment after empty value\n";

        CustomDecoderFlags parsed = CustomDecoderFlags.parse(raw);
        assertFalse("unexpected invalid entries: " + parsed.describeInvalid(), parsed.hasInvalid());
        assertEquals(15, parsed.entries().size());

        Map<String, CustomDecoderFlags.Entry> byKey = new LinkedHashMap<>();
        for (CustomDecoderFlags.Entry e : parsed.entries()) {
            byKey.put(e.key, e);
        }

        assertEquals(CustomDecoderFlags.Kind.INT, byKey.get("low-latency").kind);
        assertEquals(1, byKey.get("low-latency").intValue);

        assertEquals(CustomDecoderFlags.Kind.INT, byKey.get("priority").kind);
        assertEquals(-1, byKey.get("priority").intValue);

        assertEquals(CustomDecoderFlags.Kind.FLOAT, byKey.get("operating-rate").kind);
        assertEquals(120.5f, byKey.get("operating-rate").floatValue, 0.0001f);

        assertEquals(CustomDecoderFlags.Kind.LONG, byKey.get("vendor.long.ts").kind);
        assertEquals(9876543210L, byKey.get("vendor.long.ts").longValue);

        assertEquals(CustomDecoderFlags.Kind.LONG, byKey.get("vendor.explicit.long").kind);
        assertEquals(42L, byKey.get("vendor.explicit.long").longValue);

        assertEquals(CustomDecoderFlags.Kind.FLOAT, byKey.get("vendor.sci.rate").kind);
        assertEquals(150.0f, byKey.get("vendor.sci.rate").floatValue, 0.0001f);

        assertEquals(CustomDecoderFlags.Kind.STRING, byKey.get("vendor.str.bare").kind);
        assertEquals("fast_mode", byKey.get("vendor.str.bare").stringValue);

        assertEquals(CustomDecoderFlags.Kind.STRING, byKey.get("vendor.str.quoted").kind);
        assertEquals("a, b; c # not comment \"ok\"", byKey.get("vendor.str.quoted").stringValue);

        assertEquals(CustomDecoderFlags.Kind.STRING, byKey.get("vendor.str.empty").kind);
        assertEquals("", byKey.get("vendor.str.empty").stringValue);

        assertEquals(CustomDecoderFlags.Kind.INT, byKey.get("vendor.typed.int").kind);
        assertEquals(7, byKey.get("vendor.typed.int").intValue);

        assertEquals(CustomDecoderFlags.Kind.LONG, byKey.get("vendor.typed.long").kind);
        assertEquals(8L, byKey.get("vendor.typed.long").longValue);

        assertEquals(CustomDecoderFlags.Kind.FLOAT, byKey.get("vendor.typed.float").kind);
        assertEquals(60.0f, byKey.get("vendor.typed.float").floatValue, 0.0001f);

        assertEquals(CustomDecoderFlags.Kind.STRING, byKey.get("vendor.typed.str").kind);
        assertEquals("123", byKey.get("vendor.typed.str").stringValue);

        assertEquals(CustomDecoderFlags.Kind.UNSET, byKey.get("vdec-lowlatency").kind);
        assertEquals(CustomDecoderFlags.Kind.UNSET, byKey.get("vendor.old.key").kind);
    }

    @Test
    public void duplicateKeysUseLastValidEntry() {
        CustomDecoderFlags parsed = CustomDecoderFlags.parse(
                "low-latency=1\nlow-latency=0\noperating-rate=120\n-operating-rate");
        assertFalse(parsed.hasInvalid());
        assertEquals(2, parsed.entries().size());
        assertEquals(CustomDecoderFlags.Kind.INT, parsed.entries().get(0).kind);
        assertEquals(0, parsed.entries().get(0).intValue);
        assertEquals(CustomDecoderFlags.Kind.UNSET, parsed.entries().get(1).kind);
        assertEquals("operating-rate", parsed.entries().get(1).key);
    }

    @Test
    public void rejectsInvalidSyntaxBadKeysProtectedKeysAndMalformedTypedValues() {
        String raw = String.join("\n", Arrays.asList(
                "just_a_word",
                "=123",
                "-",
                "bad key=1",
                "bad$key=1",
                "mime=video/avc",
                "-width",
                "height=720",
                "csd-0=1",
                "vendor.a=int:notanint",
                "vendor.b=long:1.5",
                "vendor.c=float:NaN",
                "vendor.d=float:Infinity",
                "vendor.e=\"unclosed quote",
                "low-latency=0"
        ));

        CustomDecoderFlags parsed = CustomDecoderFlags.parse(raw);
        assertEquals(1, parsed.entries().size());
        assertEquals("low-latency=0", parsed.entries().get(0).describe());
        assertEquals(14, parsed.invalidEntries().size());
    }

    @Test
    public void enforcesEntryCountAndLengthBounds() {
        StringBuilder many = new StringBuilder();
        for (int i = 0; i < CustomDecoderFlags.MAX_ENTRIES + 5; i++) {
            many.append("vendor.k").append(i).append('=').append(i).append('\n');
        }
        CustomDecoderFlags parsed = CustomDecoderFlags.parse(many.toString());
        assertEquals(CustomDecoderFlags.MAX_ENTRIES, parsed.entries().size());
        assertEquals(5, parsed.invalidEntries().size());

        StringBuilder huge = new StringBuilder();
        for (int i = 0; i < CustomDecoderFlags.MAX_INPUT_LENGTH + 50; i++) {
            huge.append('a');
        }
        CustomDecoderFlags over = CustomDecoderFlags.parse(huge.toString());
        assertTrue(over.hasInvalid());
        assertTrue(over.describeInvalid().contains("truncated"));
    }

    @Test
    public void appliesOverridesAndUnsetsToAndroidMediaFormat() {
        MediaFormat format = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1);
        format.setInteger(MediaFormat.KEY_PRIORITY, 0);
        format.setInteger("vendor.qti-ext-output-fence.enable", 1);

        CustomDecoderFlags flags = CustomDecoderFlags.parse(
                "low-latency=0\n"
                        + "-vendor.qti-ext-output-fence.enable\n"
                        + "operating-rate=120.0\n"
                        + "vendor.custom.long=5000000000L\n"
                        + "vendor.custom.mode=\"ultra\"");
        CustomDecoderFlags.ApplyResult result = flags.apply(format);

        assertFalse(result.hasSkipped());
        assertEquals(5, result.applied.size());
        assertEquals(0, format.getInteger(MediaFormat.KEY_LOW_LATENCY));
        assertFalse(format.containsKey("vendor.qti-ext-output-fence.enable"));
        assertEquals(120.0f, format.getFloat(MediaFormat.KEY_OPERATING_RATE), 0.0001f);
        assertEquals(5000000000L, format.getLong("vendor.custom.long"));
        assertEquals("ultra", format.getString("vendor.custom.mode"));
        // Unrelated base keys stay intact.
        assertEquals("video/hevc", format.getString(MediaFormat.KEY_MIME));
        assertEquals(0, format.getInteger(MediaFormat.KEY_PRIORITY));
    }

    @Test
    @Config(sdk = 28)
    public void unsetOnPreAndroid10SkipsExistingKeyWithoutCrashing() {
        RecordingTarget target = new RecordingTarget();
        target.setInteger("low-latency", 1);

        CustomDecoderFlags flags = CustomDecoderFlags.parse("-low-latency, -absent-key, priority=0");
        CustomDecoderFlags.ApplyResult result = flags.apply(target, false);

        assertEquals(Arrays.asList("-absent-key", "priority=0"), result.applied);
        assertEquals(1, result.skipped.size());
        assertTrue(result.skipped.get(0).contains("Android 10+"));
        assertEquals(1, target.values.get("low-latency"));
        assertEquals(0, target.values.get("priority"));
    }

    @Test
    public void applyCatchesRuntimeExceptionsDefensively() {
        RecordingTarget target = new RecordingTarget();
        target.failOnKey = "vendor.bad";

        CustomDecoderFlags flags = CustomDecoderFlags.parse("low-latency=0, vendor.bad=1, priority=1");
        CustomDecoderFlags.ApplyResult result = flags.apply(target, true);

        assertEquals(Arrays.asList("low-latency=0", "priority=1"), result.applied);
        assertEquals(1, result.skipped.size());
        assertTrue(result.skipped.get(0).contains("vendor.bad=1"));
        assertEquals(0, target.values.get("low-latency"));
        assertEquals(1, target.values.get("priority"));
    }

    @Test
    public void nonIntegerOverridesDoNotCrashLowLatencyAndSessionHelpers() {
        MediaFormat format = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        format.setString(MediaFormat.KEY_LOW_LATENCY, "custom");
        format.setFloat(MediaFormat.KEY_OPERATING_RATE, 120.0f);
        format.setString(MediaFormat.KEY_MAX_INPUT_SIZE, "auto");
        format.setString(MediaFormat.KEY_PROFILE, "main10");

        assertFalse(MediaCodecCapabilities.asksForAndroidLowLatency(format));
        assertFalse(MediaCodecSession.isHdr10PlusProfile(format));

        List<String> requested = MediaCodecLowLatencyOptions.requestedTuningKeys(format, Collections.emptyList());
        assertTrue(requested.contains("low-latency=custom"));
        assertTrue(requested.contains("operating-rate=120.0"));

        String[] diag = MediaCodecLowLatencyOptions.getDecoderLowLatencyOptions(
                format, format, Collections.emptyList(), true);
        assertTrue(diag[0].contains("low-latency=custom"));

        MediaCodecSession.applyRequiredInputSize(format, 262144);
        assertEquals(262144, format.getInteger(MediaFormat.KEY_MAX_INPUT_SIZE));

        Bundle bundle = new Bundle();
        CustomDecoderFlags.copyScalarToBundle(bundle, MediaFormat.KEY_OPERATING_RATE, format, MediaFormat.KEY_OPERATING_RATE);
        assertEquals(120.0f, bundle.getFloat(MediaFormat.KEY_OPERATING_RATE), 0.0001f);
    }

    @Test
    public void lowLatencyZeroOverrideReportsOffMode() {
        MediaFormat format = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        format.setInteger(MediaFormat.KEY_LOW_LATENCY, 0);
        String[] diag = MediaCodecLowLatencyOptions.getDecoderLowLatencyOptions(
                format, format, Collections.emptyList(), true);
        assertEquals("low-latency=0", diag[0]);
        assertEquals("requested", diag[2]);
    }

    @Test
    public void diagnosticsAndStreamDoctorSurfaceActiveDroppedAndSkippedFlags() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.customDecoderFlags = "low-latency=0\nbad entry";
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", null);
            renderer.activeDecoderName = "c2.qti.hevc.decoder";

            CustomDecoderFlags parsed = renderer.session.prepareCustomDecoderFlags();
            CustomDecoderFlags.ApplyResult res = parsed.apply(new RecordingTarget(), true);
            renderer.session.recordCustomFlagsAttempt(parsed, res, false);

            String summary = MediaCodecOverlayReport.diagnosticSummary(renderer);
            assertTrue("Expected active custom flags in Stream Doctor: " + summary,
                    summary.contains("Custom decoder flags active: low-latency=0"));
            assertTrue("Expected skipped custom flags in Stream Doctor: " + summary,
                    summary.contains("Custom decoder flags skipped: bad entry"));

            renderer.session.recordCustomFlagsAttempt(parsed, null, true);
            String droppedSummary = MediaCodecOverlayReport.diagnosticSummary(renderer);
            assertTrue("Expected dropped custom flags in Stream Doctor: " + droppedSummary,
                    droppedSummary.contains("Custom decoder flags dropped after configure rejection: low-latency=0"));
        }
    }

    @Test
    public void canonicalSignatureReflectsEffectiveFlagsAndStaysEmptyWhenUnset() {
        assertEquals("", CustomDecoderFlags.parse("").canonicalSignature());
        assertEquals("", CustomDecoderFlags.parse("# only comment").canonicalSignature());
        String a = CustomDecoderFlags.parse("low-latency=0\noperating-rate=120").canonicalSignature();
        String b = CustomDecoderFlags.parse("low-latency = 0; operating-rate = 120 # comment").canonicalSignature();
        String c = CustomDecoderFlags.parse("low-latency=1; operating-rate=120").canonicalSignature();
        assertEquals(a, b);
        assertNotEquals(a, c);
    }

    @Test
    public void customFlagsFallbackRunsBeforeCoveringAndResetsFirstTryKeys() throws Exception {
        String source = java.nio.file.Files.readString(java.nio.file.Paths.get(
                "src/main/java/com/limelight/binding/video/MediaCodecDecoderRenderer.java")).replace("\r\n", "\n");
        int customFallback = source.indexOf("if (!newFormat && customFlagsActive) {");
        int coveringFallback = source.indexOf("if (!newFormat) {\n                if (coveringApplied) {");
        assertTrue("custom flags fallback must exist", customFallback > 0);
        assertTrue("covering fallback must exist", coveringFallback > 0);
        assertTrue("custom flags fallback must run before covering fallback", customFallback < coveringFallback);
        String customBlock = source.substring(customFallback, source.indexOf("continue;", customFallback));
        assertTrue("custom flags fallback must reset firstTryKeys to null", customBlock.contains("firstTryKeys = null;"));
        assertTrue("custom flags fallback must restart ladder from try 0", customBlock.contains("tryNumber = -1;"));
        assertTrue("custom flags fallback must mark customFlagsDropped", customBlock.contains("customFlagsDropped = true;"));

        // Verify recordTryKeys with a fresh firstTryKeys=null does not pollute lowLatencyKeysDropped
        // with keys from the rejected custom-flags attempt.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.customDecoderFlags = "low-latency=0\noperating-rate=999";
            MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs,
                    null, 0, false, false, "", null);
            Map<String, List<String>> vendorCache =
                    ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
            vendorCache.put("c2.test.hevc.decoder", Collections.emptyList());
            android.media.MediaCodecInfo.CodecCapabilities caps =
                    org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                            .setMediaFormat(MediaFormat.createVideoFormat("video/hevc", 1920, 1080))
                            .setProfileLevels(new android.media.MediaCodecInfo.CodecProfileLevel[0])
                            .setColorFormats(new int[0])
                            .build();
            android.media.MediaCodecInfo fakeInfo = org.robolectric.shadows.MediaCodecInfoBuilder.newBuilder()
                    .setName("c2.test.hevc.decoder")
                    .setIsHardwareAccelerated(true)
                    .setCapabilities(caps)
                    .build();

            CustomDecoderFlags flags = renderer.session.prepareCustomDecoderFlags();
            MediaFormat customTry = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
            flags.apply(customTry);
            List<String> firstTry = renderer.session.recordTryKeys(
                    customTry, fakeInfo, "video/hevc", 0, false, null, flags);
            assertTrue(firstTry.contains("low-latency=0"));
            assertTrue(firstTry.contains("operating-rate=999"));

            // Fallback pass resets firstTryKeys to null and tries built-in format without custom flags.
            MediaFormat fallbackTry = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
            fallbackTry.setInteger(MediaFormat.KEY_LOW_LATENCY, 1);
            fallbackTry.setInteger(MediaFormat.KEY_PRIORITY, 0);
            renderer.session.recordCustomFlagsAttempt(flags, null, true);
            renderer.session.recordTryKeys(
                    fallbackTry, fakeInfo, "video/hevc", 0, false, null, CustomDecoderFlags.empty());
            assertTrue("lowLatencyKeysDropped must stay empty after clean fallback pass, got: "
                    + renderer.session.lowLatencyKeysDropped, renderer.session.lowLatencyKeysDropped.isEmpty());
            assertEquals(Arrays.asList("low-latency=0", "operating-rate=999"),
                    renderer.session.customDecoderFlagsDropped);
        }
    }
}
