package com.limelight;

import android.app.Application;
import android.content.res.Configuration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Locale;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/** The way to a first PC and the Wake-on-LAN help: plain sentences for any device, and the app a PC needs by its name and address. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class GuideTextTest {
    private final Application app = RuntimeEnvironment.getApplication();

    private static void plain(String name, String text) {
        // A TV, a handheld or a Shield is "this device"; pairing is the same with every host.
        for (String word : new String[] {"Android", "Rubylight", "Apollo", "Sunshine", "Vibepollo"}) {
            assertFalse(name + " names " + word, text.contains(word));
        }
        for (String line : text.split("\n")) {
            assertFalse(name + " is a numbered list: " + line, line.trim().matches("\\d+\\..*"));
        }
    }

    @Test
    public void pairingIsSaidForEveryPlatformAndHost() {
        plain("guide_pair", app.getString(R.string.guide_pair));
        plain("first_run_pair", app.getString(R.string.first_run_pair));
    }

    /** Whoever has nothing on the PC yet: where to get the app for it, and that others work too. */
    @Test
    public void theFirstStepSaysWhereToGetThePcsAppInEveryLanguage() {
        for (String language : new String[] {"en", "de", "es", "fr", "it", "ja", "ko", "pl", "pt-BR", "ru", "tr", "uk", "vi",
                "zh-CN", "zh-TW"}) {
            Configuration config = new Configuration(app.getResources().getConfiguration());
            config.setLocale(Locale.forLanguageTag(language));
            String hint = app.createConfigurationContext(config).getString(R.string.first_run_step_app);
            for (String name : new String[] {"rubylight.de", "Apollo", "Rubylight", "Sunshine", "Vibepollo"}) {
                assertTrue(language + ": " + hint, hint.contains(name));
            }
        }
    }

    @Test
    public void theWakeOnLanHelpSaysWhatItDoesAndNeedsInTwoSentences() {
        String help = app.getString(R.string.wol_help_text);
        plain("wol_help_text", help);
        assertEquals(help, 2, help.trim().split("(?<=\\.)\\s+").length);
    }
}
