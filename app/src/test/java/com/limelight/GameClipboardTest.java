package com.limelight;

import android.app.Application;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.os.Looper;
import android.widget.Toast;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.TestHosts;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/** Clipboard copies from the host land without window focus, and a stream that closed meanwhile is told, not silent. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameClipboardTest {
    private static final byte[] PNG = {(byte) 0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n', 0, 0, 0, 13,
            'I', 'H', 'D', 'R', 0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0};

    private Game game(Runnable onFetch) throws Exception {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        NvApp app = new NvApp("Desktop", 73, false);
        ReflectionHelpers.setField(game, "app", app);
        ReflectionHelpers.setField(game, "foreground", true);
        ReflectionHelpers.setField(game, "connected", true);
        ComputerDetails details = TestHosts.details("rubylight-serverinfo.xml");
        NvConnection connection = new NvConnection(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989),
                47984, "test", new StreamConfiguration.Builder().setApp(app).build(), null, null) {
            @Override public void stop() {}
            @Override public String getClipboard() {
                onFetch.run();
                return "from the host";
            }
            @Override public boolean getClipboardImage(OutputStream out) throws IOException {
                out.write(PNG);
                onFetch.run();
                return true;
            }
        };
        ReflectionHelpers.setField(connection, "hostDetails", details);
        ReflectionHelpers.setField(game, "conn", connection);
        return game;
    }

    /** Runs the worker's posts until the host action is over. */
    private static void settle(Game game) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5);
        do {
            Thread.sleep(5);
            shadowOf(Looper.getMainLooper()).idle();
        } while ((boolean) ReflectionHelpers.getField(game, "hostActionInProgress") && System.nanoTime() < deadline);
        assertFalse((boolean) ReflectionHelpers.getField(game, "hostActionInProgress"));
    }

    private static File[] incoming(Game game) {
        File[] files = new File(game.getCacheDir(), "clipboard").listFiles();
        return files == null ? new File[0] : files;
    }

    @Test
    public void hostTextIsCopiedWhileTheWindowHasNoFocus() throws Exception {
        Game game = game(() -> {});
        // An unattached activity has no window focus, as while a toast or the stream menu's dialog holds it.
        assertFalse(game.hasWindowFocus());
        ReflectionHelpers.callInstanceMethod(game.menuActions, "transferClipboard",
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        settle(game);
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        ClipData clip = clipboard.getPrimaryClip();
        assertNotNull(clip);
        assertEquals("from the host", clip.getItemAt(0).getText().toString());
        assertEquals(game.getString(R.string.stream_clipboard_received), ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void hostTextForAStreamThatClosedIsToldNotDropped() throws Exception {
        Game[] holder = new Game[1];
        Game game = game(() -> ReflectionHelpers.setField(holder[0], "connected", false));
        holder[0] = game;
        ReflectionHelpers.callInstanceMethod(game.menuActions, "transferClipboard",
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        settle(game);
        ClipboardManager clipboard = (ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE);
        assertFalse(clipboard.hasPrimaryClip());
        assertEquals(game.getString(R.string.stream_clipboard_not_copied), ShadowToast.getTextOfLatestToast());
        assertEquals(Toast.LENGTH_LONG, ShadowToast.getLatestToast().getDuration());
    }

    @Test
    public void aHostImageForAStreamThatClosedIsToldAndItsFileGoes() throws Exception {
        Game[] holder = new Game[1];
        Game game = game(() -> ReflectionHelpers.setField(holder[0], "connected", false));
        holder[0] = game;
        File directory = new File(game.getCacheDir(), "clipboard");
        assertTrue(directory.isDirectory() || directory.mkdirs());
        File before = File.createTempFile("clipboard-", ".png", directory);
        ReflectionHelpers.callInstanceMethod(game.menuActions, "transferClipboardImage",
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        settle(game);
        assertEquals(game.getString(R.string.stream_clipboard_image_not_copied), ShadowToast.getTextOfLatestToast());
        // The image already on the clipboard keeps its file; the one that never got there is gone.
        File[] left = incoming(game);
        assertEquals(1, left.length);
        assertEquals(before, left[0]);
    }

    /** A stream from a PC with this on its clipboard; {@code image} null answers that it holds no picture. */
    private Game gameWithHostClipboard(String text, byte[] image, java.util.List<String> asked) throws Exception {
        Game game = game(() -> {});
        NvConnection connection = new NvConnection(null, new ComputerDetails.AddressTuple("192.0.2.1", 47989),
                47984, "test", new StreamConfiguration.Builder().setApp(new NvApp("Desktop", 73, false)).build(),
                null, null) {
            @Override public void stop() {}
            @Override public boolean hasImageClipboard() { return true; }
            @Override public String getClipboard() throws IOException {
                if (text == null) throw new IOException("no text");
                return text;
            }
            @Override public boolean getClipboardImage(OutputStream out) throws IOException {
                asked.add("image");
                if (image != null) out.write(image);
                return image != null;
            }
            @Override public void sendClipboard(String sent) { asked.add("text " + sent); }
            @Override public void sendClipboardImage(File png) { asked.add("picture"); }
        };
        ReflectionHelpers.setField(connection, "hostDetails", TestHosts.details("rubylight-serverinfo.xml"));
        ReflectionHelpers.setField(game, "conn", connection);
        return game;
    }

    private static void transfer(Game game, boolean send) throws InterruptedException {
        ReflectionHelpers.callInstanceMethod(game.menuActions, "transferClipboard",
                ReflectionHelpers.ClassParameter.from(boolean.class, send));
        settle(game);
    }

    @Test
    public void copiedCellsArriveAsTextAndTheirPictureIsNotAskedFor() throws Exception {
        java.util.List<String> asked = new java.util.ArrayList<>();
        Game game = gameWithHostClipboard("Name\tScore\r\n", PNG, asked);
        transfer(game, false);
        ClipData clip = ((ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE)).getPrimaryClip();
        assertNotNull(clip);
        assertEquals("Name\tScore\r\n", clip.getItemAt(0).getText().toString());
        assertTrue(asked.isEmpty());
    }

    @Test
    public void aPictureWithOnlyItsLinkOrNoTextArrivesAsThePicture() throws Exception {
        for (String text : new String[] {"https://a.example/b.png", "", null}) {
            java.util.List<String> asked = new java.util.ArrayList<>();
            Game game = gameWithHostClipboard(text, PNG, asked);
            transfer(game, false);
            assertEquals(java.util.Collections.singletonList("image"), asked);
            ClipData clip = ((ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE)).getPrimaryClip();
            // FileProvider matches its roots by '/', so on a Windows test machine the picture gets no URI.
            if (File.separatorChar != '/') {
                assertNull("never its text", clip);
                continue;
            }
            assertNotNull(clip);
            assertNotNull(clip.getItemAt(0).getUri());
        }
    }

    @Test
    public void aCopiedLinkArrivesAsTextWhenTheHostHasNoPicture() throws Exception {
        Game game = gameWithHostClipboard("https://a.example/", null, new java.util.ArrayList<>());
        transfer(game, false);
        ClipData clip = ((ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE)).getPrimaryClip();
        assertNotNull(clip);
        assertEquals("https://a.example/", clip.getItemAt(0).getText().toString());
        assertEquals(game.getString(R.string.stream_clipboard_received), ShadowToast.getTextOfLatestToast());
    }

    @Test
    public void copiedCellsWithAPictureGoToTheHostAsText() throws Exception {
        java.util.List<String> asked = new java.util.ArrayList<>();
        Game game = gameWithHostClipboard("", null, asked);
        ClipData clip = new ClipData("cells", new String[] {"text/plain", "image/png"}, new ClipData.Item(
                "Name\tScore", null, android.net.Uri.parse("content://sheet/cells.png")));
        ((ClipboardManager) game.getSystemService(Context.CLIPBOARD_SERVICE)).setPrimaryClip(clip);
        transfer(game, true);
        assertEquals(java.util.Collections.singletonList("text Name\tScore"), asked);
    }

    @Test
    public void copyPerformanceStatsImmediatelyPushesToClipboardSyncWhenRunning() throws Exception {
        Game game = game(() -> {});
        ReflectionHelpers.setField(game.overlays, "debugPerformanceText", "1920x1080 60 FPS");
        java.util.List<String> synced = new java.util.ArrayList<>();
        com.limelight.utils.ClipboardSync sync = new com.limelight.utils.ClipboardSync(
                game,
                new com.limelight.utils.ClipboardSync.Bridge() {
                    @Override public int start(String current) { return com.limelight.nvstream.jni.MoonBridge.CLIPBOARD_SYNC_ON; }
                    @Override public int local(String text) {
                        synced.add(text);
                        return com.limelight.nvstream.jni.MoonBridge.CLIPBOARD_COPY_SENT;
                    }
                },
                new com.limelight.utils.ClipboardSync.Clipboard() {
                    @Override public String read() { return ""; }
                    @Override public boolean write(String text) { return true; }
                    @Override public void listen(Runnable changed) {}
                    @Override public void stopListening() {}
                },
                msg -> {});
        sync.connectionStarted(true);
        sync.focusChanged(false); // simulate dialog holding focus
        ReflectionHelpers.setField(game, "clipboardSync", sync);

        game.overlays.copyPerformanceStats();
        assertEquals(java.util.Collections.singletonList("1920x1080 60 FPS"), synced);
        assertEquals(game.getString(R.string.overlay_copied_synced), ShadowToast.getTextOfLatestToast());
    }
}
