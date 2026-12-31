/**
 * Robolectric test for {@link ConsoleRepository}'s Android-preferences-backed {@link WakeTargets}
 * persistence, split from {@link ConsoleRepositoryTest} so the other 28 tests run as pure JUnit.
 */
package com.limelight.nativeapi;

import static com.limelight.nativeapi.NativeApiFixtures.game;
import static com.limelight.nativeapi.NativeApiFixtures.library;
import static com.limelight.nativeapi.NativeApiFixtures.nativeHost;
import static com.limelight.nativeapi.NativeApiFixtures.ok;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertSame;

import android.app.Application;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.wol.WakeTargets;

import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.File;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class ConsoleRepositoryWakeTest {
    @Rule public TemporaryFolder temporary = new TemporaryFolder();

    private final NativeApiFixtures.FakeTransport transport = new NativeApiFixtures.FakeTransport();
    private File repoDir;

    @Before
    public void setUp() throws Exception {
        ConsoleRepository.resetForTests();
        repoDir = temporary.newFolder();
    }

    @After
    public void tearDown() {
        ConsoleRepository.resetForTests();
    }

    @Test
    public void aHostThatListsWakeHasItsTargetsStoredWhenItsFeaturesAreRead() throws Exception {
        WakeTargets wakeTargets = new WakeTargets(RuntimeEnvironment.getApplication());
        ConsoleRepository waking = new ConsoleRepository(repoDir, transport,
                computer -> HostEndpoint.of(computer, "unique", NativeApiFixtures.crypto()),
                computer -> null, () -> 5000L, wakeTargets);
        transport.reply("tower", "library", ok(library("t1",
                game("t-portal", 11, "Portal", "steam:400", false), game("t-zelda", 12, "Zelda", null, false))));
        transport.reply("tower", "session", ok(NativeApiFixtures.IDLE));
        transport.reply("tower", "capabilities", ok("{\"api_version\":1,\"features\":[\"library\",\"wake\"],"
                + "\"permissions\":{\"list\":true}}"));
        transport.reply("tower", "wake", ok("{\"revision\":1,\"primary\":\"02:3c:5a:b7:2d:6e\",\"targets\":["
                + "{\"mac\":\"02:e0:4c:68:00:01\",\"broadcasts\":[\"192.168.6.255\"]}]}"));
        List<ComputerDetails> hosts = Collections.singletonList(nativeHost("tower", "Tower", true));
        waking.refresh(hosts);
        waking.refresh(hosts);

        assertEquals(Arrays.asList("02:3c:5a:b7:2d:6e", "02:e0:4c:68:00:01"), wakeTargets.load("tower").macs);
        // Read along with the features, once per repository.
        assertEquals(1, Collections.frequency(transport.calls, "tower|wake"));

        ConsoleRepository.forgetHost(RuntimeEnvironment.getApplication(), "tower");
        assertSame(WakeTargets.Targets.NONE, wakeTargets.load("tower"));
    }
}
