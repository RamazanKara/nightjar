package com.limelight.binding.usb;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;

import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.input.haptics.UsbRumbleCompanion;
import com.limelight.binding.input.haptics.UsbWaveformCompanion;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadLocalRandom;
import java.util.concurrent.TimeUnit;
import java.util.function.IntUnaryOperator;

/**
 * Hands USB devices plugged into this device to the PC for one stream (the Rust engine's
 * forwarder does the rest). Main thread only; attaching and detaching run on their own thread.
 */
public final class UsbForwarding {
    // Not the input drivers' "com.limelight.USB_PERMISSION": their receiver would open the device too.
    static final String ACTION_PERMISSION = "com.limelight.USB_FORWARDING_PERMISSION";
    private static final int PENDING = -1;
    /** Set once somebody handed a device over by hand: Android goes on offering to remember its answer. */
    static final String USED_KEY = "used";
    /** "Automatic USB forwarding" in Settings. */
    static final String AUTO_SWITCH = "checkbox_usb_auto_forwarding";
    /** The switch before 8.3.1. */
    static final String OLD_SWITCH = "checkbox_usb_forwarding";

    /** The Rust engine's forwarder; MoonBridge outside tests. */
    interface Bridge {
        /** {@code ahead}: the launch it comes along with, whose stream it belongs to; 0 without one. */
        int attach(int fd, String path, String name, long ahead);
        /** The device of {@code requestId}, given back while the PC was locked, is open again: the id, or USB_*. */
        int resume(int requestId, int fd, String path);
        boolean detach(int requestId);
        /** That launch ended. Nothing happens once its stream took over. */
        void endAhead(long ahead);
        String list();
        void setListener(Runnable listener);
    }

    /** An open device; a UsbDeviceConnection outside tests. */
    interface Connection {
        int fd();
        void close();
    }

    interface Opener {
        /** Null when Android does not open it. */
        Connection open(UsbDevice device);
    }

    /** Where the user reads what happened. */
    public interface Messages {
        void show(CharSequence text);
    }

    /** Releases any local in-process USB driver holding {@code device} before USB forwarding opens it. */
    public interface DeviceReleaser {
        void release(UsbDevice device);
    }

    /** One entry of usbList(), as the Rust engine's usb.rs list_json writes it. */
    static final class Attachment {
        final int requestId;
        final String name;
        /**
         * asking, waiting (the PC is locked and the device works here), ready (the PC takes it now and it has to be
         * opened again), opening, attached or ended.
         */
        final String phase;
        /** Once ended: attached, detached, refused or failed, the host's reason, and what failed here. */
        final String state, reason, error;

        Attachment(int requestId, String name, String phase, String state, String reason, String error) {
            this.requestId = requestId;
            this.name = name;
            this.phase = phase;
            this.state = state;
            this.reason = reason;
            this.error = error;
        }

        boolean ended() {
            return "ended".equals(phase);
        }

        /** Changes whenever there is something new to say about it. */
        String key() {
            return phase + "/" + state + "/" + reason + "/" + error;
        }

        static List<Attachment> parseList(String json) throws JSONException {
            JSONArray array = new JSONArray(json);
            List<Attachment> list = new ArrayList<>(array.length());
            for (int i = 0; i < array.length(); i++) {
                JSONObject entry = array.getJSONObject(i);
                list.add(new Attachment(entry.getInt("requestId"), entry.getString("name"), entry.getString("phase"),
                        entry.optString("state", null), entry.optString("reason", null), entry.optString("error", null)));
            }
            return list;
        }
    }

    private static final class Forwarded {
        final UsbDevice device;
        final String name;
        volatile Connection connection;
        int requestId = PENDING;
        // Until usbAttach or usbResume returns: the engine may not have copied the descriptor yet.
        boolean attaching = true;
        // The PC is locked: until somebody signs in there, the device works here like any other.
        volatile boolean givenBack;
        String announced = "";
        /** As the engine's list names it; null until it lists it. */
        String phase;

        Forwarded(UsbDevice device, String name) {
            this.device = device;
            this.name = name;
        }
    }

    private static final java.util.concurrent.CopyOnWriteArraySet<UsbForwarding> activeInstances =
            new java.util.concurrent.CopyOnWriteArraySet<>();

