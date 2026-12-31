package com.limelight.nativeapi;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;

import java.util.List;

/** The PC's problems as the shared policy answers them, in this app's words. */
@RunWith(RobolectricTestRunner.class)
public class StreamProblemsTest {
    @Test
    public void eachProblemIsAParagraphInThePcsOrderAndAnUnknownOneIsLeftOut() {
        android.content.res.Resources resources = RuntimeEnvironment.getApplication().getResources();
        StreamProblems two = StreamProblems.parse(
                "{\"problems\":[\"sound_stopped\",\"fan_noise\",\"controller_driver\"],\"reconnect\":true}");
        assertEquals(List.of("sound_stopped", "controller_driver"), two.names);
        assertTrue(two.reconnect);
        assertEquals(resources.getString(R.string.pc_problem_sound_stopped) + "\n\n"
                + resources.getString(R.string.pc_problem_controller_unavailable), two.text(resources));
        assertEquals("the next equal answer changes nothing", two, StreamProblems.parse(
                "{\"problems\":[\"sound_stopped\",\"controller_driver\"],\"reconnect\":true}"));
    }

    @Test
    public void aGameWindowThatIsGoneSaysSo() {
        var resources = RuntimeEnvironment.getApplication().getResources();
        StreamProblems gone = StreamProblems.parse("{\"problems\":[\"window_lost\"],\"reconnect\":true}");
        assertEquals(resources.getString(R.string.pc_problem_window_lost), gone.text(resources));
        assertTrue(gone.reconnect);
    }

    @Test
    public void controllerAdviceRequiresAnExplicitCause() {
        var resources = RuntimeEnvironment.getApplication().getResources();
        String report = "{\"problems\":[\"controller_driver\"],\"reconnect\":false}";
        assertEquals(resources.getString(R.string.pc_problem_controller_unavailable),
                StreamProblems.parse(report.replace("controller_driver", "controller_unavailable")).text(resources));
        assertEquals(resources.getString(R.string.pc_problem_controller_unavailable),
                StreamProblems.parse(report).text(resources));
        assertEquals(resources.getString(R.string.pc_problem_controller_admin),
                StreamProblems.parse(report.replace("controller_driver", "controller_admin")).text(resources));
        assertEquals(resources.getString(R.string.pc_problem_controller_driver),
                StreamProblems.parse(report.replace("controller_driver", "controller_repair")).text(resources));
    }

    private static final String TRYING = "{\"problems\":[],\"reconnect\":false,\"colour\":[{\"name\":\"read_as_hdr10\","
            + "\"display\":null,\"remedy\":\"hdr10_picture\",\"undo\":true,\"trial_id\":\"t-9\"}]}";

    @Test
    public void aColourLineHasItsTextAndTheButtonThatHelps() {
        android.content.res.Resources resources = RuntimeEnvironment.getApplication().getResources();
        StreamProblems offered = StreamProblems.parse("{\"problems\":[],\"reconnect\":false,\"colour\":["
                + "{\"name\":\"can_play_on\",\"display\":\"Living room TV\",\"remedy\":\"hdr_display\",\"undo\":false,"
                + "\"trial_id\":null},{\"name\":\"from_a_newer_policy\",\"display\":null,\"remedy\":null,\"undo\":false,"
                + "\"trial_id\":null}]}");
        assertNull("no paragraph among the others", offered.text(resources));
        assertFalse(offered.reconnect);
        assertEquals(1, offered.colours.size());
        StreamProblems.Colour line = offered.colours.get(0);
        assertEquals(resources.getString(R.string.pc_colour_can_play_on, "Living room TV"), line.text(resources));
        assertEquals("Play on Living room TV next time", line.button(resources));
        assertNull(line.trialId);

        StreamProblems trying = StreamProblems.parse(TRYING);
        assertEquals(resources.getString(R.string.library_undo), trying.colours.get(0).button(resources));
        assertEquals("t-9", trying.colours.get(0).trialId);
        assertEquals(trying, StreamProblems.parse(TRYING));
        assertFalse("another button is another answer", trying.equals(offered));

        StreamProblems.Colour plain = StreamProblems.parse("{\"problems\":[],\"reconnect\":false,\"colour\":["
                + "{\"name\":\"hdr_needs_real_display\",\"display\":null,\"remedy\":null,\"undo\":false,"
                + "\"trial_id\":null}]}").colours.get(0);
        assertEquals(resources.getString(R.string.pc_problem_hdr_needs_real_display), plain.text(resources));
        assertNull("the text alone says what to do", plain.button(resources));
    }

