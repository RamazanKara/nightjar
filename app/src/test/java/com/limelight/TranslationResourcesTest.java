package com.limelight;

import org.junit.Test;
import org.w3c.dom.Element;
import org.w3c.dom.Node;
import org.w3c.dom.NodeList;

import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

import javax.xml.parsers.DocumentBuilderFactory;

import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

/**
 * Checks every translated values-xx directory against the default strings. The rules are
 * documented in docs/TRANSLATIONS.md.
 */
public class TranslationResourcesTest {
    private static final Pattern PLACEHOLDER = Pattern.compile("%(\\d+\\$)?[-#+0,(]*\\d*(\\.\\d+)?[sdfxXc%]");
    private static final Pattern BARE_APOSTROPHE = Pattern.compile("(?<!\\\\)'");
    private static final Pattern BARE_QUOTE = Pattern.compile("(?<!\\\\)\"");
    private static final Pattern WORD = Pattern.compile("[^\\W\\d_]+", Pattern.UNICODE_CHARACTER_CLASS);
    private static final Pattern SENTENCE_END = Pattern.compile("[.!?]+(?=\\s|$)");

    /** Buttons and menu entries whose layouts leave little room; see docs/TRANSLATIONS.md. */
    static final Set<String> TIGHT_LABELS = Set.of(
            "addpc_button", "applist_menu_cancel", "crash_report_not_now",
            "keyboard_shortcuts_save", "keyboard_shortcuts_delete", "keyboard_shortcuts_replace_button",
            "host_profile_save", "host_menu_rename", "host_rename_save", "latency_benchmark_start", "latency_benchmark_share", "library_retry",
            "remote_next", "remote_previous", "remote_test", "report_problem_share",
            "help", "settings", "library_search", "library_options",
            "help_connect_link", "help_pairing_link", "help_controls_link", "help_profiles_link",
            "help_problems_link", "help_report_link");

    /**
     * Texts a language may leave in English: product names, brands, key caps and loanwords.
     * Mirrors SAME_IN_ENGLISH in the desktop string tables
     * (client/protocol/desktop-config/src/strings/tests.rs); keep the two in step.
     * tools/i18n.py reads this list for its Android check.
     */
    static final Set<String> SAME_IN_ENGLISH = Set.of(
            "Version", "Tablet", "Handheld", "TV", "Idea", "Computer",
            "Xbox", "PlayStation", "Nintendo", "HDR", "CPU", "GPU", "Guide", "Start",
            "Radeon Anti-Lag", "Radeon Chill", "Radeon Boost", "Radeon Image Sharpening",
            "Enhanced Sync", "Frame Rate Target Control", "AMD Fluid Motion Frames",
            "Radeon Super Resolution", "NVIDIA GameStream", "Ctrl", "Shift", "Ctrl+F",
            "V-Sync", "OK", "Share / Misc", "PIN", "Co-op", "Enter", "Del", "Stereo",
            "Codec", "Back / Select", "Software", "Video", "Audio", "Jitter", "Offline",
            "PCs", "Streaming", "App", "Relay (DERP)", "Store", "Bitrate", "Debug",
            "Headset", "Overlay", "Frame pacing", "Mouse", "X / West",
            "Paddle 1", "Paddle 2", "Paddle 3", "Paddle 4", "Type", "Options", "Axes",
            "Compact", "Micro", "Direct", "Passphrase", "Home", "Upscaling", "Folder",
            "Layout", "Logs", "Link", "5.1 surround", "7.1 surround", "7.1.4 surround",
            "Game Bar", "Collection", "Online", "Desktop", "Renderer", "PC",
            "Low Latency Mode", "Smooth Motion", "PyroWave", "USB", "Decoder", "Image",
            "System", "Frame Warp", "RTX HDR", "RTX Video", "Internet (IPv6)",
            "Controller", "Details", "Standard", "Genre", "Genres", "Vibration",
            "Installation", "Wake-on-LAN", "Trackpad", "Touchpad", "Multi-touch",
            "Steam Controller", "Xbox One", "Xbox 360 (ViGEmBus)", "DualShock 4",
            "DualSense (USB/IP)", "Switch 2 Pro (USB/IP)", "DualShock 4 (ViGEmBus)",
            "Beacon · ES-DE · Daijisho · Pegasus");

