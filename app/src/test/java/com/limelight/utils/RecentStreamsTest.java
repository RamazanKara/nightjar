package com.limelight.utils;

import com.limelight.BuildConfig;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class RecentStreamsTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    @Before
    @After
    public void clear() {
        RecentStreams.clear();
    }

    /** The process that ran until here is gone, with all it had in memory, and {@code name} starts. */
    private File process(String name) {
        RecentStreams.clear();
        File directory = new File(temporary.getRoot(), RecentStreams.DIRECTORY);
        RecentStreams.keepIn(directory, name);
        return directory;
    }

    @Test public void noStreamsSaysSo() {
        String none = "Recent streams, oldest first (up to 8, times in UTC):\nNone finished with this version.\n\n";
        assertEquals(none, RecentStreams.section());
        process("");
        assertEquals(none, RecentStreams.section());
    }

    /** Each side of a split screen streams in a process that ends with it, and the main process writes the report. */
    @Test public void theReportHasTheStreamsOfProcessesThatAreGone() {
        process("split1");
        RecentStreams.noteLink(new WiredLink.Hints(1000, false));
        RecentStreams.add("left side");
        process("split2");
        RecentStreams.add("right side");
        process("");
        RecentStreams.add("alone");
        assertEquals("Recent streams, oldest first (up to 8, times in UTC):\n" +
                "left side | link wired 1000 Mbps | process split1\n" +
                "right side | link unknown | process split2\n" +
                "alone | link unknown\n\n", RecentStreams.section());
    }

    @Test public void theOldestRowGoesFirstWhenFull() {
        for (File directory : new File[] {null, process("")}) {
            RecentStreams.clear();
            RecentStreams.keepIn(directory, "");
            // Past ten and past a hundred the order is still by number.
            for (int i = 1; i <= 101; i++) {
                RecentStreams.add("stream " + i);
            }
            String section = RecentStreams.section();
            assertFalse(section, section.contains("stream 93 "));
            assertTrue(section, section.contains("stream 94 |"));
            assertTrue(section, section.contains("stream 101 |"));
            assertTrue(section, section.indexOf("stream 99 ") < section.indexOf("stream 100 "));
            if (directory != null) assertEquals(RecentStreams.MAX_ROWS, directory.list().length);
        }
    }

    @Test public void aRowOfAnotherVersionOrOnlyHalfWrittenIsLeftOut() throws IOException {
        File directory = process("");
        assertTrue(directory.mkdirs());
        write(new File(directory, "00000007-main-" + BuildConfig.VERSION_NAME + "-beta.1"), "older version");
        write(new File(directory, "00000008-split1-" + BuildConfig.VERSION_NAME + ".part"), "half a r");
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("None finished"));
        RecentStreams.add("new");
        assertEquals("Recent streams, oldest first (up to 8, times in UTC):\nnew | link unknown\n\n", RecentStreams.section());
        assertTrue(new File(directory, "00000009-main-" + BuildConfig.VERSION_NAME).isFile());
    }

    /** With no room on the device the process that streamed still reports its own. */
    @Test public void aRowThatCannotBeSavedStaysInItsProcess() throws IOException {
        File directory = process("");
        write(directory, "a file where the folder should be");
        RecentStreams.add("not saved");
        assertTrue(RecentStreams.section(), RecentStreams.section().contains("not saved | link unknown\n"));
    }

    @Test public void aRowCarriesTheLinkNotedForItsStreamOnly() {
        RecentStreams.noteLink(new WiredLink.Hints(1000, false));
        RecentStreams.add("wired");
        RecentStreams.noteLink(new WiredLink.Hints(0, true));
        RecentStreams.add("wireless");
        RecentStreams.add("not noted");
        String section = RecentStreams.section();
        assertTrue(section, section.contains("wired | link wired 1000 Mbps\n"));
        assertTrue(section, section.contains("wireless | link wireless\n"));
        assertTrue(section, section.contains("not noted | link unknown\n"));
    }

    private static void write(File file, String text) throws IOException {
        Files.write(file.toPath(), text.getBytes(StandardCharsets.UTF_8));
    }
}