    private final Context context;
    private final UsbManager usbManager;
    private final PreferenceConfiguration prefConfig;
    private final Bridge bridge;
    private final Opener opener;
    private final ExecutorService worker;
    private final Messages messages;
    private DeviceReleaser deviceReleaser = device -> {
        UsbDriverService.releaseActiveDevice(device);
        UsbWaveformCompanion.releaseActiveDevice(device);
        UsbRumbleCompanion.releaseActiveDevice(device);
    };
    private Runnable onInputTaken = () -> { };
    private Runnable heldInput = () -> { };
    long releaseWaitMs = 4000L;
    private final Handler main = new Handler(Looper.getMainLooper());
    // By usbfs path, while it is forwarded or being attached.
    private final Map<String, Forwarded> forwarded = Collections.synchronizedMap(new LinkedHashMap<>());
    private final Set<String> asking = Collections.synchronizedSet(new HashSet<>());
    private final UsbAnswers answers;
    /** By usbfs path, the answer that counts once Android lets the app have the device. */
    private final Map<String, Runnable> wanted = new HashMap<>();
    /** By usbfs path, why a device that was to go to the PC did not, until it is tried again or unplugged. */
    private final Map<String, String> failed = new HashMap<>();
    /** By usbfs path, whose request got no answer from the PC: it is asked once more, over the stream. */
    private final Set<String> unanswered = new HashSet<>();
    private boolean streaming;
    private Runnable changed = () -> { };
    private volatile boolean started;
    private volatile boolean stopped;
    // Once the PC is known to take USB devices: who comes along is attached as it is plugged in.
    private volatile boolean autoActive;
    /** The launch that devices come along with; 0 without one. */
    private volatile long launch;