    /** A translated tight label may be at most this many times as wide as the English one ... */
    static final int TIGHT_RATIO = 2;
    /** ... or this many columns wider, whichever allows more, so very short labels can still grow. */
    static final int TIGHT_SLACK = 10;

    private static final class Entry {
        final String type;
        final boolean formatted;
        final Map<String, String> values = new LinkedHashMap<>();

        Entry(String type, boolean formatted) {
            this.type = type;
            this.formatted = formatted;
        }
    }

    private static Map<String, Entry> load(File dir) throws Exception {
        Map<String, Entry> entries = new LinkedHashMap<>();
        File[] files = dir.listFiles((d, name) -> name.endsWith(".xml"));
        assertNotNull(files);
        DocumentBuilderFactory factory = DocumentBuilderFactory.newInstance();
        for (File file : files) {
            NodeList nodes = factory.newDocumentBuilder().parse(file).getDocumentElement().getChildNodes();
            for (int i = 0; i < nodes.getLength(); i++) {
                if (nodes.item(i).getNodeType() != Node.ELEMENT_NODE) continue;
                Element element = (Element) nodes.item(i);
                String type = element.getTagName();
                if (!type.equals("string") && !type.equals("plurals") && !type.equals("string-array")) continue;
                if ("false".equals(element.getAttribute("translatable"))) continue;
                Entry entry = new Entry(type, !"false".equals(element.getAttribute("formatted")));
                if (type.equals("string")) {
                    entry.values.put("", element.getTextContent());
                } else {
                    NodeList items = element.getElementsByTagName("item");
                    for (int j = 0; j < items.getLength(); j++) {
                        Element item = (Element) items.item(j);
                        String key = type.equals("plurals") ? item.getAttribute("quantity") : String.valueOf(j);
                        entry.values.put(key, item.getTextContent());
                    }
                }
                entries.put(element.getAttribute("name"), entry);
            }
        }
        return entries;
    }

    private static File[] translatedDirs() {
        File[] dirs = new File("src/main/res").listFiles((dir, name) ->
                name.matches("values-[a-z]{2}(-r[A-Z]{2})?") && new File(dir, name + "/strings.xml").exists());
        assertNotNull(dirs);
        return dirs;
    }

    static List<String> placeholders(String text) {
        List<String> found = new ArrayList<>();
        Matcher m = PLACEHOLDER.matcher(text);
        while (m.find()) found.add(m.group());
        Collections.sort(found);
        return found;
    }

    /** Display columns: wide and full-width (CJK) characters take two. */
    static int width(String text) {
        int columns = 0;
        for (int i = 0; i < text.length(); ) {
            int cp = text.codePointAt(i);
            Character.UnicodeScript script = Character.UnicodeScript.of(cp);
            boolean wide = script == Character.UnicodeScript.HAN || script == Character.UnicodeScript.HIRAGANA
                    || script == Character.UnicodeScript.KATAKANA || script == Character.UnicodeScript.HANGUL
                    || (cp >= 0x3000 && cp <= 0x303F) || (cp >= 0xFF00 && cp <= 0xFF60);
            columns += wide ? 2 : 1;
            i += Character.charCount(cp);
        }
        return columns;
    }

    static boolean fitsTightLabel(String english, String translated) {
        int en = width(english);
        return width(translated) <= Math.max(TIGHT_RATIO * en, en + TIGHT_SLACK);
    }

    /** The text as Android shows it: backslash escapes and the typographic apostrophe folded. */
    static String unescaped(String text) {
        return text.replace("\\'", "'").replace("\\\"", "\"").replace("\\n", "\n").replace("’", "'");
    }

