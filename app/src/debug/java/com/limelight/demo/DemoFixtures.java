package com.limelight.demo;

import android.content.Context;
import android.preference.PreferenceManager;
import android.view.WindowManager;

import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.computers.HostCapabilityCache;
import com.limelight.grid.assets.ArtMemory;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.utils.CacheHelper;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * Scripted host, app-list, and box-art fixtures used by offline demo activities for UI review
 * and screenshot capture.
 */
public final class DemoFixtures {
    /** "--ez small false" on the launcher shows the large library tiles; "--ez roles true" adds the view-only and input-only tiles. */
    public static boolean smallTiles = true;
    public static boolean roleTiles;
    /** No game has box art: the generated tile at every size. */
    public static boolean noArt;
    public static final String PC_UUID = "d3e00000-0000-4000-8000-000000000001";
    public static final String[] TITLES = {"Desktop", "Racing Game", "Open World", "Space Sim",
            "Puzzle Night", "Retro Arcade", "Strategy", "Music Studio", "Ocean Explorer", "Skybound"};
    /** Living-room PC runs the app's own version, so no picture offers an update. */
    public static final String HOST_VERSION = com.limelight.BuildConfig.VERSION_NAME;
    // Living-room PC's host: a Rubylight with every permission, so the stream menu and the PC settings
    // show their full layouts. It has no PyroWave, and nothing here is ever sent to or read from a host.
    private static final String HOST = "{\"v\":1,\"gameStream\":false,\"sunshineVersion\":true,\"paired\":true," +
            "\"rustHostVersion\":\"" + HOST_VERSION + "\",\"permission\":4294967295,\"serverCommands\":1,\"frameLimiter\":true," +
            "\"virtualDisplayCapable\":true,\"pyroWaveFields\":false,\"pyroWaveProbeBytes\":0,\"pyroWaveCodecs\":0," +
            "\"encoderBitrate\":true,\"hardwareMetricsVersion\":1,\"networkPathVersion\":0," +
            "\"controllerPreparation\":true,\"currentGameUuid\":true}";
    // "--es host sunshine": a plain Sunshine without device permissions or Vibepollo's extensions, so it
    // lists no Input-only tile and a game's menu shows Input-only on any PC, which this turns on.
    private static final String SUNSHINE_HOST = "{\"v\":1,\"gameStream\":false,\"sunshineVersion\":true,\"paired\":true," +
            "\"virtualDisplayCapable\":false,\"pyroWaveFields\":false,\"pyroWaveProbeBytes\":0,\"pyroWaveCodecs\":0}";
    static boolean sunshineHost;
    // "--es host native": Living-room PC also has the native API, which Home and the game detail need.
    static boolean nativeApiHost;
    /** Gives the unpaired Studio PC an address (a documentation address, nothing answers) so Pair shows its PIN. */
    static boolean studioAddress;

    public static HostCapabilities hostCapabilities() {
        String json = sunshineHost ? SUNSHINE_HOST : nativeApiHost ? HOST.replace("{\"v\":1,", "{\"v\":1,\"nativeApiVersion\":1,") : HOST;
        return HostCapabilities.fromJson(json);
    }

    /** What Living-room PC's host reports, on any ComputerDetails. */
    public static void describeHost(ComputerDetails host) {
        host.caps = hostCapabilities();
        if (sunshineHost) {
            host.permission = -1;
            host.serverCommands.clear();
            host.encoderBitrateSupported = false;
            return;
        }
        host.permission = 0xFFFFFFFFL;
        if (!host.serverCommands.contains("Sleep")) host.serverCommands.add("Sleep");
        host.encoderBitrateSupported = true;
    }

    /** "--ez fourth true": one more PC, online and paired with nothing running, so the PCs page shows all its states. */
    public static boolean fourthPc;
    /** "--ez nopcs true": first run, no PC known yet. */
    public static boolean noPcs;
    /** "--ez found true": first run, one PC found and not paired yet. */
    public static boolean found;

    public static List<ComputerDetails> computers() {
        List<ComputerDetails> computers = new ArrayList<>();
        if (noPcs) return computers;
        String[] names = fourthPc ? new String[] {"Living-room PC", "Studio PC", "Laptop", "Office PC"} : new String[] {"Living-room PC", "Studio PC", "Laptop"};
        for (int i = 0; i < names.length; i++) {
            ComputerDetails pc = new ComputerDetails();
            pc.uuid = "d3e00000-0000-4000-8000-00000000000" + (i + 1);
            pc.name = names[i];
            pc.state = i == 2 ? ComputerDetails.State.OFFLINE : ComputerDetails.State.ONLINE;
            pc.pairState = i == 1 ? PairState.NOT_PAIRED : PairState.PAIRED;
            pc.macAddress = "02:00:00:00:00:0" + (i + 1);
            if (i == 1 && (studioAddress || found)) pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.20", 47989);
            pc.runningGameId = i == 0 ? 2 : 0;
            // The offline Laptop has no saved library: Home would repeat every game, without covers.
            pc.rawAppList = i == 2 ? null : noApps ? "<root status_code=\"200\"></root>" : appList();
            if (i == 0) describeHost(pc);
            if (!found || i == 1) computers.add(pc);
        }
        return computers;
    }

    /** "--ez noapps true": PCs that list nothing. */
    public static boolean noApps;
    /** "--ei apps 5": PCs that list only the first so many games, as most do before anybody adds one; "--ei apps 90": a long library. */
    public static int apps = TITLES.length;