    private final BroadcastReceiver receiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            UsbDevice device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE);
            if (device == null || stopped) return;
            if (UsbManager.ACTION_USB_DEVICE_DETACHED.equals(intent.getAction())) {
                unplugged(device);
            } else if (UsbManager.ACTION_USB_DEVICE_ATTACHED.equals(intent.getAction())) {
                if (autoActive && forwardable(device)) bring(device);
                changed.run();
            } else if (ACTION_PERMISSION.equals(intent.getAction()) && asking.remove(device.getDeviceName())) {
                if (intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) {
                    open(device);
                } else {
                    wanted.remove(device.getDeviceName());
                    answers.android(autoKey(device), false);
                    returned(device);
                    failed.put(device.getDeviceName(), context.getString(R.string.usb_android_refused));
                    say(R.string.usb_forwarding_permission_denied, name(device));
                }
                changed.run();
            }
        }
    };

    public UsbForwarding(Context context, PreferenceConfiguration prefConfig, NvConnection conn, Messages messages) {
        this(context, (UsbManager) context.getSystemService(Context.USB_SERVICE), prefConfig, new Bridge() {
            @Override public int attach(int fd, String path, String name, long ahead) {
                return conn == null ? MoonBridge.USB_NO_STREAM
                        : MoonBridge.usbAttach(fd, path, name, conn.hostEndpoint(), ahead);
            }
            @Override public void endAhead(long ahead) {
                MoonBridge.usbEndAhead(ahead);
            }
            @Override public int resume(int requestId, int fd, String path) {
                return MoonBridge.usbResume(requestId, fd, path);
            }
            @Override public boolean detach(int requestId) {
                return MoonBridge.usbDetach(requestId);
            }
            @Override public String list() {
                return MoonBridge.usbList();
            }
            @Override public void setListener(Runnable listener) {
                MoonBridge.setUsbListener(listener);
            }
        }, null, Executors.newSingleThreadExecutor(), messages);
    }

    UsbForwarding(Context context, UsbManager usbManager, PreferenceConfiguration prefConfig, Bridge bridge,
                  Opener opener, ExecutorService worker, Messages messages) {
        this.context = context;
        this.usbManager = usbManager;
        this.prefConfig = prefConfig;
        this.bridge = bridge;
        this.opener = opener != null ? opener : this::openConnection;
        this.worker = worker;
        this.messages = messages;
        this.answers = new UsbAnswers(context);
        syncPersistentPermission(context, remembersAnswers(context, prefConfig.usbAutoForwarding));
    }

    /** Android TV (Leanback) USB permission dialogs never persist "Always allow" across detach. */
    static boolean isAndroidTv(Context context) {
        PackageManager packages = context != null ? context.getPackageManager() : null;
        return packages != null && packages.hasSystemFeature(PackageManager.FEATURE_LEANBACK);
    }

    /**
     * Android offers "Always allow" in its USB permission dialog, and keeps the answer after the app restarts, only for
     * a device an activity of the app is declared for. Any device may be forwarded, so the catch-all declaration is on
     * once one was ({@link #remembersAnswers}): before, plugging in a keyboard or a drive asks nothing of Nightjar.
     *
     * <p>On Android TV ({@link PackageManager#FEATURE_LEANBACK}), AOSP's TV USB permission dialogs never
     * persist grants across detach, so keeping the catch-all enabled only causes unwanted prompts for
     * built-in USB devices such as projector cameras (nightjar#369); keep it disabled on Android TV.
     */
    public static void syncPersistentPermission(Context context, boolean enabled) {
        PackageManager packages = context != null ? context.getPackageManager() : null;
        if (packages == null) return;
        setFilter(context, UsbAttachedActivity.Forwarding.class, enabled && !isAndroidTv(context), false);
    }

    private static void setFilter(Context context, Class<?> activity, boolean enabled, boolean manifestDefault) {
        PackageManager packages = context.getPackageManager();
        ComponentName component = new ComponentName(context, activity);
        try {
            int state = packages.getComponentEnabledSetting(component);
            boolean on = state == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT ? manifestDefault :
                    state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED;
            if (on == enabled) return;
            packages.setComponentEnabledSetting(component, enabled ? PackageManager.COMPONENT_ENABLED_STATE_ENABLED :
                    PackageManager.COMPONENT_ENABLED_STATE_DISABLED, PackageManager.DONT_KILL_APP);
        } catch (RuntimeException e) {
            LimeLog.warning("USB: cannot change " + activity.getSimpleName() + " filter: " + e);
        }
    }

    /**
     * Whether Android should offer to remember its answer for any device: some come along by themselves, or one was handed
     * over by hand while Automatic USB forwarding is on. Turning that off with nobody coming along ends the questions.
     */
    static boolean remembersAnswers(Context context, boolean automatic) {
        android.content.SharedPreferences prefs = UsbAnswers.prefs(context);
        return !prefs.getStringSet(UsbAnswers.ALONG, Collections.emptySet()).isEmpty()
                || automatic && prefs.getBoolean(USED_KEY, false);
    }

    /**
     * "USB forwarding" went with 8.3.1: the PC's Set up decides. Where it was off, the devices marked Automatic go on
     * staying here; where it was on, Android goes on remembering its answers. Every visit to Settings stored the
     * default, so an "off" without a marked device says nothing.
     */
    public static void foldOldSwitch(Context context, android.content.SharedPreferences prefs) {
        if (!prefs.contains(OLD_SWITCH)) return;
        android.content.SharedPreferences own = UsbAnswers.prefs(context);
        android.content.SharedPreferences.Editor editor = prefs.edit().remove(OLD_SWITCH);
        if (prefs.getBoolean(OLD_SWITCH, false)) {
            own.edit().putBoolean(USED_KEY, true).apply();
        } else if (!own.getStringSet(UsbAnswers.ALONG, Collections.emptySet()).isEmpty()) {
            editor.putBoolean(AUTO_SWITCH, false);
        }
        editor.apply();
    }

    /** The same, following the setting, the automatic list and what was handed over before. */
    public static void syncPersistentPermission(Context context) {
        if (context == null) return;
        android.content.SharedPreferences prefs = android.preference.PreferenceManager.getDefaultSharedPreferences(context);
        // Keep matching at attach even between streams. Android grants a remembered choice at attach time.
        setFilter(context, UsbAttachedActivity.class, prefs.getBoolean("checkbox_usb_driver", true), true);
        setFilter(context, UsbAttachedActivity.Switch.class, prefs.getBoolean("checkbox_usb_switch_pro", false), false);
        syncPersistentPermission(context, remembersAnswers(context,
                prefs.getBoolean(AUTO_SWITCH, true)));
    }

    /** True when any active forwarding session is started and currently handling or auto-forwarding {@code device}. */
    public static boolean isForwardingDevice(UsbDevice device) {
        if (device == null) return false;
        String path = device.getDeviceName();
        for (UsbForwarding instance : activeInstances) {
            if (instance.stopped || !instance.started) continue;
            if (instance.givenBack(path)) continue;
            if ((path != null && (instance.forwarded.containsKey(path) || instance.asking.contains(path)))
                    || (instance.autoActive && instance.comesAlong(device))) {
                return true;
            }
        }
        return false;
    }

    private boolean givenBack(String path) {
        Forwarded entry = path == null ? null : forwarded.get(path);
        return entry != null && entry.givenBack;
    }

    /** What the automatic list remembers a device by: its vendor and product id, on any port (desktop's usb::auto_key). */
    static String autoKey(UsbDevice device) {
        return String.format(Locale.ROOT, "%04x:%04x", device.getVendorId(), device.getProductId());
    }

    /**
     * Whether local drivers must leave this device for the PC, also before the stream connects. While the PC is locked it
     * is theirs.
     */
    public static boolean reservedForAuto(Context context, UsbDevice device, PreferenceConfiguration config) {
        if (config == null || context == null || device == null) return false;
        for (UsbForwarding instance : activeInstances) {
            if (instance.givenBack(device.getDeviceName())) return false;
        }
        UsbAnswers answers = new UsbAnswers(context);
        return config.usbAutoForwarding && answers.along(autoKey(device)) || answers.once(autoKey(device));
    }

    /** Whether {@code device}'s model comes along by itself. */
    public static boolean isAutoForwarded(Context context, UsbDevice device) {
        if (context == null || device == null) return false;
        return new UsbAnswers(context).along(autoKey(device));
    }

    /** Overrides the callback invoked to release an in-process USB controller driver before opening a device. */
    public void setDeviceReleaser(DeviceReleaser releaser) {
        this.deviceReleaser = releaser;
    }

    /** Runs on the main thread when a device that may be input starts to go to the PC: somebody picked it or plugged it in. */
    public void setOnInputTaken(Runnable listener) {
        this.onInputTaken = listener;
    }

    /**
     * Whether a device a person may play with goes to the PC now: Android sees none of what it does. One given back
     * while the PC is locked works here, and Android sees it.
     */
    public boolean takesInput() {
        synchronized (forwarded) {
            for (Forwarded entry : forwarded.values()) if (!entry.givenBack && mayBeInput(entry.device)) return true;
        }
        return false;
    }

    /** A controller, mouse, keyboard, tablet or a device of its maker's own kind; not a drive, a camera or a headset alone. */
    private static boolean mayBeInput(UsbDevice device) {
        int interfaces = device.getInterfaceCount();
        for (int i = 0; i < interfaces; i++) {
            int kind = device.getInterface(i).getInterfaceClass();
            if (kind == UsbConstants.USB_CLASS_HID || kind == UsbConstants.USB_CLASS_VENDOR_SPEC) return true;
        }
        return interfaces == 0;
    }

    /** What lets go of the keys and buttons held in the stream before the PC takes a device it was used on. */
    public void setHeldInputReleaser(Runnable releaser) {
        this.heldInput = releaser;
    }

    public UsbAnswers answers() {
        return answers;
    }

    /** Hears on the main thread that a device stands elsewhere with the PC, or was plugged in or out. */
    public void setOnChanged(Runnable changed) {
        this.changed = changed == null ? () -> { } : changed;
    }

    /** Whether the device goes to the PC whenever it is plugged in during this stream. */
    boolean comesAlong(UsbDevice device) {
        return device != null && chosen(device) && !refused(usbManager, answers, device);
    }

    private boolean chosen(UsbDevice device) {
        String key = autoKey(device);
        return prefConfig.usbAutoForwarding && answers.along(key) || answers.once(key);
    }

    /** Whether the device would come along by itself, but Android's question about its model got a no and no yes since. */
    public static boolean refused(UsbManager usbManager, UsbAnswers answers, UsbDevice device) {
        return answers.refused(autoKey(device)) && !usbManager.hasPermission(device);
    }

    /** Whether anything is on the PC, on its way or being asked about. */
    public boolean busy() {
        return !forwarded.isEmpty() || !asking.isEmpty();
    }

    /** Where the device stands with the PC now. */
    public UsbTable.Stand stand(UsbDevice device) {
        String path = device.getDeviceName();
        Forwarded entry = forwarded.get(path);
        if (entry != null) {
            return "attached".equals(entry.phase) ? UsbTable.Stand.ON_PC
                    : "waiting".equals(entry.phase) ? UsbTable.Stand.WAITING : UsbTable.Stand.ON_ITS_WAY;
        }
        if (asking.contains(path)) return UsbTable.Stand.ON_ITS_WAY;
        return failed.containsKey(path) ? UsbTable.Stand.FAILED : UsbTable.Stand.HERE;
    }

    /** What it waits for or why it did not go to the PC, in one line; null when there is nothing to say. */
    public String why(UsbDevice device) {
        if (stand(device) == UsbTable.Stand.WAITING) return context.getString(R.string.usb_waits_for_sign_in);
        return failed.get(device.getDeviceName());
    }

    /**
     * "Use on PC": it goes to the PC now, and play gear comes along by itself from then on ({@link UsbTable.Row#remembers}),
     * unless Android's own question is answered with a no. A game that keeps the others here leaves their answers alone.
     */
    public void use(UsbTable.Row row) {
        want(row.device, () -> {
            if (prefConfig.usbAutoForwarding) answers.answer(row.key, row.remembers, true);
        });
    }

    /** It goes to the PC now, and {@code answer} counts unless Android's own question is answered with a no. */
    private void want(UsbDevice device, Runnable answer) {
        if (stopped) return;
        wanted.put(device.getDeviceName(), answer);
        if (isForwarded(device)) remember(device);
        else if (!asking.contains(device.getDeviceName())) choose(device);
        changed.run();
    }

    private void remember(UsbDevice device) {
        Runnable answer = wanted.remove(device.getDeviceName());
        if (answer == null) return;
        answer.run();
        // What goes by hand goes this once.
        answers.givenBack(autoKey(device));
        listen();
    }

    /** "Keep here", also for the next time. */
    public void keepHere(UsbTable.Row row) {
        if (stopped) return;
        answers.answer(row.key, row.remembers, false);
        giveBack(row.device);
    }

    /** "Bring it along by itself": on, it goes to the PC now as well, and stays off when Android's own question gets a no. */
    public void bringAlong(UsbTable.Row row, boolean on) {
        if (stopped) return;
        if (on) {
            want(row.device, () -> answers.bringAlong(row.key, row.remembers, true));
            return;
        }
        wanted.remove(row.device.getDeviceName());
        answers.bringAlong(row.key, row.remembers, false);
        listen();
        changed.run();
    }

    /** Takes the device back from the PC, or from the way there. */
    public void giveBack(UsbDevice device) {
        if (stopped) return;
        answers.givenBack(autoKey(device));
        wanted.remove(device.getDeviceName());
        failed.remove(device.getDeviceName());
        if (asking.remove(device.getDeviceName())) {
            returned(device);
        } else {
            Forwarded entry = forwarded.get(device.getDeviceName());
            if (entry != null && entry.attaching) {
                // The attach finds its entry gone and gives back what it attached.
                end(device.getDeviceName(), entry);
            } else if (entry != null) {
                choose(device);
            }
        }
        changed.run();
    }

    // Who comes along is attached as it is plugged in, from the first answer on.
    private void listen() {
        if (autoActive || answers.nobodyComes(prefConfig.usbAutoForwarding)) return;
        syncPersistentPermission(context, true);
        autoActive = true;
        start();
    }

    /**
     * The PC takes USB devices: attaches those plugged in now that come along, and those plugged in later until the
     * stream ends. One whose request before the launch got no answer is asked for once more.
     */
    public void startAuto() {
        if (stopped) return;
        boolean first = !streaming;
        streaming = true;
        if (!autoActive) {
            attachComing();
        } else if (first) {
            for (UsbDevice device : candidates()) if (unanswered.contains(device.getDeviceName())) bring(device);
        }
    }

    /** Names a launch that devices come along with, before the PC is asked for it: one that is late still finds its stream. */
    public static long newLaunch() {
        long launch = ThreadLocalRandom.current().nextLong(1, Long.MAX_VALUE);
        MoonBridge.usbStartAhead(launch);
        return launch;
    }

    /**
     * The game is about to be asked for with {@code launch}: attaches those plugged in now that come along, so that they are
     * there when it starts. The stream goes on with them.
     */
    public void startAhead(long launch) {
        if (stopped) return;
        this.launch = launch;
        attachComing();
    }

    /** Whether Android's own question about the device is up. */
    public boolean asksAbout(UsbDevice device) {
        return asking.contains(device.getDeviceName());
    }

    /** What is plugged in here and comes along with a stream. One Android's question got a no about holds up no launch. On any thread. */
    public static List<UsbDevice> comingAlong(Context context, PreferenceConfiguration config) {
        UsbAnswers answers = new UsbAnswers(context);
        if (answers.nobodyComes(config.usbAutoForwarding)) return Collections.emptyList();
        List<UsbDevice> coming = new ArrayList<>();
        UsbManager usbManager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        for (UsbDevice device : plugged(usbManager)) {
            if (reservedForAuto(context, device, config) && !refused(usbManager, answers, device)) coming.add(device);
        }
        return coming;
    }

    private void attachComing() {
        listen();
        if (!autoActive) return;
        for (UsbDevice device : candidates()) bring(device);
    }

    /** Takes the device along if it comes by itself. After a no Android is not asked again until somebody presses "Use on PC". */
    private void bring(UsbDevice device) {
        if (comesAlong(device)) attachIfIdle(device);
        else if (chosen(device)) failed.put(device.getDeviceName(), context.getString(R.string.usb_android_refused));
    }

    private void attachIfIdle(UsbDevice device) {
        if (forwarded.containsKey(device.getDeviceName()) || asking.contains(device.getDeviceName())) return;
        LimeLog.info("USB: forwarding " + device.getDeviceName() + " automatically");
        choose(device);
    }

    private static boolean forwardable(UsbDevice device) {
        return device.getDeviceClass() != UsbConstants.USB_CLASS_HUB;
    }

    /** The USB devices plugged in here but the hubs, in the order of their ports. */
    public static List<UsbDevice> plugged(UsbManager usbManager) {
        List<UsbDevice> devices = new ArrayList<>();
        if (usbManager == null) return devices;
        for (UsbDevice device : usbManager.getDeviceList().values()) {
            if (forwardable(device)) devices.add(device);
        }
        Collections.sort(devices, (a, b) -> a.getDeviceName().compareTo(b.getDeviceName()));
        return devices;
    }

    public List<UsbDevice> candidates() {
        return plugged(usbManager);
    }

    /** True while the device is forwarded or being attached: choosing it again detaches it. */
    public boolean isForwarded(UsbDevice device) {
        return forwarded.containsKey(device.getDeviceName());
    }

    // With its maker, for the lists; the PC hears the product's name alone.
    static String displayName(UsbDevice device) {
        String product = name(device);
        String maker = device.getManufacturerName();
        if (maker == null || maker.trim().isEmpty()) return product;
        maker = maker.trim();
        return product.regionMatches(true, 0, maker, 0, maker.length()) ? product : maker + " " + product;
    }

    /** The user picked it: attaches it, asking for permission first, or detaches it when it is forwarded. */
    public void choose(UsbDevice device) {
        if (stopped) return;
        start();
        failed.remove(device.getDeviceName());
        Forwarded entry = forwarded.get(device.getDeviceName());
        if (entry != null) {
            if (!entry.attaching) {
                String path = device.getDeviceName();
                detach(entry.requestId, () -> {
                    // Not attached any more: the list says why, or it never got that far.
                    if (forwarded.get(path) != entry) return;
                    end(path, entry);
                    say(R.string.usb_forwarding_detached, entry.name);
                });
            }
            // Otherwise the forwarder's list says when it is detached.
            return;
        }
        if (usbManager.hasPermission(device)) {
            open(device);
            return;
        }
        if (!asking.add(device.getDeviceName())) return;
        if (!requestPermission(context, usbManager, device, ACTION_PERMISSION)) {
            asking.remove(device.getDeviceName());
            wanted.remove(device.getDeviceName());
            returned(device);
            failed.put(device.getDeviceName(), context.getString(R.string.error_usb_prohibited));
            messages.show(context.getText(R.string.error_usb_prohibited));
        }
    }

    /**
     * Has Android ask for {@code device}; {@code action} is broadcast to this app with the answer. The catch-all is declared
     * first, so the dialog can offer to remember it. False where the device's rules forbid it.
     */
    public static boolean requestPermission(Context context, UsbManager usbManager, UsbDevice device, String action) {
        UsbAnswers.prefs(context).edit().putBoolean(USED_KEY, true).apply();
        syncPersistentPermission(context, true);
        try {
            int flags = 0;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                // Mutable so that the framework can add EXTRA_DEVICE and EXTRA_PERMISSION_GRANTED.
                flags |= PendingIntent.FLAG_MUTABLE;
            }
            // Explicit for the unexported receiver, as Android 14 requires.
            Intent intent = new Intent(action).setPackage(context.getPackageName());
            usbManager.requestPermission(device, PendingIntent.getBroadcast(context, device.getDeviceId(), intent, flags));
            return true;
        } catch (SecurityException e) {
            // Samsung Knox policies throw this instead of denying.
            LimeLog.severe("USB: no permission request for " + device.getDeviceName() + ": " + e);
            return false;
        }
    }

    /** The stream ends: detaches everything and closes this side's connections. */
    public void stop() {
        if (stopped) return;
        stopped = true;
        activeInstances.remove(this);
        if (started) {
            bridge.setListener(null);
            context.unregisterReceiver(receiver);
        }
        for (Map.Entry<String, Forwarded> e : new ArrayList<>(forwarded.entrySet())) {
            if (e.getValue().requestId != PENDING) detach(e.getValue().requestId, null);
            end(e.getKey(), e.getValue());
        }
        asking.clear();
        // After whatever is still being attached for it.
        long ended = launch;
        if (ended != 0) worker.execute(() -> bridge.endAhead(ended));
        if (activeInstances.isEmpty()) {
            UsbDriverService.clearForwardingHolds();
            UsbWaveformCompanion.clearForwardingHolds();
            UsbRumbleCompanion.clearForwardingHolds();
        }
        // An attach still on its way finds its entry gone, detaches what it attached and closes. The detaches
        // queued above still run: the stream's stop waits for them (awaitDetaches) before the connection ends.
        worker.shutdown();
    }

    /**
     * After {@link #stop}: waits up to {@code timeoutMs} for the detaches it queued, so that the PC hears of them
     * before the connection stops. Never on the main thread. False when they had not all run by then.
     */
    public boolean awaitDetaches(long timeoutMs) {
        try {
            return worker.awaitTermination(timeoutMs, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    /**
     * Detaches on the attach thread: the engine waits there for the device's outstanding transfers, up to seconds,
     * which the main thread must not. Once stopped, run on a daemon thread so main never blocks.
     */
    private void detach(int requestId, Runnable notAttached) {
        Runnable task = () -> {
            if (!bridge.detach(requestId) && notAttached != null) main.post(notAttached);
        };
        try {
            worker.execute(task);
        } catch (RejectedExecutionException e) {
            Thread fallback = new Thread(task, "USB detach");
            fallback.setDaemon(true);
            fallback.start();
        }
    }

    private void start() {
        if (started) return;
        started = true;
        activeInstances.add(this);
        IntentFilter filter = new IntentFilter();
        filter.addAction(UsbManager.ACTION_USB_DEVICE_DETACHED);
        filter.addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED);
        filter.addAction(ACTION_PERMISSION);
        ContextCompat.registerReceiver(context, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED);
        bridge.setListener(() -> main.post(this::refresh));
    }

    private void open(UsbDevice device) {
        String path = device.getDeviceName();
        String name = name(device);
        answers.android(autoKey(device), true);
        remember(device);
        if (forwarded.containsKey(path)) return;
        DeviceReleaser releaser = deviceReleaser;
        if (releaser != null) releaser.release(device);
        Forwarded entry = new Forwarded(device, name);
        forwarded.put(path, entry);
        // Connects to the host's native API the first time, so not on the main thread.
        handOver(path, entry, fd -> bridge.attach(fd, path, name, launch));
    }

    /** The PC is locked and takes the device later. Meanwhile a keyboard or controller must not be dead here. */
    private void giveBack(Forwarded entry) {
        entry.givenBack = true;
        // The engine let go of its own copy of the descriptor already.
        Connection connection = entry.connection;
        entry.connection = null;
        if (connection != null) connection.close();
        returned(entry.device);
    }

    /** Somebody signed in: the PC takes the device it let wait. */
    private void takeAgain(String path, Forwarded entry) {
        int requestId = entry.requestId;
        entry.attaching = true;
        // It worked here until now: a key held on it would stay down on the PC.
        heldInput.run();
        entry.givenBack = false;
        DeviceReleaser releaser = deviceReleaser;
        if (releaser != null) releaser.release(entry.device);
        handOver(path, entry, fd -> bridge.resume(requestId, fd, path));
    }

    /** Opens the device once everything here let go of it, and hands it to the engine with {@code engine}. */
    private void handOver(String path, Forwarded entry, IntUnaryOperator engine) {
        UsbDevice device = entry.device;
        if (mayBeInput(device)) onInputTaken.run();
        long waitMs = releaseWaitMs;
        worker.execute(() -> {
            // Wait off the main thread for any in-process USB input driver (e.g. Steam Controller 2026)
            // and any output-only haptics/rumble companion (e.g. Razer Kishi interface 3, GameSir
            // vendor HID interface) to finish releasing their interfaces BEFORE opening the usbfs
            // file descriptor (nightjar#242).
            if (!UsbDriverService.awaitDeviceRelease(device, waitMs)
                    || !UsbWaveformCompanion.awaitDeviceRelease(device, waitMs)
                    || !UsbRumbleCompanion.awaitDeviceRelease(device, waitMs)) {
                LimeLog.warning("USB: timed out waiting for driver release on " + path);
                main.post(() -> attached(path, entry, MoonBridge.USB_BUSY, false));
                return;
            }
            if (forwarded.get(path) != entry) {
                // Stopped, unplugged, or given back while waiting for the in-process driver to release.
                main.post(() -> attached(path, entry, MoonBridge.USB_DEVICE_FAILED, false));
                return;
            }
            Connection connection;
            try {
                connection = opener.open(device);
            } catch (SecurityException e) {
                LimeLog.severe("USB: " + path + " did not open: " + e);
                connection = null;
            }
            if (connection == null) {
                main.post(() -> attached(path, entry, MoonBridge.USB_DEVICE_FAILED, false));
                return;
            }
            entry.connection = connection;
            int result = engine.applyAsInt(connection.fd());
            boolean alreadyDetached = false;
            if (result >= 0 && forwarded.get(path) != entry) {
                bridge.detach(result);
                alreadyDetached = true;
            }
            boolean detachedOnWorker = alreadyDetached;
            main.post(() -> attached(path, entry, result, detachedOnWorker));
        });
    }

    private void attached(String path, Forwarded entry, int result, boolean alreadyDetached) {
        entry.attaching = false;
        if (forwarded.get(path) != entry) {
            // Unplugged or stopped while it was being attached.
            if (result >= 0 && !alreadyDetached) detach(result, null);
            Connection conn = entry.connection;
            if (conn != null) conn.close();
            return;
        }
        if (result < 0) {
            // The PC waits for a device that did not open again.
            if (entry.requestId != PENDING) detach(entry.requestId, null);
            end(path, entry);
            // Before the stream this says that the PC did not answer, and nothing was refused.
            if (result == MoonBridge.USB_NO_STREAM && launch != 0 && comesAlong(entry.device) && unanswered.add(path) && streaming) {
                bring(entry.device);
                changed.run();
                return;
            }
            failed(path, R.string.usb_forwarding_failed, entry.name, context.getString(codeReason(result)));
            changed.run();
            return;
        }
        entry.requestId = result;
        // It did hear: what it says from now on is an answer.
        unanswered.remove(path);
        // The list may have changed before the request id was known here.
        refresh();
    }

    private void unplugged(UsbDevice device) {
        String path = device.getDeviceName();
        asking.remove(path);
        wanted.remove(path);
        failed.remove(path);
        unanswered.remove(path);
        Forwarded entry = forwarded.get(path);
        if (entry == null) {
            returned(device);
        } else {
            if (entry.requestId != PENDING) detach(entry.requestId, null);
            end(path, entry);
            say(R.string.usb_forwarding_unplugged, entry.name);
        }
        changed.run();
    }

    // Says what changed in the forwarder's list.
    private void refresh() {
        if (stopped || forwarded.isEmpty()) return;
        List<Attachment> list;
        try {
            list = Attachment.parseList(bridge.list());
        } catch (JSONException e) {
            LimeLog.severe("USB: unreadable attachment list: " + e);
            messages.show(context.getText(R.string.usb_forwarding_list_failed));
            return;
        }
        for (Attachment attachment : list) {
            for (Map.Entry<String, Forwarded> e : new ArrayList<>(forwarded.entrySet())) {
                Forwarded entry = e.getValue();
                if (entry.requestId != attachment.requestId || entry.announced.equals(attachment.key())) continue;
                entry.announced = attachment.key();
                entry.phase = attachment.phase;
                if ("attached".equals(attachment.phase)) {
                    say(R.string.usb_forwarding_attached, entry.name);
                } else if ("waiting".equals(attachment.phase)) {
                    say(R.string.usb_forwarding_waiting, entry.name);
                    giveBack(entry);
                } else if ("ready".equals(attachment.phase)) {
                    takeAgain(e.getKey(), entry);
                } else if (attachment.ended()) {
                    end(e.getKey(), entry);
                    announceEnd(e.getKey(), entry.name, attachment);
                }
            }
        }
        changed.run();
    }

    private void announceEnd(String path, String name, Attachment attachment) {
        String why = attachment.error != null ? attachment.error : reasonText(attachment.reason);
        if ("detached".equals(attachment.state) && why == null) {
            say(R.string.usb_forwarding_detached, name);
            return;
        }
        failed(path, "refused".equals(attachment.state) ? R.string.usb_forwarding_refused : R.string.usb_forwarding_failed, name,
                why != null ? why : context.getString(R.string.usb_forwarding_reason_unknown));
    }

    /** Says that it did not go to the PC, and keeps why for its row in the list. */
    private void failed(String path, int text, String name, String why) {
        // The reasons also stand inside a sentence, so most begin small.
        failed.put(path, why.isEmpty() ? why : why.substring(0, 1).toUpperCase(Locale.getDefault()) + why.substring(1));
        say(text, name, why);
    }

    private void end(String path, Forwarded entry) {
        forwarded.remove(path);
        // The forwarder has its own copy of the descriptor; while it is attaching, attached() closes it.
        Connection conn = entry.connection;
        if (!entry.attaching && conn != null) conn.close();
        returned(entry.device);
    }

    /** The drivers and companions here may have the device again. */
    private static void returned(UsbDevice device) {
        UsbDriverService.onForwardingEnded(device);
        UsbWaveformCompanion.onForwardingEnded(device);
        UsbRumbleCompanion.onForwardingEnded(device);
    }

    private String reasonText(String reason) {
        int text = reasonString(reason);
        return text == 0 ? null : context.getString(text);
    }

    /** The host's reason for ending it (usb.rs reason_name); 0 for none. */
    static int reasonString(String reason) {
        if (reason == null) return 0;
        switch (reason) {
            case "none": return 0;
            case "permission": return R.string.usb_forwarding_reason_permission;
            case "disabled": return R.string.usb_state_off;
            case "limit": return R.string.usb_forwarding_reason_limit;
            case "driver": return R.string.usb_forwarding_reason_driver;
            case "tunnel_timeout": return R.string.usb_forwarding_reason_timeout;
            case "device_error": return R.string.usb_forwarding_reason_device;
            case "session_end": return R.string.usb_forwarding_reason_session;
            case "locked": return R.string.usb_forwarding_reason_locked;
            case "network_adapter": return R.string.usb_forwarding_reason_network_adapter;
            case "too_many": return R.string.usb_forwarding_reason_too_many;
            case "restart": return R.string.usb_state_needs_restart;
            default:
                LimeLog.severe("USB: unknown reason " + reason);
                return R.string.usb_forwarding_reason_unknown;
        }
    }

    /** Why usbAttach refused (MoonBridge.USB_*). */
    static int codeReason(int code) {
        switch (code) {
            case MoonBridge.USB_NO_STREAM: return R.string.usb_forwarding_code_no_stream;
            case MoonBridge.USB_BUSY: return R.string.usb_forwarding_code_busy;
            case MoonBridge.USB_UNSUPPORTED: return R.string.usb_forwarding_code_unsupported;
            case MoonBridge.USB_DEVICE_FAILED: return R.string.usb_forwarding_code_device;
            case MoonBridge.USB_INVALID: return R.string.usb_forwarding_code_invalid;
            case MoonBridge.USB_HOST_FAILED: return R.string.usb_forwarding_code_host;
            default:
                LimeLog.severe("USB: unknown attach result " + code);
                return R.string.usb_forwarding_reason_unknown;
        }
    }

    /** What the user calls it: the product name, else its ids. */
    public static String name(UsbDevice device) {
        String product = device.getProductName();
        if (product != null && !product.trim().isEmpty()) return product.trim();
        return String.format(Locale.ROOT, "USB %04x:%04x", device.getVendorId(), device.getProductId());
    }

    private void say(int text, Object... args) {
        messages.show(context.getString(text, args));
    }

    private Connection openConnection(UsbDevice device) {
        UsbDeviceConnection connection = usbManager.openDevice(device);
        if (connection == null) return null;
        return new Connection() {
            @Override public int fd() {
                return connection.getFileDescriptor();
            }
            @Override public void close() {
                connection.close();
            }
        };
    }
}
