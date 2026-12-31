package com.limelight.nvstream;

import android.app.Application;
import android.media.AudioAttributes;
import android.media.AudioFormat;

import com.limelight.R;
import com.limelight.nvstream.NvConnectionHapticsFlagTest.CapturingBridge;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.jni.MoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowAudioTrack;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {NvConnectionRecoveryTest.FakeHost.class, NvConnectionHapticsFlagTest.CapturingBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class NvConnectionHostNoticeTest {
    private static final String SUNSHINE = TestHosts.serverInfo("sunshine-serverinfo.xml");
    // The same PC after installing a host with a virtual display.
    private static final String WITH_DISPLAY = SUNSHINE.replace("</root>",
            "<Permission>4294967295</Permission><VirtualDisplayCapable>true</VirtualDisplayCapable></root>");

    private static NvConnection lastConnection;
    // What the stream's configuration says about packed 4:4:4 (Game's per-session choice).
    private static boolean sessionPacked;
    // Whether Sharper colored text is Automatic for the stream (GameConnection sets it with packed).
    private static boolean sessionSharpColor;
    // What the launch told the renderer about the PC's packed modes, null when it said nothing.
    private static Integer hostPackedModesSeen;
    // Why the launch told the renderer there is no 4:4:4, null when there is or nobody asked.
    private static String without444Seen;
    // The HDR format the renderer picks, and the formats its capabilities were asked for.
    private static int pickedHdrFormat;
    private static final List<Integer> capabilityFormats = Collections.synchronizedList(new ArrayList<>());
    private static final List<Integer> capabilityHdrFormats = Collections.synchronizedList(new ArrayList<>());
    private static final int RFI_FROM_THE_FAKE = MoonBridge.CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC;
    // The packed modes the fake device verified, and each failed stage with its error code.
    private static int devicePackedModes = 0b1111;
    private static final List<String> failedStages = Collections.synchronizedList(new ArrayList<>());

    private static int negotiatedFormats() {
        ConnectionContext context = ReflectionHelpers.getField(lastConnection, "context");
        return context.negotiatedVideoFormats;
    }

    private static List<String> stream(String serverInfo, boolean virtualDisplay) throws Exception {
        return stream(serverInfo, virtualDisplay, MoonBridge.VIDEO_FORMAT_H264, false);
    }

    private static List<String> stream(String serverInfo, boolean virtualDisplay, int formats, boolean sdr10)
            throws Exception {
        return stream(serverInfo, virtualDisplay, formats, sdr10, null);
    }

    private static List<String> stream(String serverInfo, boolean virtualDisplay, int formats, boolean sdr10,
                                       String packedHdrDrop) throws Exception {
        NvConnectionRecoveryTest.FakeHost.initial = serverInfo;
        NvConnectionRecoveryTest.FakeHost.resumeFailure = null;
        NvConnectionRecoveryTest.FakeHost.resumeResult = true;
        NvConnectionRecoveryTest.FakeHost.requests.clear();
        NvApp app = new NvApp("Game", 73, false);
        NvConnection connection = new NvConnection(RuntimeEnvironment.getApplication(),
                new ComputerDetails.AddressTuple("192.0.2.1", 47989), 47984, "device",
                new StreamConfiguration.Builder().setApp(app).setResolution(1280, 720).setRefreshRate(60)
                        .setVirtualDisplay(virtualDisplay, 100)
                        .setSupportedVideoFormats(formats).setSdr10Bit(sdr10).setPacked444(sessionPacked)
                        .setSharpColor(sessionSharpColor, false).build(),
                ConnectionStartup.crypto(), null);
        List<String> messages = Collections.synchronizedList(new ArrayList<>());
        NvConnectionListener listener = (NvConnectionListener) Proxy.newProxyInstance(
                NvConnectionListener.class.getClassLoader(), new Class<?>[] {NvConnectionListener.class},
                (proxy, method, args) -> {
                    if (method.getName().equals("displayTransientMessage")
                            || method.getName().equals("fullColorLost")
                            || method.getName().equals("audioPassthroughFallback")) messages.add((String) args[0]);
                    if (method.getName().equals("stageFailed")) failedStages.add(args[0] + ":" + args[2]);
                    return null;
                });
        failedStages.clear();
        lastConnection = connection;
        hostPackedModesSeen = null;
        capabilityFormats.clear();
        capabilityHdrFormats.clear();
        without444Seen = "not said";
        connection.start(null, new VideoDecoderRenderer() {
            @Override public void setHostPacked444Modes(int modes) { hostPackedModesSeen = modes; }
            @Override public void setWithout444(String why) { without444Seen = why; }
            @Override public int preparePacked444Modes(int formats, int width, int height, int fps) {
                return devicePackedModes;
            }
            @Override public int pickHdrFormat(int hostHdrFormats, int videoFormats, boolean packed444,
                                               boolean frameWarpListed) {
                return pickedHdrFormat;
            }
            @Override public int videoFormatsForHdrFormat(int hdrFormat, int videoFormats) {
                return com.limelight.binding.video.HdrFormatPolicy.videoFormats(hdrFormat, videoFormats, true);
            }
            @Override public int getCapabilities(int negotiatedFormat) {
                capabilityFormats.add(negotiatedFormat);
                return 0;
            }
            @Override public int getCapabilities(int negotiatedFormat, int hdrFormat) {
                capabilityHdrFormats.add(hdrFormat);
                return getCapabilities(negotiatedFormat) | RFI_FROM_THE_FAKE;
            }
            @Override public int setup(int format, int width, int height, int rate) { return -1; }
            @Override public void start() {}
            @Override public void stop() {}
            @Override public void cleanup() {}
            @Override public int getCapabilities() { return 0; }
            @Override public String packedHdrDropReason() { return packedHdrDrop; }
            @Override public void setHdrMode(boolean enabled, byte[] metadata) {}
            @Override public int submitDecodeUnit(byte[] data, int length, int type, int frame, int frameType,
                    char latency, long received, long queued, long receivedNs, long presentationUs) { return 0; }
        }, listener);
        Thread worker = ConnectionStartup.await(connection);
        assertFalse("Connection startup did not finish", worker.isAlive());
        return messages;
    }

    @Test
    public void aPcWithoutAVirtualDisplayIsToldOnceNotEveryStream() throws Exception {
        String unavailable = RuntimeEnvironment.getApplication().getString(R.string.startup_virtual_display_unavailable);
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false));
        assertEquals(Collections.singletonList(unavailable), stream(SUNSHINE, true));
        assertEquals(Collections.emptyList(), stream(SUNSHINE, true));
        assertEquals(Collections.emptyList(), stream(SUNSHINE, true));
        // Gaining a virtual display re-arms the notice, so losing it again is reported.
        assertEquals(Collections.emptyList(), stream(WITH_DISPLAY, true));
        assertEquals(Collections.singletonList(unavailable), stream(SUNSHINE, true));
    }

    @Test
    public void tenBitSdrNeverAsksForHdrAndAPcThatStaysAt8BitIsToldOnce() throws Exception {
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        String notAccepted = RuntimeEnvironment.getApplication().getString(R.string.startup_sdr10_not_accepted);
        String hdrUnavailable = RuntimeEnvironment.getApplication().getString(R.string.startup_hdr_unavailable);
        // The PC takes 10-bit: no message, and the launch is not an HDR launch but says hdrMode=0.
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, true));
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastHdr);
        assertTrue(NvConnectionRecoveryTest.FakeHost.lastQuery, hdrMode(NvConnectionRecoveryTest.FakeHost.lastQuery, "0"));
        // The same offer as HDR does ask for it.
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, false));
        assertTrue(NvConnectionRecoveryTest.FakeHost.lastHdr);
        assertTrue(hdrMode(NvConnectionRecoveryTest.FakeHost.lastQuery, "1"));
        // A PC with no 10-bit codec streams 8-bit: said once, as 10-bit and not as HDR.
        String eightBit = SUNSHINE.replace("<ServerCodecModeSupport>197377", "<ServerCodecModeSupport>257");
        assertEquals(Collections.singletonList(notAccepted), stream(eightBit, false, offered, true));
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastHdr);
        // ...and a plain 8-bit stream sends no hdrMode at all, as before.
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastQuery, NvConnectionRecoveryTest.FakeHost.lastQuery.contains("hdrMode"));
        assertEquals(Collections.emptyList(), stream(eightBit, false, offered, true));
        // Gaining 10-bit re-arms the notice.
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, true));
        assertEquals(Collections.singletonList(notAccepted), stream(eightBit, false, offered, true));
        assertNotEquals(notAccepted, hdrUnavailable);
    }

    @Test
    public void theNativeStreamAsksForPackedChromaFromTheSessionNotTheSavedSetting() throws Exception {
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(
                RuntimeEnvironment.getApplication());
        try {
            for (boolean saved : new boolean[] {true, false}) {
                assertTrue(prefs.edit().putBoolean("experimental_packed_444", saved).commit());
                // A session reconnected without packed chroma: the saved setting is still on, the stream is not.
                sessionPacked = false;
                stream(SUNSHINE, false);
                assertEquals("saved " + saved, Boolean.FALSE,
                        ReflectionHelpers.getStaticField(MoonBridge.class, "packed444Requested"));
                // And a session that uses it asks for it whatever the saved setting says.
                sessionPacked = true;
                stream(SUNSHINE, false);
                assertEquals("saved " + saved, Boolean.TRUE,
                        ReflectionHelpers.getStaticField(MoonBridge.class, "packed444Requested"));
            }
        } finally {
            sessionPacked = false;
        }
    }

    @Test
    public void packedHdrDropHasItsOwnNoticeAndDoesNotHideTheGenericHdrOne() throws Exception {
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        String hdrUnavailable = RuntimeEnvironment.getApplication().getString(R.string.startup_hdr_unavailable);
        String eightBit = SUNSHINE.replace("<ServerCodecModeSupport>197377", "<ServerCodecModeSupport>257");
        String reason = "the GPU offers no 10-bit output";
        // The PC-side notice having been shown does not swallow the packed one...
        assertEquals(Collections.singletonList(hdrUnavailable), stream(eightBit, false, offered, false));
        List<String> packed = stream(SUNSHINE, false, offered, false, reason);
        assertEquals(1, packed.size());
        // The reason stays in the log; the notice is Sharper colored text's own, translated.
        assertEquals(RuntimeEnvironment.getApplication().getString(R.string.sharp_color_hdr_dropped), packed.get(0));
        // ...each is said once, not on every stream...
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, false, reason));
        assertEquals(Collections.emptyList(), stream(eightBit, false, offered, false));
        // ...and HDR working again re-arms both.
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, false));
        assertEquals(1, stream(SUNSHINE, false, offered, false, reason).size());
        assertEquals(Collections.singletonList(hdrUnavailable), stream(eightBit, false, offered, false));
    }

    @Test
    public void aPcWithoutTenBitPackedModesIsSaidOnceAfterTheHandshake() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        String uuid = "packed-after-start-host";
        String reason = "host doesn't offer 10-bit full chroma";
        List<String> messages = new ArrayList<>();
        NvConnectionListener listener = (NvConnectionListener) Proxy.newProxyInstance(
                NvConnectionListener.class.getClassLoader(), new Class<?>[] {NvConnectionListener.class},
                (proxy, method, args) -> {
                    if (method.getName().equals("displayTransientMessage")) messages.add((String) args[0]);
                    return null;
                });
        // The handshake fell back to 8-bit packed: named once, not on every stream.
        NvConnection.noticePackedAfterStart(app, uuid, listener, true, null, reason);
        assertEquals(1, messages.size());
        assertEquals(RuntimeEnvironment.getApplication().getString(R.string.sharp_color_hdr_dropped), messages.get(0));
        NvConnection.noticePackedAfterStart(app, uuid, listener, true, null, reason);
        assertEquals(1, messages.size());
        // A stream that never asked for HDR says nothing; the launch's own reason is not said twice.
        NvConnection.noticePackedAfterStart(app, uuid, listener, false, null, null);
        NvConnection.noticePackedAfterStart(app, uuid, listener, true, "the display has no HDR10", "the display has no HDR10");
        assertEquals(1, messages.size());
        // A packed stream that kept 10-bit re-arms it.
        NvConnection.noticePackedAfterStart(app, uuid, listener, true, null, null);
        NvConnection.noticePackedAfterStart(app, uuid, listener, true, null, reason);
        assertEquals(2, messages.size());

        // The launch of a packed stream asking for HDR does not re-arm it: only the handshake knows.
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        String launchReason = "the GPU offers no 10-bit output";
        try {
            sessionPacked = true;
            assertEquals(1, stream(SUNSHINE, false, offered, false, launchReason).size());
            assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, false));
            assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, false, launchReason));
        } finally {
            sessionPacked = false;
        }
    }

    @Test
    public void nativeFullChromaWinsOver10BitSdrOnlyWithAPcThatHasIt() throws Exception {
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H264_HIGH8_444 |
                MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        String preferred = RuntimeEnvironment.getApplication().getString(R.string.stream_sdr10_unavailable,
                RuntimeEnvironment.getApplication().getString(R.string.stream_sdr10_reason_yuv444));
        String with444 = SUNSHINE.replace("<ServerCodecModeSupport>197377", "<ServerCodecModeSupport>" + (197377 | 0x40000));
        // A PC without 4:4:4 keeps 10-bit SDR, whatever the phone could do.
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, true));
        assertTrue(NvConnectionRecoveryTest.FakeHost.lastQuery, hdrMode(NvConnectionRecoveryTest.FakeHost.lastQuery, "0"));
        // A PC with both gets 4:4:4: said once, and the launch carries no hdrMode as 10-bit was not negotiated.
        assertEquals(Collections.singletonList(preferred), stream(with444, false, offered, true));
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastQuery, NvConnectionRecoveryTest.FakeHost.lastQuery.contains("hdrMode"));
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastHdr);
        assertEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_MASK_10BIT);
        assertNotEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_H264_HIGH8_444);
        assertEquals(Collections.emptyList(), stream(with444, false, offered, true));
        // HDR is not touched: the same offer for an HDR stream keeps its 10-bit formats.
        assertEquals(Collections.emptyList(), stream(with444, false, offered, false));
        assertTrue(NvConnectionRecoveryTest.FakeHost.lastHdr);
        // 10-bit working again re-arms the notice.
        assertEquals(Collections.emptyList(), stream(SUNSHINE, false, offered, true));
        assertEquals(Collections.singletonList(preferred), stream(with444, false, offered, true));
    }

    @Test
    public void fullChromaInOneCodecAnd10BitInAnotherStillGoesToFullChroma() throws Exception {
        // HEVC has 4:4:4 but no Main10 and AV1 has Main10: negotiating with the 10-bit bits in would drop
        // HEVC and its 4:4:4 format, so the choice is made without them.
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_REXT8_444 |
                MoonBridge.VIDEO_FORMAT_AV1_MAIN8 | MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
        String preferred = RuntimeEnvironment.getApplication().getString(R.string.stream_sdr10_unavailable,
                RuntimeEnvironment.getApplication().getString(R.string.stream_sdr10_reason_yuv444));
        String host = SUNSHINE.replace("<ServerCodecModeSupport>197377", "<ServerCodecModeSupport>" + (197377 | 0x80000));
        assertEquals(Collections.singletonList(preferred), stream(host, false, offered, true));
        assertEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_MASK_10BIT);
        assertNotEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_H265_REXT8_444);
        assertFalse(NvConnectionRecoveryTest.FakeHost.lastQuery, NvConnectionRecoveryTest.FakeHost.lastQuery.contains("hdrMode"));
        // Without the setting the 10-bit AV1 format is negotiated as before.
        stream(host, false, offered, false);
        assertNotEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_AV1_MAIN10);
    }

    @Test
    public void dolbyVisionOnTheAutomaticCodecStreamsHevcWithItsCapabilities() throws Exception {
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10 |
                MoonBridge.VIDEO_FORMAT_AV1_MAIN8 | MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
        try {
            // HDR10: AV1 stays, as before.
            stream(SUNSHINE, false, offered, false);
            assertNotEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_AV1_MAIN10);
            assertEquals(1, capabilityFormats.size());
            // Dolby Vision rides on HEVC Main10 only: AV1 goes, and the HEVC decoder sets the capabilities.
            pickedHdrFormat = com.limelight.binding.video.HdrFormatPolicy.DV_81;
            stream(SUNSHINE, false, offered, false);
            assertEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_MASK_AV1);
            assertNotEquals(0, negotiatedFormats() & MoonBridge.VIDEO_FORMAT_H265_MAIN10);
            assertEquals(Collections.singletonList(negotiatedFormats()), capabilityFormats);
        } finally {
            pickedHdrFormat = 0;
        }
    }

    // A Dolby Vision decoder can give up RFI for its own stream only if the capabilities know what was picked.
    @Test
    public void theCapabilitiesAreAskedOnceTheHdrFormatIsPicked() throws Exception {
        int offered = MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        try {
            stream(SUNSHINE, false, offered, false);
            assertEquals(Collections.singletonList(0), capabilityHdrFormats);
            pickedHdrFormat = com.limelight.binding.video.HdrFormatPolicy.DV_81;
            stream(SUNSHINE, false, offered, false);
            assertEquals(Collections.singletonList(pickedHdrFormat), capabilityHdrFormats);
            ConnectionContext context = ReflectionHelpers.getField(lastConnection, "context");
            assertEquals("what was asked is what the launch declares", RFI_FROM_THE_FAKE, context.videoCapabilities);
        } finally {
            pickedHdrFormat = 0;
        }
    }

    private static boolean hdrMode(String query, String value) {
        return query.contains("&hdrMode=" + value + "&") || query.endsWith("&hdrMode=" + value);
    }

    @Test
    public void aPackedLaunchKnowsThePcsModesFromServerinfoElseItsLastDescribe() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        String uuid = "3c0e9b6e-6d8b-4a43-9c2e-5f1d1a2b3c4d";
        String withModes = SUNSHINE.replace("</root>", "<Packed444Modes>1</Packed444Modes></root>");
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265 | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        try {
            com.limelight.computers.HostPackedModes.store(app, uuid, 0);
            sessionPacked = true;
            // Nothing known: the renderer keeps today's behaviour.
            stream(SUNSHINE, false, offered, false);
            assertEquals(Integer.valueOf(-1), hostPackedModesSeen);
            // The last DESCRIBE, when serverinfo does not say...
            com.limelight.computers.HostPackedModes.store(app, uuid, 0b1111);
            stream(SUNSHINE, false, offered, false);
            assertEquals(Integer.valueOf(0b1111), hostPackedModesSeen);
            // ...and serverinfo over it when it does.
            stream(withModes, false, offered, false);
            assertEquals(Integer.valueOf(0b0001), hostPackedModesSeen);
            // A session without packed chroma does not ask.
            sessionPacked = false;
            stream(withModes, false, offered, false);
            assertNull(hostPackedModesSeen);
        } finally {
            sessionPacked = false;
            com.limelight.computers.HostPackedModes.store(app, uuid, 0);
        }

        ComputerDetails details = new ComputerDetails();
        details.uuid = "packed-modes-host";
        assertEquals(-1, NvConnection.hostPackedModesBeforeLaunch(app, details));
        com.limelight.computers.HostPackedModes.store(app, details.uuid, 0b0011);
        assertEquals(0b0011, NvConnection.hostPackedModesBeforeLaunch(app, details));
        details.packed444Modes = 0;
        assertEquals(0, NvConnection.hostPackedModesBeforeLaunch(app, details));
    }

    @Test
    public void aStartedPackedStreamRemembersTheDescribeAndARefusalForgetsIt() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        String uuid = "3c0e9b6e-6d8b-4a43-9c2e-5f1d1a2b3c4d";
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265;
        try {
            com.limelight.computers.HostPackedModes.store(app, uuid, 0);
            sessionPacked = true;
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = 0;
            NvConnectionHapticsFlagTest.CapturingBridge.hostPacked444Modes = 0b0011;
            stream(SUNSHINE, false, offered, false);
            lastConnection.stop();
            assertEquals(0b0011, com.limelight.computers.HostPackedModes.cached(app, uuid));
            // The next launch knows it before /launch.
            stream(SUNSHINE, false, offered, false);
            lastConnection.stop();
            assertEquals(Integer.valueOf(0b0011), hostPackedModesSeen);

            // Any other failure says nothing about the PC's modes.
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = -1;
            NvConnectionHapticsFlagTest.CapturingBridge.hostPacked444Modes = -1;
            stream(SUNSHINE, false, offered, false);
            assertEquals(0b0011, com.limelight.computers.HostPackedModes.cached(app, uuid));

            // A refused packed stream forgets them: the retry runs without packed chroma.
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = MoonBridge.CLIENT_ERROR_PACKED_444_REFUSED;
            stream(SUNSHINE, false, offered, false);
            assertEquals(-1, com.limelight.computers.HostPackedModes.cached(app, uuid));
        } finally {
            sessionPacked = false;
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = -1;
            NvConnectionHapticsFlagTest.CapturingBridge.hostPacked444Modes = -1;
            com.limelight.computers.HostPackedModes.store(app, uuid, 0);
            com.limelight.computers.HostPackedModes.clearRefusals(app);
        }

        // A started stream without a DESCRIBE mask (the C engine says -1) keeps what was known.
        NvConnection.rememberPackedModes(app, "remember-host", 0, 0b1000);
        assertEquals(0b1000, com.limelight.computers.HostPackedModes.cached(app, "remember-host"));
        NvConnection.rememberPackedModes(app, "remember-host", 0, -1);
        assertEquals(0b1000, com.limelight.computers.HostPackedModes.cached(app, "remember-host"));
        NvConnection.rememberPackedModes(app, "remember-host", MoonBridge.CLIENT_ERROR_PACKED_444_REFUSED, 0b1000);
        assertEquals(-1, com.limelight.computers.HostPackedModes.cached(app, "remember-host"));
    }

    private static boolean launchedOrResumed() {
        List<String> requests = NvConnectionRecoveryTest.FakeHost.requests;
        return requests.contains("launch") || requests.contains("resume");
    }

    private static ConnectionContext lastContext() {
        return ReflectionHelpers.getField(lastConnection, "context");
    }

    // Nightjar #88: full chroma that cannot run was found out only after the game was launched. Sharper
    // colored text now decides before the launch (SharpColor): a start that cannot have packed full chroma
    // starts without it and says so, and a refusal in the handshake is remembered for the next start.
    // The decision is nightjar-core's (sharp_color_contract.json); this holds what the start asks it and
    // what it does with each answer.
    @Test
    public void fullChromaThatCannotRunStartsWithoutItBeforeAnythingIsLaunched() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        String uuid = "3c0e9b6e-6d8b-4a43-9c2e-5f1d1a2b3c4d";
        String none = SUNSHINE.replace("</root>", "<Packed444Modes>0</Packed444Modes></root>");
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265;
        String pcNotice = app.getString(R.string.sharp_color_unavailable_pc);
        String deviceNotice = app.getString(R.string.sharp_color_unavailable_device);
        try {
            sessionPacked = true;
            sessionSharpColor = true;
            // A PC that says it has no packed mode starts without it: nothing ends, and the player hears why.
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = 0;
            List<String> messages = stream(none, false, offered, false);
            lastConnection.stop();
            assertTrue(launchedOrResumed());
            assertTrue(failedStages.isEmpty());
            assertFalse(lastContext().streamConfig.isPacked444());
            assertTrue(messages.contains(pcNotice));
            // The problem report gets the reason every time (#360).
            assertEquals("no 4:4:4 decoder on this device; the PC offers no packed mode", without444Seen);
            // The next stream says it too.
            assertTrue(stream(none, false, offered, false).contains(pcNotice));
            lastConnection.stop();

            // A PC that does not say is asked once this device verified its modes, and its refusal in the
            // handshake is remembered...
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = MoonBridge.CLIENT_ERROR_PACKED_444_REFUSED;
            stream(SUNSHINE, false, offered, false);
            assertTrue(launchedOrResumed());
            assertTrue(lastContext().streamConfig.isPacked444());
            assertNull(without444Seen);
            assertTrue(com.limelight.computers.HostPackedModes.refused(app, uuid));
            // ...so the next start does not ask for it only to be refused again.
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = 0;
            messages = stream(SUNSHINE, false, offered, false);
            lastConnection.stop();
            assertTrue(launchedOrResumed());
            assertTrue(failedStages.isEmpty());
            assertFalse(lastContext().streamConfig.isPacked444());
            assertTrue(messages.contains(pcNotice));
            assertEquals("no 4:4:4 decoder on this device; the PC refused packed 4:4:4 before", without444Seen);

            // Switching the setting asks the PC again, and a stream that starts with it ends the memory.
            com.limelight.computers.HostPackedModes.clearRefusals(app);
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = 0;
            NvConnectionHapticsFlagTest.CapturingBridge.hostPacked444Modes = 0b0011;
            stream(SUNSHINE, false, offered, false);
            lastConnection.stop();
            assertTrue(launchedOrResumed());
            assertTrue(failedStages.isEmpty());
            assertTrue(lastContext().streamConfig.isPacked444());
            assertFalse(com.limelight.computers.HostPackedModes.refused(app, uuid));

            // A device that verified no mode starts without it too, and says it is this device.
            devicePackedModes = 0;
            messages = stream(SUNSHINE, false, offered, false);
            lastConnection.stop();
            assertTrue(launchedOrResumed());
            assertTrue(failedStages.isEmpty());
            assertFalse(lastContext().streamConfig.isPacked444());
            assertTrue(messages.contains(deviceNotice));
            assertEquals("no 4:4:4 decoder on this device; no packed mode passed this device's check", without444Seen);

            // With the setting off nothing is asked.
            sessionPacked = false;
            sessionSharpColor = false;
            com.limelight.nvstream.jni.NightjarJni.forceUnavailableForTest(new AssertionError("asked"));
            try {
                stream(none, false, offered, false);
                lastConnection.stop();
                assertTrue(launchedOrResumed());
            } finally {
                com.limelight.nvstream.jni.NightjarJni.forceUnavailableForTest(null);
            }
        } finally {
            sessionPacked = false;
            sessionSharpColor = false;
            devicePackedModes = 0b1111;
            NvConnectionHapticsFlagTest.CapturingBridge.startResult = -1;
            NvConnectionHapticsFlagTest.CapturingBridge.hostPacked444Modes = -1;
            com.limelight.computers.HostPackedModes.store(app, uuid, 0);
            com.limelight.computers.HostPackedModes.clearRefusals(app);
        }
    }

    @Test public void opusStatsOnlyExplainPassthroughFallbackAfterSuccessfulStart() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(app);
        ShadowAudioTrack.addDirectPlaybackSupport(new AudioFormat.Builder()
                        .setSampleRate(48000).setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                        .setEncoding(AudioFormat.ENCODING_AC3).build(),
                new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build());
        try {
            assertTrue(prefs.edit().putString("list_audio_passthrough_format", "ac3").commit());
            // Native stats already describe Opus when AudioTrack setup fails.
            CapturingBridge.audioCodec = MoonBridge.AUDIO_CODEC_OPUS;
            CapturingBridge.startResult = -1;
            assertTrue(stream(SUNSHINE, false).isEmpty());
            assertEquals(Collections.singletonList("Game:-1"), failedStages);
            CapturingBridge.startResult = 0;
            String unconfirmed = app.getString(R.string.audio_passthrough_host_fallback, "AC3");
            // Automatic asked for the same single format, so it explains the fallback the same way.
            for (String format : new String[] {"ac3", "auto"}) {
                assertTrue(prefs.edit().putString("list_audio_passthrough_format", format).commit());
                List<String> messages = stream(SUNSHINE, false);
                lastConnection.stop();
                assertEquals(format, Collections.singletonList(unconfirmed), messages);
            }
            ShadowAudioTrack.clearDirectPlaybackSupportedFormats();
            List<String> messages = stream(SUNSHINE, false);
            lastConnection.stop();
            assertEquals(Collections.singletonList(app.getString(R.string.audio_passthrough_output_fallback,
                    app.getString(R.string.title_checkbox_audio_passthrough))), messages);
        } finally {
            CapturingBridge.startResult = -1;
            CapturingBridge.audioCodec = 0;
            ShadowAudioTrack.clearDirectPlaybackSupportedFormats();
            prefs.edit().remove("list_audio_passthrough_format").commit();
        }
    }

    // A start that fails without naming a failed stage left the connecting screen up for good.
    @Test
    public void aStartThatFailsWithoutAFailedStageStillTellsTheListener() throws Exception {
        NvConnectionHapticsFlagTest.CapturingBridge.startResult = -1;
        stream(SUNSHINE, false);
        assertTrue(launchedOrResumed());
        assertEquals(Collections.singletonList("Game:-1"), failedStages);
    }

    @Test
    public void theStreamOnlyTrustsPyroWaveBitsFromHostsThatShowPyroWave() throws Exception {
        stream(SUNSHINE.replace("<ServerCodecModeSupport>197377", "<ServerCodecModeSupport>" + (197377 | 0x07800000)), false);
        assertEquals(197377, NvConnectionHapticsFlagTest.CapturingBridge.serverCodecModeSupport);
        assertEquals(0, NvConnectionHapticsFlagTest.CapturingBridge.hostFeatures);
        stream(TestHosts.serverInfo("vibepollo-serverinfo.xml"), false);
        assertEquals(126026497, NvConnectionHapticsFlagTest.CapturingBridge.serverCodecModeSupport);
        assertEquals(com.limelight.nvstream.http.HostCapabilities.NATIVE_PYROWAVE_RECORDS,
                NvConnectionHapticsFlagTest.CapturingBridge.hostFeatures);
    }

    private static Object frameWarpField(String name) {
        return ReflectionHelpers.getStaticField(MoonBridge.class, name);
    }

    // A PC whose streaming app has an older Frame Warp than this Nightjar's (FrameWarpVersion without
    // FrameWarpProtocol): with the setting on, the stream does not ask for it, the user is told why each stream, and
    // the overlay names the update. A PC without Frame Warp, or the setting off, says nothing.
    @Test
    public void anOldFrameWarpPcIsNotAskedAndTheUserIsToldToUpdate() throws Exception {
        String update = RuntimeEnvironment.getApplication().getString(R.string.frame_warp_update_host);
        String oldWarp = SUNSHINE.replace("</root>", "<FrameWarpVersion>1</FrameWarpVersion></root>");
        String currentWarp = SUNSHINE.replace("</root>",
                "<FrameWarpVersion>2</FrameWarpVersion><FrameWarpProtocol>2</FrameWarpProtocol></root>");
        float[] numbers = new float[MoonBridge.FRAME_WARP_STATUS_NUMBERS];
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(
                RuntimeEnvironment.getApplication());
        try {
            assertTrue(prefs.edit().putBoolean("checkbox_frame_warp", true).commit());
            assertEquals(Collections.singletonList(update), stream(oldWarp, false));
            assertEquals(Boolean.FALSE, frameWarpField("frameWarpRequested"));
            assertEquals(MoonBridge.FRAME_WARP_UPDATE_HOST, MoonBridge.frameWarpStatus(numbers));
            assertEquals("told again on the next stream", Collections.singletonList(update), stream(oldWarp, false));
            // A PC without Frame Warp is no PC to update, and a current one is asked
            assertEquals(Collections.emptyList(), stream(SUNSHINE, false));
            assertEquals(Boolean.FALSE, frameWarpField("frameWarpRequested"));
            assertEquals(MoonBridge.FRAME_WARP_NOT_OFFERED, MoonBridge.frameWarpStatus(numbers));
            assertEquals(Collections.emptyList(), stream(currentWarp, false));
            assertEquals(Boolean.TRUE, frameWarpField("frameWarpRequested"));
            assertEquals(Boolean.FALSE, frameWarpField("frameWarpHostTooOld"));
            // With the setting off, nothing is asked or said
            assertTrue(prefs.edit().putBoolean("checkbox_frame_warp", false).commit());
            assertEquals(Collections.emptyList(), stream(oldWarp, false));
            assertEquals(Boolean.FALSE, frameWarpField("frameWarpRequested"));
            assertEquals(MoonBridge.FRAME_WARP_OFF, MoonBridge.frameWarpStatus(numbers));
        } finally {
            prefs.edit().remove("checkbox_frame_warp").commit();
            MoonBridge.requestFrameWarp(false, false, false);
        }
    }

    @Test
    public void tenBitSdrGivingWayToPackedDoesNotEmitSdr10NotAccepted() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        String packedPrecedence = app.getString(R.string.stream_sdr10_unavailable,
                app.getString(R.string.stream_sdr10_reason_packed));
        String notAccepted = app.getString(R.string.startup_sdr10_not_accepted);
        int offered = MoonBridge.VIDEO_FORMAT_H264 | MoonBridge.VIDEO_FORMAT_H265
                | MoonBridge.VIDEO_FORMAT_H265_MAIN10;
        String withPacked = SUNSHINE.replace("</root>", "<Packed444Modes>1</Packed444Modes></root>");
        try {
            sessionPacked = true;
            sessionSharpColor = true;
            List<String> first = stream(withPacked, false, offered, true);
            assertEquals(Collections.singletonList(packedPrecedence), first);
            assertFalse(first.contains(notAccepted));
            assertTrue(lastContext().streamConfig.isPacked444());
            assertFalse(lastContext().streamConfig.isSdr10Bit());
            assertFalse(NvConnectionRecoveryTest.FakeHost.lastHdr);
            // Notice latch stays claimed (not reset by a spurious sdr10_not_accepted).
            assertEquals(Collections.emptyList(), stream(withPacked, false, offered, true));
        } finally {
            sessionPacked = false;
            sessionSharpColor = false;
        }
    }
}