    /**
     * Long prose a translation may not leave in English: at least 20 characters and four words
     * (outside placeholders, so format-only strings and unit labels never count), spanning at
     * least two sentences or 90 characters. Shorter labels, names and format strings may be
     * loanwords; SAME_IN_ENGLISH covers the rest. German is exempt: it legitimately keeps many
     * English product terms. Single-sentence hints under 90 characters are not flagged here.
     */
    static boolean isLongProse(String english) {
        String text = english.trim();
        if (text.length() < 20) return false;
        Matcher words = WORD.matcher(PLACEHOLDER.matcher(text).replaceAll(" "));
        int count = 0;
        while (words.find()) count++;
        if (count < 4) return false;
        int sentences = 0;
        Matcher ends = SENTENCE_END.matcher(text);
        while (ends.find()) sentences++;
        return sentences >= 2 || text.length() >= 90;
    }

    private static void checkEscaping(String where, String text, List<String> problems) {
        if (BARE_APOSTROPHE.matcher(text).find()) problems.add(where + ": unescaped apostrophe (use \\' or ’)");
        if (BARE_QUOTE.matcher(text).find()) problems.add(where + ": unescaped double quote (use \\\" or typographic quotes)");
    }

    /** Beta/release cut enforces 100% locale completeness; feature branches carry English only. */
    private static boolean isI18nCutStrict() {
        return "1".equals(System.getenv("RUBYLIGHT_I18N_CUT"));
    }

    @Test
    public void translationsKeepPlaceholdersEscapingAndTightLabelLengths() throws Exception {
        Map<String, Entry> defaults = load(new File("src/main/res/values"));
        List<String> problems = new ArrayList<>();
        for (Map.Entry<String, Entry> e : defaults.entrySet()) {
            for (String value : e.getValue().values.values()) checkEscaping("values/" + e.getKey(), value, problems);
        }
        File[] dirs = translatedDirs();
        assertTrue(dirs.length > 0);
        for (File dir : dirs) {
            for (Map.Entry<String, Entry> e : load(dir).entrySet()) {
                String where = dir.getName() + "/" + e.getKey();
                Entry source = defaults.get(e.getKey());
                if (source == null) {
                    if (isI18nCutStrict()) {
                        problems.add(where + ": not in the default strings");
                    }
                    continue;
                }
                Entry translated = e.getValue();
                for (Map.Entry<String, String> item : translated.values.entrySet()) {
                    String value = item.getValue();
                    checkEscaping(where, value, problems);
                    if (!source.formatted) continue;
                    String english = source.type.equals("plurals") ? source.values.get("other") : source.values.get(item.getKey());
                    if (english == null) {
                        problems.add(where + ": item " + item.getKey() + " not in the default strings");
                        continue;
                    }
                    if (!placeholders(english).equals(placeholders(value))) {
                        problems.add(where + ": placeholders " + placeholders(value) + " differ from " + placeholders(english));
                    }
                    if (!dir.getName().equals("values-de")
                            && unescaped(value).equals(unescaped(english))
                            && !SAME_IN_ENGLISH.contains(english)
                            && isLongProse(english)) {
                        problems.add(where + ": long prose left in English: \"" + english + "\"");
                    }
                    if (TIGHT_LABELS.contains(e.getKey()) && !fitsTightLabel(english, value)) {
                        problems.add(where + ": \"" + value + "\" is too long for the label \"" + english + "\"");
                    }
                }
            }
        }
        assertTrue(String.join("\n", problems), problems.isEmpty());
    }

    private static boolean onlyReferences(Element array) {
        NodeList items = array.getElementsByTagName("item");
        for (int i = 0; i < items.getLength(); i++) {
            if (!items.item(i).getTextContent().trim().startsWith("@")) return false;
        }
        return true;
    }

    /** Default string names lint's MissingTranslation (an error in lint.xml) wants in every locale. */
    private static Set<String> needTranslation(File dir) throws Exception {
        Set<String> names = new java.util.TreeSet<>();
        File[] files = dir.listFiles((d, name) -> name.endsWith(".xml"));
        assertNotNull(files);
        DocumentBuilderFactory factory = DocumentBuilderFactory.newInstance();
        for (File file : files) {
            Element root = factory.newDocumentBuilder().parse(file).getDocumentElement();
            if (root.getAttribute("tools:ignore").contains("MissingTranslation")) continue;
            NodeList nodes = root.getChildNodes();
            for (int i = 0; i < nodes.getLength(); i++) {
                if (nodes.item(i).getNodeType() != Node.ELEMENT_NODE) continue;
                Element element = (Element) nodes.item(i);
                String type = element.getTagName();
                if (!type.equals("string") && !type.equals("plurals") && !type.equals("string-array")) continue;
                if ("false".equals(element.getAttribute("translatable"))) continue;
                if (element.getAttribute("tools:ignore").contains("MissingTranslation")) continue;
                if (!type.equals("string") && onlyReferences(element)) continue; // lint skips these too
                names.add(element.getAttribute("name"));
            }
        }
        return names;
    }

