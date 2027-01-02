package com.limelight.preferences;

import android.app.Application;
import android.content.Intent;
import android.content.ServiceConnection;
import android.widget.TextView;
import android.view.inputmethod.EditorInfo;
import com.google.android.material.textfield.TextInputLayout;
import com.limelight.R;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import java.util.concurrent.LinkedBlockingQueue;
import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class AddComputerInputTest {
    public static class Screen extends AddComputerManually {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) { return true; }
        @Override public void unbindService(ServiceConnection connection) { }
    }
    public static class UnavailableScreen extends Screen {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) { return false; }
    }

    @Test public void tailscalePeersNeedNoLocalDiscoveryOrExplicitPort() {
        for (String host : new String[]{"100.64.1.2", "fd7a:115c:a1e0::17", "my-pc.tail1234.ts.net", "my-pc"}) {
            AddComputerManually.HostPort parsed = AddComputerManually.parseHostInput(host);
            assertNotNull(host, parsed);
            assertEquals(host, parsed.host.replace("[", "").replace("]", ""));
            assertEquals(-1, parsed.port);
        }
    }

    @Test public void unavailableDiscoveryDoesNotLeaveSubmitDisabled() {
        try (var controller = Robolectric.buildActivity(UnavailableScreen.class).setup()) {
            UnavailableScreen activity = controller.get();
            ((TextView) activity.findViewById(R.id.hostTextView)).setText("pc.local");
            activity.findViewById(R.id.addPcButton).performClick();
            TextInputLayout input = activity.findViewById(R.id.host_input);
            assertEquals(activity.getString(R.string.add_pc_service_unavailable), input.getError());
            assertTrue(activity.findViewById(R.id.addPcButton).isEnabled());
        }
    }

    /** Paired from here, a PC opens on its games as it does from the list of PCs; a link's own screen leaves to that list. */
    @Test public void aPcPairedFromHereOpensOnItsGames() {
        com.limelight.nvstream.http.ComputerDetails classic =
                addedPc(com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
        com.limelight.nvstream.http.ComputerDetails home =
                com.limelight.nativeapi.NativeApiFixtures.nativeHost("tower", "Tower", true);
        for (com.limelight.nvstream.http.ComputerDetails pc : java.util.List.of(classic, home)) {
            for (boolean alone : new boolean[]{false, true}) {
                try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
                    Screen activity = controller.get();
                    org.robolectric.shadows.ShadowActivity screen = org.robolectric.Shadows.shadowOf(activity);
                    screen.setIsTaskRoot(alone);
                    com.limelight.computers.HostActions.Callbacks callbacks = ReflectionHelpers.getField(
                            ReflectionHelpers.getField(activity, "hostActions"), "callbacks");
                    callbacks.onPaired(pc);
                    assertTrue(activity.isFinishing());
                    android.content.Intent next = screen.getNextStartedActivity();
                    if (alone) {
                        assertNull(next);
                        continue;
                    }
                    assertEquals((pc == home ? com.limelight.console.ConsoleHomeActivity.class : com.limelight.AppView.class)
                            .getName(), next.getComponent().getClassName());
                    if (pc == classic) assertEquals("added", next.getStringExtra(com.limelight.AppView.UUID_EXTRA));
                    assertNull(screen.getNextStartedActivity());
                }
            }
        }
    }

    @Test public void invalidInputStaysInlineAndEditingClearsTheError() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            TextView field = activity.findViewById(R.id.hostTextView);
            TextInputLayout input = activity.findViewById(R.id.host_input);
            activity.findViewById(R.id.addPcButton).performClick();
            assertEquals(activity.getString(R.string.addpc_enter_ip), input.getError());
            field.setText("pc.local:65536");
            assertNull(input.getError());
            field.onEditorAction(EditorInfo.IME_ACTION_DONE);
            assertEquals(activity.getString(R.string.add_pc_port_error), input.getError());
            assertEquals("pc.local:65536", field.getText().toString());
            field.setText("bad host");
            assertNull(input.getError());
            field.onEditorAction(EditorInfo.IME_ACTION_DONE);
            assertEquals(activity.getString(R.string.add_pc_address_error), input.getError());
            LinkedBlockingQueue<?> queue = ReflectionHelpers.getField(activity, "computersToAdd");
            assertTrue(queue.isEmpty());
        }
    }

    @Test public void repeatedImeAndButtonSubmissionsQueueOnlyOneRequest() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            TextView field = activity.findViewById(R.id.hostTextView);
            field.setText("  pc.local:47989  ");
            field.onEditorAction(EditorInfo.IME_ACTION_DONE);
            field.onEditorAction(EditorInfo.IME_ACTION_DONE);
            activity.findViewById(R.id.addPcButton).performClick();
            LinkedBlockingQueue<?> queue = ReflectionHelpers.getField(activity, "computersToAdd");
            assertEquals(1, queue.size());
            assertEquals("pc.local:47989", queue.peek());
            assertFalse(activity.findViewById(R.id.addPcButton).isEnabled());
        }
    }

    private static final String LINK = "rubylight://pair?v=1&host=192.168.6.2&port=47989&otp=4821&pass=hunter2&fp="
            + "00".repeat(32) + "&name=Wohnzimmer";

    private static Intent fromLink() {
        return new Intent(RuntimeEnvironment.getApplication(), Screen.class).putExtra(AddComputerManually.EXTRA_FROM_LINK, true);
    }

    @Test public void restoringTheFormKeepsOnlyThePcAddress() {
        for (String entered : new String[] {"desk.local:47989", LINK, "Pair this PC " + LINK,
                com.limelight.nvstream.http.InviteLink.PREFIX + "one-time-code"}) {
            android.os.Bundle state = new android.os.Bundle();
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                TextView field = controller.get().findViewById(R.id.hostTextView);
                field.setText(entered);
                assertFalse(field.isSaveEnabled());
                controller.saveInstanceState(state);
            }
            try (var restored = Robolectric.buildActivity(Screen.class).setup(state)) {
                TextView field = restored.get().findViewById(R.id.hostTextView);
                assertEquals(entered.equals("desk.local:47989") ? entered : "", field.getText().toString());
                assertTrue(queue(restored.get()).isEmpty());
            }
        }
    }

    /** The dark theme coming on, or Android closing the app, while the PC is looked for: the address is asked again. */
    @Test public void aRecreatedScreenGoesOnAddingTheAddress() {
        LinkGate.reset();
        android.os.Bundle state = new android.os.Bundle();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            ((TextView) controller.get().findViewById(R.id.hostTextView)).setText(" pc.local ");
            controller.get().findViewById(R.id.addPcButton).performClick();
            controller.saveInstanceState(state);
        }
        try (var restored = Robolectric.buildActivity(Screen.class).setup(state)) {
            assertEquals("pc.local", queue(restored.get()).peek());
            assertEquals(1, queue(restored.get()).size());
            assertFalse(restored.get().findViewById(R.id.addPcButton).isEnabled());
        }
        LinkGate.reset();
    }

    /** The same with the PC found and its PIN next, or waiting for the screen to come back. */
    @Test public void aRecreatedScreenGoesOnPairingAFoundPc() {
        LinkGate.reset();
        for (boolean waiting : new boolean[] {false, true}) {
            android.os.Bundle state = new android.os.Bundle();
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                Screen activity = controller.get();
                ((TextView) activity.findViewById(R.id.hostTextView)).setText("pc.local");
                activity.findViewById(R.id.addPcButton).performClick();
                ReflectionHelpers.callInstanceMethod(activity, "setSubmitting",
                        ReflectionHelpers.ClassParameter.from(boolean.class, false));
                if (waiting) {
                    controller.pause();
                    activity.addedByAddress(addedPc(com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED));
                } else {
                    // The PIN's panel, without the worker behind it.
                    ReflectionHelpers.setField(ReflectionHelpers.getField(activity, "hostActions"), "pairingThread",
                            new Thread());
                }
                controller.saveInstanceState(state);
            }
            try (var restored = Robolectric.buildActivity(Screen.class).setup(state)) {
                assertEquals("waiting: " + waiting, "pc.local", queue(restored.get()).peek());
            }
        }
        LinkGate.reset();
    }

    /** A link's PIN outlives a configuration change in memory, and never reaches the saved state. */
    @Test public void aConfigurationChangeKeepsALinkOnItsWayOutOfTheSavedState() {
        LinkGate.reset();
        LinkGate.confirm(LINK);
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            Screen first = controller.get();
            assertEquals(LINK, queue(first).peek());
            android.os.Bundle state = new android.os.Bundle();
            controller.saveInstanceState(state);
            assertFalse(state.toString().contains("hunter2"));
            assertFalse(state.getBoolean("adding"));
            controller.recreate();
            assertNotSame(first, controller.get());
            assertEquals(LINK, queue(controller.get()).peek());
            assertEquals(1, queue(controller.get()).size());
            assertNull(((TextInputLayout) controller.get().findViewById(R.id.host_input)).getError());
        }
        LinkGate.reset();
    }

    /** Android closed the app meanwhile: the PIN is gone with it, and the form says how to go on. */
    @Test public void aLinkLostWithTheAppIsAskedForAgain() {
        for (String link : new String[] {LINK, com.limelight.nvstream.http.InviteLink.PREFIX + "one-time-code"}) {
            LinkGate.reset();
            android.os.Bundle state = new android.os.Bundle();
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                ReflectionHelpers.setField(controller.get(), "requested", link);
                ReflectionHelpers.callInstanceMethod(controller.get(), "setSubmitting",
                        ReflectionHelpers.ClassParameter.from(boolean.class, true));
                controller.saveInstanceState(state);
            }
            assertFalse(state.toString().contains("hunter2"));
            assertFalse(state.toString().contains("one-time-code"));
            try (var restored = Robolectric.buildActivity(Screen.class).setup(state)) {
                Screen activity = restored.get();
                assertTrue(queue(activity).isEmpty());
                TextInputLayout input = activity.findViewById(R.id.host_input);
                assertEquals(activity.getString(R.string.addpc_link_ended), input.getError());
                assertTrue(activity.findViewById(R.id.addPcButton).isEnabled());
            }
        }
        LinkGate.reset();
    }

    /** The PC takes the PIN out of a link with the first request: the same link again would only be refused. */
    @Test public void aLinkWhosePairingBeganIsNotSentAgain() {
        LinkGate.reset();
        LinkGate.confirm(LINK);
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            Screen activity = controller.get();
            assertEquals(LINK, queue(activity).peek());
            ReflectionHelpers.setField(ReflectionHelpers.getField(activity, "hostActions"), "pairingThread", new Thread());
            ReflectionHelpers.callInstanceMethod(activity, "setSubmitting",
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
            controller.recreate();
            assertTrue(queue(controller.get()).isEmpty());
            assertEquals(activity.getString(R.string.addpc_link_ended),
                    ((TextInputLayout) controller.get().findViewById(R.id.host_input)).getError());
        }
        LinkGate.reset();
    }

    /** Confirming another link brings this screen back, made again: the PC the player just chose is the one to pair. */
    @Test public void aNewlyConfirmedLinkReplacesTheOneOnItsWay() {
        LinkGate.reset();
        LinkGate.confirm(LINK);
        String newer = LINK.replaceFirst("host=[^&]+", "host=10.0.0.3");
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            assertEquals(LINK, queue(controller.get()).peek());
            LinkGate.confirm(newer);
            controller.recreate();
            assertEquals(1, queue(controller.get()).size());
            assertEquals(newer, queue(controller.get()).peek());
        }
        LinkGate.reset();
    }

    /** A pairing that failed starts again only when the player says so. */
    @Test public void aFailedPairingIsNotTriedAgainByARecreatedScreen() {
        LinkGate.reset();
        android.os.Bundle state = new android.os.Bundle();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            ((TextView) activity.findViewById(R.id.hostTextView)).setText("pc.local");
            activity.findViewById(R.id.addPcButton).performClick();
            ReflectionHelpers.callInstanceMethod(activity, "setSubmitting",
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
            ReflectionHelpers.callInstanceMethod(ReflectionHelpers.getField(activity, "hostActions"), "showPairingFailure",
                    ReflectionHelpers.ClassParameter.from(CharSequence.class, "PIN rejected."),
                    ReflectionHelpers.ClassParameter.from(Runnable.class, (Runnable) () -> { }));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertTrue(org.robolectric.shadows.ShadowDialog.getLatestDialog().isShowing());
            controller.saveInstanceState(state);
        }
        try (var restored = Robolectric.buildActivity(Screen.class).setup(state)) {
            assertTrue(queue(restored.get()).isEmpty());
            assertEquals("pc.local", ((TextView) restored.get().findViewById(R.id.hostTextView)).getText().toString());
        }
        LinkGate.reset();
    }

    private static final String INVITE = "rubylight://invite#v=1&k=" + "01".repeat(32) + "&id=0123ABCD-ef&fp="
            + "ab".repeat(32) + "&name=Wohnzimmer&exp=4102444800&perm=controller&ports=47989,47984,48010,47998,48000,47999,0";

    /** The add thread, with a PC service behind it that nothing should ask here. */
    private static void work(Screen activity) {
        ReflectionHelpers.setField(activity, "managerBinder",
                new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() { });
        ReflectionHelpers.callInstanceMethod(activity, "startAddThread");
    }

    /** Waits for a worker's answer: the connecting message may still be up. */
    private static void awaitMessage(String expected) throws Exception {
        long deadline = System.currentTimeMillis() + 5000;
        while (true) {
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            android.app.Dialog dialog = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            TextView text = dialog == null || !dialog.isShowing() ? null : dialog.findViewById(android.R.id.message);
            String shown = text == null ? null : text.getText().toString();
            if (expected.equals(shown)) return;
            if (System.currentTimeMillis() > deadline) assertEquals(expected, shown);
            Thread.sleep(10);
        }
    }

    /** An invite works once: the screen in the old one's place waits for the answer instead of asking the PC again. */
    @Test public void aRecreatedScreenWaitsForTheInviteAlreadyOnItsWay() throws Exception {
        LinkGate.reset();
        java.util.concurrent.atomic.AtomicInteger asked = new java.util.concurrent.atomic.AtomicInteger();
        java.util.concurrent.CountDownLatch answer = new java.util.concurrent.CountDownLatch(1);
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen first = controller.get();
            AddComputerManually.KeptLink kept = new androidx.lifecycle.ViewModelProvider(first)
                    .get(AddComputerManually.KeptLink.class);
            kept.redeem(com.limelight.nvstream.http.InviteLink.parse(INVITE).text, ignored -> true, () -> {
                asked.incrementAndGet();
                answer.await();
                return addedPc(com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
            });
            work(first);
            ((TextView) first.findViewById(R.id.hostTextView)).setText(INVITE);
            first.findViewById(R.id.addPcButton).performClick();

            controller.recreate();
            Screen second = controller.get();
            assertNotSame(first, second);
            assertEquals(INVITE, queue(second).peek());
            work(second);
            answer.countDown();
            awaitMessage(second.getString(R.string.invite_accepted, "Desk"));
            assertEquals(1, asked.get());
        }
        LinkGate.reset();
    }

    /** The screen that asked may close: the try itself keeps the service that saves the PC of a spent invite. */
    @Test public void aTryHoldsThePcServiceUntilItEnds() {
        java.util.List<ServiceConnection> held = new java.util.ArrayList<>();
        android.content.Context app = new android.content.ContextWrapper(RuntimeEnvironment.getApplication()) {
            @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) {
                assertEquals(com.limelight.computers.ComputerManagerService.class.getName(),
                        intent.getComponent().getClassName());
                return held.add(connection);
            }
            @Override public void unbindService(ServiceConnection connection) {
                assertTrue(held.remove(connection));
            }
        };
        boolean[] asked = {false};
        assertThrows(com.limelight.computers.InternetPlay.Unreachable.class, () -> AddComputerManually.redeem(app, INVITE,
                new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() {
                    @Override public boolean inviteClaimsKnownPc(com.limelight.nvstream.http.InviteLink invite) {
                        asked[0] = true;
                        assertEquals("held while the PC is asked", 1, held.size());
                        return true;
                    }
                }));
        assertTrue(asked[0]);
        assertTrue("let go at the end", held.isEmpty());
    }

    /** Back during a try, then the same link from the chat again: a second try would only hear "already used". */
    @Test public void anInviteOpenedAgainWaitsForTheTryStillRunning() throws Exception {
        java.util.concurrent.CountDownLatch answer = new java.util.concurrent.CountDownLatch(1);
        com.limelight.nvstream.http.ComputerDetails pc =
                addedPc(com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
        AddComputerManually.KeptLink first = new AddComputerManually.KeptLink();
        AddComputerManually.KeptLink second = new AddComputerManually.KeptLink();
        first.redeem("invite", ignored -> true, () -> {
            answer.await();
            return pc;
        });
        first.leave();
        first.redeem("another invite", ignored -> true, () -> pc);
        java.util.concurrent.Callable<com.limelight.nvstream.http.ComputerDetails> again = () -> {
            throw new AssertionError("asked twice");
        };
        java.util.concurrent.FutureTask<?> waited = second.redeem("invite", ignored -> true, again);
        // The first screen is closed only after the second one opened.
        first.leave();
        answer.countDown();
        assertSame(pc, waited.get(5, java.util.concurrent.TimeUnit.SECONDS));
        assertSame("until the player is told", waited, second.redeem("invite", ignored -> true, again));
        second.told();
        assertNotSame(waited, second.redeem("invite", ignored -> true, () -> pc));
        second.told();
        first.redeem("another invite", ignored -> true, () -> pc);
        first.told();
    }

    /** The PC of a try left with Back was removed since: "It is on your list now" would be wrong. */
    @Test public void anInviteWhosePcIsGoneIsOpenedAgain() throws Exception {
        com.limelight.nvstream.http.ComputerDetails pc =
                addedPc(com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
        AddComputerManually.KeptLink kept = new AddComputerManually.KeptLink();
        java.util.concurrent.FutureTask<?> first = kept.redeem("invite", ignored -> true, () -> pc);
        assertSame(pc, first.get(5, java.util.concurrent.TimeUnit.SECONDS));
        assertSame("nobody left it", first, kept.redeem("invite", ignored -> false, () -> pc));
        kept.leave();
        assertSame("still listed", first, kept.redeem("invite", listed -> listed == pc, () -> pc));
        kept.leave();
        assertNotSame(first, kept.redeem("invite", ignored -> false, () -> pc));
        kept.told();
    }

    /** Back, the network repaired, the invite sent again: the answer to the first try is not the answer to this one. */
    @Test public void anInviteThatFailedAfterBackIsTriedAgain() throws Exception {
        LinkGate.reset();
        java.util.concurrent.Semaphore asked = new java.util.concurrent.Semaphore(0);
        java.util.concurrent.Semaphore answer = new java.util.concurrent.Semaphore(0);
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            ReflectionHelpers.setField(activity, "managerBinder",
                    new com.limelight.computers.ComputerManagerService().new ComputerManagerBinder() {
                @Override public boolean inviteClaimsKnownPc(com.limelight.nvstream.http.InviteLink invite) {
                    asked.release();
                    answer.acquireUninterruptibly();
                    return true;
                }
            });
            ReflectionHelpers.callInstanceMethod(activity, "startAddThread");
            ((TextView) activity.findViewById(R.id.hostTextView)).setText(INVITE);
            for (String attempt : new String[] {"first", "second"}) {
                activity.findViewById(R.id.addPcButton).performClick();
                assertTrue(attempt + " try is sent", asked.tryAcquire(5, java.util.concurrent.TimeUnit.SECONDS));
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                java.util.concurrent.FutureTask<?> sent = ReflectionHelpers.getField(
                        ReflectionHelpers.getField(activity, "kept"), "redeem");
                org.robolectric.shadows.ShadowDialog.getLatestDialog().onBackPressed();
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                answer.release();
                assertThrows(java.util.concurrent.ExecutionException.class,
                        () -> sent.get(5, java.util.concurrent.TimeUnit.SECONDS));
            }
        }
        LinkGate.reset();
    }

    /** A try that failed while the screen was made again has not been told yet: it is the answer, not a reason to ask. */
    @Test public void aFailureNobodyLeftIsStillTheAnswer() throws Exception {
        AddComputerManually.KeptLink kept = new AddComputerManually.KeptLink();
        java.util.concurrent.FutureTask<?> failed = kept.redeem("invite", ignored -> true, () -> {
            throw new java.io.IOException("no network");
        });
        assertThrows(java.util.concurrent.ExecutionException.class,
                () -> failed.get(5, java.util.concurrent.TimeUnit.SECONDS));
        assertSame(failed, kept.redeem("invite", ignored -> true, () -> null));
        kept.told();
    }

    /** Android makes a stopped screen again from what it saved when it stopped, whatever was answered since. */
    @Test public void anInviteAnsweredInTheBackgroundIsNotSentAgain() {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            ((TextView) activity.findViewById(R.id.hostTextView)).setText(INVITE);
            activity.findViewById(R.id.addPcButton).performClick();
            controller.saveInstanceState(new android.os.Bundle());
            AddComputerManually.KeptLink kept = new androidx.lifecycle.ViewModelProvider(activity)
                    .get(AddComputerManually.KeptLink.class);
            assertEquals(INVITE, ReflectionHelpers.getField(kept, "text"));
            ReflectionHelpers.callInstanceMethod(activity, "setSubmitting",
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
            assertNull(ReflectionHelpers.getField(kept, "text"));
        }
        LinkGate.reset();
    }

    private static LinkedBlockingQueue<?> queue(Screen activity) {
        return ReflectionHelpers.getField(activity, "computersToAdd");
    }

    @Test public void aConfirmedLinkGoesThroughTheExistingFlowOnce() {
        LinkGate.reset();
        LinkGate.confirm(LINK);
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            assertEquals(LINK, queue(controller.get()).peek());
            assertTrue("a link from outside waits for this request", LinkGate.held());
        }
        assertFalse("the screen leaving lets go", LinkGate.held());
        // Back from Recents or recreated: the mark is there, the link is not.
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            assertTrue(queue(controller.get()).isEmpty());
        }
    }

    @Test public void aSecondLinkReachesTheScreenAnEarlierOneLeftOpen() {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            assertTrue(queue(controller.get()).isEmpty());
            // Android brings the old task back for a new link: no onCreate, and no new intent.
            controller.pause().stop();
            LinkGate.confirm(LINK);
            controller.restart().resume();
            assertEquals(LINK, queue(controller.get()).peek());
            assertTrue("the link went on its way, not left to block later ones", LinkGate.held());
        }
        assertFalse(LinkGate.held());
    }

    @Test public void aScreenOpenedForALinkLeavesToThePcListWhateverBroughtItBack() {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            Screen activity = controller.get();
            org.robolectric.Shadows.shadowOf(activity).setIsTaskRoot(true);
            activity.finish();
            Intent next = org.robolectric.Shadows.shadowOf(activity).getNextStartedActivity();
            assertEquals(com.limelight.PcView.class.getName(), next.getComponent().getClassName());
        }
    }

    /** Opened by a link with the app closed, the PC list comes under the games, and opens them itself. */
    @Test public void anInviteAcceptedInAClosedAppGoesOnToItsGamesOverThePcList() throws Exception {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            Screen activity = controller.get();
            org.robolectric.shadows.ShadowActivity screen = org.robolectric.Shadows.shadowOf(activity);
            screen.setIsTaskRoot(true);
            activity.inviteAccepted("Desk", "desk-id");
            awaitMessage(activity.getString(R.string.invite_accepted, "Desk"));
            ((androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog())
                    .getButton(android.content.DialogInterface.BUTTON_POSITIVE).performClick();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertTrue(activity.isFinishing());
            Intent list = screen.getNextStartedActivity();
            assertEquals(com.limelight.PcView.class.getName(), list.getComponent().getClassName());
            assertEquals("desk-id", list.getStringExtra(com.limelight.PcView.EXTRA_GAMES_UUID));
            assertEquals("Desk", list.getStringExtra(com.limelight.PcView.EXTRA_GAMES_NAME));
            assertNull("the list opens them", screen.getNextStartedActivity());
        }
        LinkGate.reset();
    }

    @Test public void aNormalStartLeavesAConfirmedLinkAlone() {
        LinkGate.reset();
        LinkGate.confirm(LINK);
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            assertTrue(queue(controller.get()).isEmpty());
        }
        LinkGate.reset();
    }

    @Test public void aLinkWaitsBehindATypedAddressAndIsNotLostWhenItSucceeds() {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            ((TextView) activity.findViewById(R.id.hostTextView)).setText("pc.local");
            activity.findViewById(R.id.addPcButton).performClick();
            assertTrue(LinkGate.held());
            LinkGate.put(LINK);
            // Added: the screen closes, as it does after a typed address.
            activity.finish();
            controller.pause().stop().destroy();
            assertFalse(LinkGate.held());
            Intent asks = org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication()).getNextStartedActivity();
            assertEquals(PairLinkActivity.class.getName(), asks.getComponent().getClassName());
            assertEquals(LINK, LinkGate.take());
        }
    }

    /** The saved PC answers there but cannot be matched, so neither the firewall nor the network is to blame. */
    @Test public void aTypedAddressThatNoLongerMatchesTheSavedPcSaysToRemoveIt() throws Exception {
        com.limelight.computers.ComputerManagerService manager = new com.limelight.computers.ComputerManagerService();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            java.util.concurrent.CountDownLatch asked = new java.util.concurrent.CountDownLatch(1);
            java.util.concurrent.CountDownLatch answer = new java.util.concurrent.CountDownLatch(1);
            ReflectionHelpers.setField(activity, "managerBinder", manager.new ComputerManagerBinder() {
                @Override public com.limelight.computers.ComputerManagerService.LinkAdd addTypedComputer(
                        com.limelight.nvstream.http.ComputerDetails details) {
                    asked.countDown();
                    try {
                        answer.await(5, java.util.concurrent.TimeUnit.SECONDS);
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                    }
                    return com.limelight.computers.ComputerManagerService.LinkAdd.CERTIFICATE_MISMATCH;
                }
            });
            ReflectionHelpers.callInstanceMethod(activity, "startAddThread");
            activity.<TextView>findViewById(R.id.hostTextView).setText("pc.local");
            activity.findViewById(R.id.addPcButton).performClick();
            assertTrue(asked.await(5, java.util.concurrent.TimeUnit.SECONDS));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            controller.pause().stop().restart().resume();
            android.app.Dialog connecting = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(connecting.isShowing());
            answer.countDown();
            // What to do stands there at once: nothing of it waits behind another tap.
            String words = activity.getString(R.string.pc_another_answers);
            awaitMessage(words);
            assertNull(org.robolectric.shadows.ShadowDialog.getLatestDialog().findViewById(R.id.conn_error_details));
            assertFalse("the reply closes the replacement spinner", connecting.isShowing());
            assertFalse(activity.isFinishing());
            // Turned before it was read: the screen in its place says it again.
            android.app.Dialog first = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            controller.recreate();
            awaitMessage(words);
            assertNotSame(first, org.robolectric.shadows.ShadowDialog.getLatestDialog());
        }
    }

    /** The connection test that runs after no PC answered, without its server. */
    @org.robolectric.annotation.Implements(value = com.limelight.nvstream.jni.MoonBridge.class, isInAndroidSdk = false)
    public static class OpenNetwork {
        @org.robolectric.annotation.Implementation protected static void __staticInitializer__() { }
        @org.robolectric.annotation.Implementation
        public static int testClientConnectivity(String server, int port, int portFlags) { return 0; }
    }

    /** What to check stands there at once. A scanned code brings the PC's own address: that one needs no check. */
    @Test @Config(shadows = OpenNetwork.class)
    public void aPcThatDoesNotAnswerSaysWhatToCheck() throws Exception {
        com.limelight.computers.ComputerManagerService manager = new com.limelight.computers.ComputerManagerService();
        String scanned = LINK.replace("192.168.6.2", "203.0.113.7");
        for (String entered : new String[]{"203.0.113.7", scanned}) {
            LinkGate.reset();
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                Screen activity = controller.get();
                ReflectionHelpers.setField(activity, "managerBinder", manager.new ComputerManagerBinder() {
                    @Override public com.limelight.computers.ComputerManagerService.LinkAdd addTypedComputer(
                            com.limelight.nvstream.http.ComputerDetails details) {
                        return com.limelight.computers.ComputerManagerService.LinkAdd.UNREACHABLE;
                    }
                    @Override public com.limelight.computers.ComputerManagerService.LinkAdd addComputerForLink(
                            com.limelight.nvstream.http.ComputerDetails details,
                            com.limelight.nvstream.http.PairingLink link) {
                        return com.limelight.computers.ComputerManagerService.LinkAdd.UNREACHABLE;
                    }
                });
                ReflectionHelpers.callInstanceMethod(activity, "startAddThread");
                activity.<TextView>findViewById(R.id.hostTextView).setText(entered);
                activity.findViewById(R.id.addPcButton).performClick();
                String words = activity.getString(entered.equals(scanned) ? R.string.pair_connection_fix : R.string.addpc_fail);
                awaitMessage(words);
                assertTrue(words, words.contains("streaming app") && words.contains("\n"));
                assertNull(org.robolectric.shadows.ShadowDialog.getLatestDialog().findViewById(R.id.conn_error_details));
            }
        }
        LinkGate.reset();
    }

    /** The field's name and its example share the field: at the largest text size too, each keeps one line. */
    @Test @Config(qualifiers = "w360dp-h780dp-port-xhdpi")
    public void theExampleStaysOnOneLineAtTheLargestTextSize() {
        org.robolectric.RuntimeEnvironment.setFontScale(2f);
        try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
            TextView example = controller.get().findViewById(com.google.android.material.R.id.textinput_placeholder);
            assertEquals(controller.get().getString(R.string.addpc_example), example.getText().toString());
            assertEquals(1, example.getLineCount());
        } finally {
            org.robolectric.RuntimeEnvironment.setFontScale(1f);
        }
    }

    /** Only an address without a port is also asked beside its usual one. */
    @Test public void aTypedAddressSaysWhetherItNamedAPort() throws Exception {
        for (String typed : new String[] {"192.0.2.10", "192.0.2.10:47989"}) {
            com.limelight.computers.ComputerManagerService manager = new com.limelight.computers.ComputerManagerService();
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                Screen activity = controller.get();
                java.util.concurrent.LinkedBlockingQueue<Boolean> asked = new java.util.concurrent.LinkedBlockingQueue<>();
                ReflectionHelpers.setField(activity, "managerBinder", manager.new ComputerManagerBinder() {
                    @Override public com.limelight.computers.ComputerManagerService.LinkAdd addTypedComputer(
                            com.limelight.nvstream.http.ComputerDetails details) {
                        asked.add(details.typedWithoutPort);
                        return com.limelight.computers.ComputerManagerService.LinkAdd.CERTIFICATE_MISMATCH;
                    }
                });
                ReflectionHelpers.callInstanceMethod(activity, "startAddThread");
                activity.<TextView>findViewById(R.id.hostTextView).setText(typed);
                activity.findViewById(R.id.addPcButton).performClick();
                assertEquals(typed, typed.indexOf(':') < 0, asked.poll(5, java.util.concurrent.TimeUnit.SECONDS));
            }
        }
    }

    /**
     * Back on "Connecting to the PC" stops the attempt and keeps the screen with its address. A late answer from the
     * attempt, even one that swallowed the interrupt, neither closes the screen nor reports the PC added.
     */
    @Test public void backWhileConnectingKeepsTheAddressAndALateAnswerIsDropped() throws Exception {
        LinkGate.reset();
        java.util.concurrent.CountDownLatch asked = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch answer = new java.util.concurrent.CountDownLatch(1);
        com.limelight.computers.ComputerManagerService manager = new com.limelight.computers.ComputerManagerService();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            ReflectionHelpers.setField(activity, "managerBinder", manager.new ComputerManagerBinder() {
                @Override public com.limelight.computers.ComputerManagerService.LinkAdd addTypedComputer(
                        com.limelight.nvstream.http.ComputerDetails details) {
                    asked.countDown();
                    // An answer that comes anyway: the interrupt is swallowed.
                    while (true) {
                        try {
                            answer.await();
                            break;
                        } catch (InterruptedException ignored) {
                        }
                    }
                    details.state = com.limelight.nvstream.http.ComputerDetails.State.ONLINE;
                    return com.limelight.computers.ComputerManagerService.LinkAdd.ADDED;
                }
            });
            ReflectionHelpers.callInstanceMethod(activity, "startAddThread");
            Thread attempt = ReflectionHelpers.getField(activity, "addThread");
            TextView field = activity.findViewById(R.id.hostTextView);
            field.setText("pc.local");
            activity.findViewById(R.id.addPcButton).performClick();
            assertTrue(asked.await(5, java.util.concurrent.TimeUnit.SECONDS));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();

            android.app.Dialog spinner = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(spinner.isShowing());
            controller.pause().resume();
            assertSame("a pause alone keeps the same spinner", spinner, org.robolectric.shadows.ShadowDialog.getLatestDialog());
            spinner.onBackPressed();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse(spinner.isShowing());
            assertFalse("Add PC stays open", activity.isFinishing());
            assertEquals("pc.local", field.getText().toString());
            assertTrue(field.isEnabled());
            assertTrue(activity.findViewById(R.id.addPcButton).isEnabled());
            assertNotSame("a new thread takes the next address", attempt, ReflectionHelpers.getField(activity, "addThread"));

            answer.countDown();
            attempt.join(5000);
            assertFalse(attempt.isAlive());
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse("the late answer does not close the screen", activity.isFinishing());
            assertNull("nor says the PC was added", org.robolectric.shadows.ShadowToast.getLatestToast());
            assertTrue(field.isEnabled());
        }
        LinkGate.reset();
    }

    private static com.limelight.nvstream.http.ComputerDetails addedPc(
            com.limelight.nvstream.http.PairingManager.PairState pairState) {
        com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
        pc.uuid = "added";
        pc.name = "Desk";
        pc.state = com.limelight.nvstream.http.ComputerDetails.State.ONLINE;
        pc.activeAddress = new com.limelight.nvstream.http.ComputerDetails.AddressTuple("127.0.0.1", 1);
        pc.pairState = pairState;
        return pc;
    }

    /** One step instead of two: the PIN follows the address. Cancel leaves the added PC in the list, to pair later. */
    @Test public void aTypedAddressGoesStraightToThePin() throws Exception {
        LinkGate.reset();
        com.limelight.computers.ComputerManagerService manager = new com.limelight.computers.ComputerManagerService();
        try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
            Screen activity = controller.get();
            ReflectionHelpers.setField(activity, "managerBinder", manager.new ComputerManagerBinder() {
                @Override public String getUniqueId() { return "client"; }
                @Override public void waitForPollingStopped() {
                    try {
                        new java.util.concurrent.CountDownLatch(1).await();
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                    }
                }
            });
            activity.addedByAddress(addedPc(com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            Object actions = ReflectionHelpers.getField(activity, "hostActions");
            Thread worker = ReflectionHelpers.getField(actions, "pairingThread");
            androidx.appcompat.app.AlertDialog pin =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(pin.isShowing());
            assertEquals("Desk", ((TextView) pin.findViewById(R.id.pairing_cinema_pc)).getText().toString());
            assertFalse("the form waits under the PIN", activity.isFinishing());

            pin.findViewById(R.id.pairing_cinema_cancel).performClick();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            worker.join(5000);
            assertFalse(worker.isAlive());
            assertTrue(activity.isFinishing());
        }
        LinkGate.reset();
    }

    /** Home, a dark screen or the dark theme close the message without its OK: it comes back until it is answered. */
    @Test public void anAcceptedInviteIsToldUntilAnswered() throws Exception {
        LinkGate.reset();
        android.os.Bundle state = new android.os.Bundle();
        String told = RuntimeEnvironment.getApplication().getString(R.string.invite_accepted, "Desk");
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            controller.get().inviteAccepted("Desk", "desk-id");
            awaitMessage(told);
            controller.pause().stop();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse(org.robolectric.shadows.ShadowDialog.getLatestDialog().isShowing());
            controller.restart().resume();
            awaitMessage(told);
            controller.recreate();
            awaitMessage(told);
            controller.saveInstanceState(state);
        }
        try (var restored = Robolectric.buildActivity(Screen.class).setup(state)) {
            Screen activity = restored.get();
            awaitMessage(told);
            assertFalse(activity.isFinishing());
            ((androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog())
                    .getButton(android.content.DialogInterface.BUTTON_POSITIVE).performClick();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertTrue(activity.isFinishing());
            android.content.Intent games = org.robolectric.Shadows.shadowOf(activity).getNextStartedActivity();
            assertEquals("its games come next", com.limelight.AppView.class.getName(), games.getComponent().getClassName());
            assertEquals("desk-id", games.getStringExtra(com.limelight.AppView.UUID_EXTRA));
            assertEquals("Desk", games.getStringExtra(com.limelight.AppView.NAME_EXTRA));
        }
        LinkGate.reset();
    }

    /** Accepted while the screen is away: said when it is back, and a link that came meanwhile takes over. */
    @Test public void anInviteAcceptedInTheBackgroundIsToldOnReturn() throws Exception {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            Screen activity = controller.get();
            controller.pause().stop();
            activity.inviteAccepted("Desk", "desk-id");
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertNull(org.robolectric.shadows.ShadowDialog.getLatestDialog());
            controller.restart().resume();
            awaitMessage(activity.getString(R.string.invite_accepted, "Desk"));

            controller.pause();
            LinkGate.confirm(LINK);
            controller.resume();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse(org.robolectric.shadows.ShadowDialog.getLatestDialog().isShowing());
            assertFalse(activity.isFinishing());
            assertEquals(LINK, queue(activity).peek());
        }
        LinkGate.reset();
    }

    /** Why a link failed, answered while the player was elsewhere, survives the screen being made again. */
    @Test public void aFailureInTheBackgroundIsToldUntilAnswered() throws Exception {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            ((TextView) controller.get().findViewById(R.id.hostTextView)).setText(INVITE);
            controller.get().findViewById(R.id.addPcButton).performClick();
            controller.pause().stop();
            controller.get().addFailed("Could not join", "It was used already.");
            ReflectionHelpers.callInstanceMethod(controller.get(), "setSubmitting",
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
            controller.recreate();
            // Made again while it was away, it is still away: the message waits for the player's return.
            controller.restart().resume();
            Screen activity = controller.get();
            awaitMessage("It was used already.");
            assertTrue("not sent again", queue(activity).isEmpty());
            assertNull(((TextInputLayout) activity.findViewById(R.id.host_input)).getError());

            ((androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog())
                    .getButton(android.content.DialogInterface.BUTTON_POSITIVE).performClick();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse("the form stays for another try", activity.isFinishing());
            controller.recreate();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse("read once is enough", org.robolectric.shadows.ShadowDialog.getLatestDialog().isShowing());
        }
        LinkGate.reset();
    }

    /** A second link opens a screen over the first: back on that one, the first link's failure is old news. */
    @Test public void anOldFailureIsNotTakenForTheAnswerToANewerLink() throws Exception {
        for (boolean closedMeanwhile : new boolean[] {false, true}) {
            LinkGate.reset();
            android.os.Bundle state = new android.os.Bundle();
            android.os.Bundle secondState = new android.os.Bundle();
            var first = Robolectric.buildActivity(Screen.class).setup();
            try {
                ((TextView) first.get().findViewById(R.id.hostTextView)).setText(INVITE);
                first.get().findViewById(R.id.addPcButton).performClick();
                first.get().addFailed("Could not join", "It was used already.");
                ReflectionHelpers.callInstanceMethod(first.get(), "setSubmitting",
                        ReflectionHelpers.ClassParameter.from(boolean.class, false));
                awaitMessage("It was used already.");
                first.pause().stop().saveInstanceState(state);
                org.robolectric.shadows.ShadowLooper.idleMainLooper();

                LinkGate.confirm(LINK);
                try (var second = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
                    assertEquals(LINK, queue(second.get()).peek());
                    second.saveInstanceState(secondState);
                }
                if (closedMeanwhile) {
                    first.destroy();
                    // Android closed the app: only the saved states are left, and the screen on top comes back first.
                    LinkGate.reset();
                    ReflectionHelpers.setStaticField(AddComputerManually.KeptLink.class, "lastRequest", 0L);
                    try (var second = Robolectric.buildActivity(Screen.class, fromLink()).setup(secondState)) {
                        assertTrue("asks for nothing new", queue(second.get()).isEmpty());
                    }
                }
                org.robolectric.shadows.ShadowDialog.reset();
                if (closedMeanwhile) {
                    first = Robolectric.buildActivity(Screen.class).setup(state);
                } else {
                    first.restart().resume();
                }
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                assertNull(org.robolectric.shadows.ShadowDialog.getLatestDialog());
                assertNull(((TextInputLayout) first.get().findViewById(R.id.host_input)).getError());
                assertTrue(queue(first.get()).isEmpty() || !closedMeanwhile);
            } finally {
                first.close();
            }
        }
        LinkGate.reset();
    }

    /** The PC is in the list by now: closing the message leaves the form, trying again does not. */
    @Test public void closingAFailedPairingLeavesTheForm() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
            Screen activity = controller.get();
            Object actions = ReflectionHelpers.getField(activity, "hostActions");
            boolean[] again = {false};
            for (int button : new int[]{android.content.DialogInterface.BUTTON_POSITIVE,
                    android.content.DialogInterface.BUTTON_NEGATIVE}) {
                again[0] = false;
                ReflectionHelpers.callInstanceMethod(actions, "showPairingFailure",
                        ReflectionHelpers.ClassParameter.from(CharSequence.class, "PIN rejected."),
                        ReflectionHelpers.ClassParameter.from(Runnable.class, (Runnable) () -> again[0] = true));
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                androidx.appcompat.app.AlertDialog failed =
                        (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
                failed.getButton(button).performClick();
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                assertFalse(failed.isShowing());
                boolean retry = button == android.content.DialogInterface.BUTTON_POSITIVE;
                assertEquals(retry, again[0]);
                assertEquals(!retry, activity.isFinishing());
            }
        }
    }

    /** A PIN nobody sees runs out on the PC: a PC found in the background is paired once the screen is back. */
    @Test public void aPcFoundInTheBackgroundWaitsForTheScreen() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup().visible()) {
            Screen activity = controller.get();
            com.limelight.nvstream.http.ComputerDetails pc =
                    addedPc(com.limelight.nvstream.http.PairingManager.PairState.PAIRED);
            controller.pause();
            activity.addedByAddress(pc);
            assertFalse(activity.isFinishing());
            controller.resume();
            assertTrue(activity.isFinishing());
        }
    }

    /** The player confirmed a link before coming back: the PC found meanwhile must not close the form under it. */
    @Test public void aConfirmedLinkGoesBeforeAPcFoundInTheBackground() {
        for (var pairState : new com.limelight.nvstream.http.PairingManager.PairState[] {
                com.limelight.nvstream.http.PairingManager.PairState.PAIRED,
                com.limelight.nvstream.http.PairingManager.PairState.NOT_PAIRED}) {
            LinkGate.reset();
            try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
                Screen activity = controller.get();
                controller.pause().stop();
                activity.addedByAddress(addedPc(pairState));
                LinkGate.confirm(LINK);
                controller.restart().resume();
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                assertFalse(pairState + ": the form stays for the link", activity.isFinishing());
                assertNull(pairState + ": nothing stands in its way",
                        org.robolectric.shadows.ShadowDialog.getLatestDialog());
                assertEquals(LINK, queue(activity).peek());
            }
        }
        LinkGate.reset();
    }

    /** Else it came out again, with Try again for the PC before, once the new link's own failure was closed. */
    @Test public void aNewLinkTakesTheFailedPairingBeforeItOffTheScreen() {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class, fromLink()).setup()) {
            Screen activity = controller.get();
            ReflectionHelpers.callInstanceMethod(ReflectionHelpers.getField(activity, "hostActions"), "showPairingFailure",
                    ReflectionHelpers.ClassParameter.from(CharSequence.class, "PIN rejected."),
                    ReflectionHelpers.ClassParameter.from(Runnable.class, (Runnable) () -> { }));
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            android.app.Dialog failed = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertTrue(failed.isShowing());
            controller.pause().stop();
            LinkGate.confirm(LINK);
            controller.restart().resume();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            assertFalse("the old failure is gone", failed.isShowing());
            assertFalse("the form stays for the link", activity.isFinishing());
            assertEquals(LINK, queue(activity).peek());
        }
        LinkGate.reset();
    }

    @Test public void aPcThatIsPairedAlreadyOnlyClosesTheForm() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            activity.addedByAddress(addedPc(com.limelight.nvstream.http.PairingManager.PairState.PAIRED));
            assertTrue(activity.isFinishing());
            assertEquals(activity.getString(R.string.addpc_success),
                    org.robolectric.shadows.ShadowToast.getTextOfLatestToast());
        }
    }

    @Test public void aFailedRequestLetsTheLinkThrough() {
        LinkGate.reset();
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            ((TextView) activity.findViewById(R.id.hostTextView)).setText("pc.local");
            activity.findViewById(R.id.addPcButton).performClick();
            LinkGate.put(LINK);
            ReflectionHelpers.callInstanceMethod(activity, "setSubmitting",
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
            Intent asks = org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication()).getNextStartedActivity();
            assertEquals(PairLinkActivity.class.getName(), asks.getComponent().getClassName());
        }
        LinkGate.reset();
    }

    @Test public void addPcAcceptsV2AppAndWebInvitesInsideChatMessages() {
        String k = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
        String fp = "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqo";
        String v2App = "rubylight://invite#v=2&k=" + k + "&fp=" + fp
                + "&id=0123ABCD-ef&name=Living%20Room%20PC&exp=1900000000&perm=c";
        String v2Web = "https://rubylight.de/invite#v=2&k=" + k + "&fp=" + fp
                + "&id=0123ABCD-ef&name=Living%20Room%20PC&exp=1900000000&perm=c";
        String v2WebSlash = "https://rubylight.de/invite/#v=2&k=" + k + "&fp=" + fp
                + "&id=0123ABCD-ef&name=Living%20Room%20PC&exp=1900000000&perm=c";
        String[] pastedForms = {
                v2App,
                v2Web,
                v2WebSlash,
                "Hey! Hop in my game:\n" + v2App + "\nSee you there!",
                "Play with me on Rubylight! <" + v2Web + "> (paste under Add PC)",
                "Come join: " + v2WebSlash + ".",
        };
        for (String pasted : pastedForms) {
            try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
                Screen activity = controller.get();
                TextView field = activity.findViewById(R.id.hostTextView);
                TextInputLayout input = activity.findViewById(R.id.host_input);
                field.setText(pasted);
                activity.findViewById(R.id.addPcButton).performClick();
                assertNull("unexpected error for: " + pasted, input.getError());
                LinkedBlockingQueue<?> queue = ReflectionHelpers.getField(activity, "computersToAdd");
                assertEquals("queued invite for: " + pasted, 1, queue.size());
                assertEquals(pasted.trim(), queue.peek());
            }
        }
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            Screen activity = controller.get();
            TextView field = activity.findViewById(R.id.hostTextView);
            TextInputLayout input = activity.findViewById(R.id.host_input);
            field.setText("New link: https://rubylight.de/invite#v=3&k=" + k);
            activity.findViewById(R.id.addPcButton).performClick();
            assertEquals(activity.getString(R.string.invite_newer), input.getError());
            LinkedBlockingQueue<?> queue = ReflectionHelpers.getField(activity, "computersToAdd");
            assertTrue(queue.isEmpty());
        }
    }
}