    public static String appList() {
        StringBuilder xml = new StringBuilder("<root status_code=\"200\">");
        for (int i = 0; i < apps; i++) {
            xml.append("<App><AppTitle>").append(TITLES[i % TITLES.length])
                    .append(i < TITLES.length ? "" : " " + (i / TITLES.length + 1)).append("</AppTitle><ID>")
                    .append(i + 1).append("</ID><IsHdrSupported>1</IsHdrSupported></App>");
        }
        if (roleTiles) {
            xml.append("<App><AppTitle>Remote Monitor</AppTitle><ID>2147483605</ID></App>")
                    .append("<App><AppTitle>Remote Input</AppTitle><ID>2147483606</ID></App>");
        }
        return xml.append("</root>").toString();
    }

    public static void prepare(Context context) throws IOException {
        context.getSharedPreferences("FirstRun", 0).edit().putBoolean("pairing_guide_shown", true).apply();
        WindowManager windows = (WindowManager) context.getSystemService(Context.WINDOW_SERVICE);
        int fps = DisplayFrameRatePolicy.streamFrameRate(DisplayFrameRatePolicy.maxRefreshRate(windows.getDefaultDisplay()));
        PreferenceManager.getDefaultSharedPreferences(context).edit()
                .putString("list_resolution", "1920x1080").putString("list_fps", Integer.toString(fps))
                .putInt("seekbar_bitrate_kbps", 40000).putString("video_format", "auto")
                .putString("frame_pacing", "balanced").putString("upscaling_mode", "fsr1")
                .putBoolean("checkbox_vrr", true).putBoolean("checkbox_real_vrr", true).putBoolean("checkbox_enable_hdr", false)
                .putBoolean("checkbox_drop_late_frames", false).putBoolean("checkbox_reduce_refresh_rate", false)
                .putBoolean("checkbox_codec_performance", true)
                .putBoolean("checkbox_small_icon_mode", smallTiles)
                .putBoolean("checkbox_enable_pip", true).putBoolean("checkbox_show_onscreen_controls", true)
                .putBoolean("checkbox_enable_perf_overlay", true)
                .putBoolean("checkbox_usb_dualsense", true).putBoolean("checkbox_usb_dualsense_haptics", true)
                .putBoolean("checkbox_input_only_any_host", sunshineHost).apply();
        // As if Living-room PC had answered before: its PC settings know the host from the first frame.
        HostCapabilityCache.save(context, PC_UUID, hostCapabilities());
        try (OutputStream output = CacheHelper.openCacheFileForOutput(context.getCacheDir(), "applist", PC_UUID)) {
            output.write(appList().getBytes(StandardCharsets.UTF_8));
        }
        // Every game of the native library has its own cover, which carries its title. A JPEG under the
        // cache's .png name: the box art loader reads whatever format the file holds.
        if (noArt) ArtMemory.trim(android.content.ComponentCallbacks2.TRIM_MEMORY_BACKGROUND);
        for (int i = 0; i < DemoConsole.LIBRARY.length; i++) {
            NvApp app = new NvApp(DemoConsole.LIBRARY[i][0], i + 1, true);
            if (noArt) {
                // An earlier start of the demo may have left it.
                CacheHelper.deleteCacheFile(context.getCacheDir(), "boxart", PC_UUID, app.getAssetCacheKey() + ".png");
                continue;
            }
            try (InputStream input = context.getAssets().open("demo/art/" + (i + 1) + ".jpg");
                 OutputStream output = CacheHelper.openCacheFileForOutput(context.getCacheDir(),
                         "boxart", PC_UUID, app.getAssetCacheKey() + ".png")) {
                byte[] buffer = new byte[8192];
                for (int count; (count = input.read(buffer)) != -1;) output.write(buffer, 0, count);
            }
        }
        // Wide art where HeroArtLoader looks before it asks a PC, for the games DemoConsole says have some.
        for (int id : DemoConsole.WIDE) {
            NvApp app = new NvApp(DemoConsole.LIBRARY[id - 1][0], id, true);
            String name = app.getAssetCacheKey() + "_" + Integer.toHexString(DemoConsole.wideArt(id).hashCode()) + ".img";
            if (noArt) {
                CacheHelper.deleteCacheFile(context.getCacheDir(), "heroart", PC_UUID, name);
                continue;
            }
            try (InputStream input = context.getAssets().open("demo/wide/" + id + ".jpg");
                 OutputStream output = CacheHelper.openCacheFileForOutput(context.getCacheDir(), "heroart", PC_UUID, name)) {
                byte[] buffer = new byte[8192];
                for (int count; (count = input.read(buffer)) != -1;) output.write(buffer, 0, count);
            }
        }
        // A big library repeats the covers, each game with a file of its own; written once, a start reads what is there.
        for (int i = 0; i < DemoConsole.more && !noArt; i++) {
            NvApp app = new NvApp(DemoConsole.moreTitle(i), DemoConsole.MORE_ID + i, true);
            if (CacheHelper.cacheFileExists(context.getCacheDir(), "boxart", PC_UUID, app.getAssetCacheKey() + ".png")) continue;
            try (InputStream input = context.getAssets().open("demo/art/" + (i % DemoConsole.LIBRARY.length + 1) + ".jpg");
                 OutputStream output = CacheHelper.openCacheFileForOutput(context.getCacheDir(),
                         "boxart", PC_UUID, app.getAssetCacheKey() + ".png")) {
                byte[] buffer = new byte[8192];
                for (int count; (count = input.read(buffer)) != -1;) output.write(buffer, 0, count);
            }
        }
    }
}