    @Test
    public void theSharedPolicyOffersTheRemedyToTheOwnerOnly() {
        for (boolean owner : new boolean[] {true, false}) {
            NativeStreamDoctor pc = NativeStreamDoctor.parse(com.limelight.nvstream.jni.Json.parseObject(
                    "{\"schema_version\":1,\"session_active\":true,\"caller_is_owner\":" + owner + ",\"window_seconds\":30,"
                            + "\"encoder\":null,\"host_stages\":null,\"active_trials\":[],\"eligible_remedies\":["
                            + "{\"id\":\"hdr10_picture\",\"configurable\":true}],"
                            + "\"problems\":[\"hdr_picture_unlabelled\"]}"));
            List<StreamProblems.Colour> lines = StreamProblems.coloursOf(pc);
            assertEquals(1, lines.size());
            assertEquals(owner ? NativeStreamDoctor.HDR10_PICTURE : null, lines.get(0).remedy);
            assertTrue("a device without the picture", StreamProblems.of(pc, false, true, true, true).colours.isEmpty());
        }
    }

    @Test
    public void aControllerGamesCannotSeeHasTheButtonForTheTypeTheySee() {
        android.content.res.Resources resources = RuntimeEnvironment.getApplication().getResources();
        String answer = "{\"schema_version\":1,\"session_active\":true,\"caller_is_owner\":true,\"window_seconds\":30,"
                + "\"encoder\":null,\"host_stages\":null,\"active_trials\":[],\"eligible_remedies\":["
                + "{\"id\":\"xinput_pad\",\"configurable\":true}],\"problems\":[\"xbox_controller_unseen\"]}";
        NativeStreamDoctor pc = NativeStreamDoctor.parse(com.limelight.nvstream.jni.Json.parseObject(answer));
        StreamProblems page = StreamProblems.of(pc, true, true, true, true);
        assertFalse("a new stream has the same type", page.reconnect);
        assertEquals(1, page.colours.size());
        StreamProblems.Colour line = page.colours.get(0);
        assertEquals(resources.getString(R.string.pc_pad_unseen), line.text(resources));
        assertEquals(resources.getString(R.string.pc_pad_button), line.button(resources));
        assertEquals(NativeStreamDoctor.XINPUT_PAD, line.remedy);
        assertTrue("nobody plays with a controller here",
                StreamProblems.of(pc, true, true, true, false).colours.isEmpty());
        StreamProblems refused = StreamProblems.parse("{\"problems\":[],\"reconnect\":false,\"colour\":["
                + "{\"name\":\"pads_full\"},{\"name\":\"pad_needs_setup\"}]}");
        assertEquals(resources.getString(R.string.pc_pads_full), refused.colours.get(0).text(resources));
        assertEquals(resources.getString(R.string.pc_pad_needs_setup), refused.colours.get(1).text(resources));
        assertNull("nothing to press", refused.colours.get(0).button(resources));
        for (String name : new String[] {"controller_unseen", "xbox_stand_in"}) {
            assertEquals(List.of(name), StreamProblems.parse("{\"problems\":[\"" + name + "\"],\"reconnect\":false}").names);
        }
    }

    @Test
    public void onlyAPictureThatStoppedOrLostItsDisplayOrWindowIsAStrugglingStream() {
        String answer = "{\"schema_version\":1,\"session_active\":true,\"caller_is_owner\":true,\"window_seconds\":30,"
                + "\"encoder\":null,\"host_stages\":null,\"active_trials\":[],\"eligible_remedies\":[],\"problems\":[\"%s\"]}";
        for (String name : List.of("picture_stopped", "display_lost", "window_lost", "sound_stopped", "controller_admin", "input_blocked", "games_on_monitor")) {
            StreamProblems page = StreamProblems.of(NativeStreamDoctor.parse(com.limelight.nvstream.jni.Json.parseObject(
                    String.format(answer, name))), true, true, true, true);
            assertEquals(List.of(name), page.names);
            assertEquals(name, name.equals("picture_stopped") || name.equals("display_lost") || name.equals("window_lost"), page.pictureGone());
        }
        assertFalse(StreamProblems.NONE.pictureGone());
    }

    @Test
    public void nothingWrongSaysNothing() {
        for (String answer : new String[] {null, "{\"problems\":[],\"reconnect\":false}",
                "{\"problems\":[\"fan_noise\"],\"reconnect\":true}"}) {
            StreamProblems none = StreamProblems.parse(answer);
            assertSame(StreamProblems.NONE, none);
            assertNull(none.text(RuntimeEnvironment.getApplication().getResources()));
            assertFalse(none.reconnect);
        }
    }
}