    @Test
    public void everyLocaleHasEveryTranslatableString() throws Exception {
        Set<String> defaults = needTranslation(new File("src/main/res/values"));
        List<String> problems = new ArrayList<>();
        File[] dirs = translatedDirs();
        assertTrue(dirs.length > 0);
        if (!isI18nCutStrict()) {
            assertTrue(!defaults.isEmpty());
            return;
        }
        for (File dir : dirs) {
            Set<String> translated = load(dir).keySet();
            for (String name : defaults) {
                if (!translated.contains(name)) problems.add(dir.getName() + "/" + name + ": missing");
            }
        }
        assertTrue(String.join("\n", problems), problems.isEmpty());
    }

    /** The widget, a stream's notes and what is said after sleep have only toasts, and Android 12 and later cut one after two lines, about this many columns. */
    @Test
    public void whatOnlyAToastSaysFitsTwoLinesInEveryLanguage() throws Exception {
        List<File> dirs = new ArrayList<>(java.util.Arrays.asList(translatedDirs()));
        dirs.add(new File("src/main/res/values"));
        for (File dir : dirs) {
            Map<String, Entry> strings = load(dir);
            for (String name : new String[] {"widget_wake_away", "widget_wake_no_mac", "widget_wake_failed", "widget_wake_sent",
                    "scut_pc_gone", "wol_disabled", "stream_wifi_direct_stopped", "stream_wifi_direct_miracast",
                    "quick_suspend_not_paused_for_sleep", "quick_suspend_not_paused_for_sleep_named"}) {
                Entry entry = strings.get(name);
                assertNotNull(dir.getName() + ": " + name, entry);
                for (String text : entry.values.values()) {
                    // The longest anti-cheat's name the PC sends (core/session quick_suspend/policy.rs).
                    String filled = name.endsWith("_named") ? "nProtect GameGuard" : "";
                    assertTrue(dir.getName() + ": " + name, width(text.replace("%1$s", filled)) <= 90);
                }
            }
        }
    }

    @Test
    public void tightLabelsExistInTheDefaultStrings() throws Exception {
        Map<String, Entry> defaults = load(new File("src/main/res/values"));
        for (String key : TIGHT_LABELS) {
            assertTrue(key, defaults.containsKey(key) && defaults.get(key).type.equals("string"));
        }
    }

    @Test
    public void checksCatchBrokenTranslations() {
        assertTrue(placeholders("%1$d of %2$d games").equals(placeholders("%2$d spośród %1$d")));
        assertTrue(!placeholders("%1$s failed").equals(placeholders("échec")));
        assertTrue(!placeholders("%d taps").equals(placeholders("%s taps")));
        assertTrue(BARE_APOSTROPHE.matcher("l'hôte").find());
        assertTrue(!BARE_APOSTROPHE.matcher("l\\'hôte").find());
        assertTrue(fitsTightLabel("Add", "Hinzufügen"));
        assertTrue(fitsTightLabel("Save", "保存"));
        assertTrue(!fitsTightLabel("Help", "Ayuda y documentación completa"));
        assertTrue(width("設定") == 4);
        assertTrue(isLongProse("The camera could not start. Type the address instead."));
        assertTrue(isLongProse("Show the pairing QR code on the PC’s Devices page and scan it to add and pair the PC at once."));
        assertTrue(!isLongProse("Only for this game"));
        assertTrue(!isLongProse("%1$s · %2$s · %3$s"));
        assertTrue(!isLongProse("Frame Rate Target Control"));
        assertTrue(unescaped("l\\'hôte").equals("l'hôte"));
    }
}
