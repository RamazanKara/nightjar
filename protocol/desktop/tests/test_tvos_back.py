"""Exercise the press ownership code from Nightjar's tvOS patch without a UIKit runtime."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SDL = Path(__file__).resolve().parents[2] / "vendor/sdl3-src"
PATCH = SDL / "patches/tvos-back-leaves.patch"


class RemoteBack(unittest.TestCase):
    @unittest.skipUnless(shutil.which("patch") and shutil.which("cc"), "needs patch and a C compiler")
    def test_press_ownership(self):
        with tempfile.TemporaryDirectory() as work:
            # Match ios-deps.sh, including the second patch to the same UIKit responder.
            for path in ("src/video/uikit/SDL_uikitview.m", "src/events/SDL_touch.c"):
                target = Path(work) / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(SDL / "SDL" / path, target)
            source = Path(work) / "src/video/uikit/SDL_uikitview.m"
            for change in (PATCH, PATCH.with_name("tvos-remote-keys.patch"), PATCH.with_name("tvos-remote-swipe.patch")):
                subprocess.run(["patch", "-p1", "-F0", "-i", str(change)], cwd=work, check=True)
            view = source.read_text(encoding="utf-8")
            policy = view.split("// Begin remote press policy", 1)[1].split("// End remote press policy", 1)[0]
            # Each token stands for a distinct UIKit press. An unmatched end must never
            # release another device's held key, even within a mixed batch of presses.
            program = """
#include <assert.h>
#include <stdbool.h>
typedef int UIPress;
#define nil ((void *)0)
""" + policy + """
int main(void) {
    RemotePress select = {0}, menu = {0};
    UIPress remote, pad, back;
    assert(RouteRemotePress(&select, &remote, true, false) == RemoteKey);
    assert(RouteRemotePress(&select, &pad, true, false) == RemoteIgnore);
    assert(RouteRemotePress(&select, &pad, false, false) == RemoteIgnore);
    assert(RouteRemotePress(&menu, &back, true, true) == RemoteHome);
    // End a mixed set after the launcher has changed pages.
    assert(RouteRemotePress(&menu, &back, false, false) == RemoteHome);
    assert(RouteRemotePress(&select, &remote, false, false) == RemoteKey);
    // Cancellation or loss of activity clears ownership. A late release is inert.
    assert(RouteRemotePress(&menu, &back, true, false) == RemoteKey);
    assert(RouteRemotePress(&menu, menu.owner, false, true) == RemoteKey);
    assert(RouteRemotePress(&menu, &back, false, true) == RemoteIgnore);
    assert(RouteRemotePress(&menu, &back, true, true) == RemoteHome);
    assert(RouteRemotePress(&menu, menu.owner, false, false) == RemoteHome);
    assert(!menu.owner && !select.owner);
}
"""
            executable = Path(work) / "press-test"
            subprocess.run(["cc", "-std=c11", "-x", "c", "-", "-o", str(executable)],
                           input=program, text=True, check=True)
            subprocess.run([str(executable)], check=True)
            for phase in ("Began", "Ended", "Cancelled"):
                self.assertIn(f"routeRemote:presses event:event phase:UIPressPhase{phase}", view)
            self.assertIn("name:UIApplicationWillResignActiveNotification", view)
            self.assertIn("[self clearRemotePresses:nil]", view)
            self.assertNotIn("ControllerHolds", view)
            route = view.split("- (NSSet<UIPress *> *)routeRemote:", 1)[1].split("return keyboard;", 1)[0]
            self.assertLess(route.index("if (press.key)"), route.index("handleRemoteSelect:press"))
            self.assertIn("UIPressTypeMenu", route)
            # stream/remote_keys.rs and stream/text_field.rs tell a swipe, a button and typing apart.
            self.assertIn("NIGHTJAR_REMOTE_SWIPE ((Uint16)1)", view)
            self.assertIn("NIGHTJAR_REMOTE_BUTTON ((Uint16)2)", view)
            self.assertIn("source:source raw:NIGHTJAR_REMOTE_BUTTON]", view)
            self.assertIn("event.key.raw = raw;", view)
            # The release of a press the system took has a mark of its own, however it comes.
            self.assertIn("NIGHTJAR_REMOTE_CANCELED ((Uint16)3)", view)
            self.assertIn("raw:phase == UIPressPhaseCancelled ? NIGHTJAR_REMOTE_CANCELED : NIGHTJAR_REMOTE_BUTTON]", route)
            clear = view.split("- (void)clearRemotePresses:(NSNotification *)notification", 1)[1].split("\n}", 1)[0]
            self.assertIn("source:SDL_GLOBAL_KEYBOARD_ID raw:NIGHTJAR_REMOTE_CANCELED]", clear)
            names = [PATCH.name, "tvos-remote-keys.patch", "tvos-remote-swipe.patch"]
            self.assertEqual(names, sorted(names))  # The order build.rs applies them in.
            self.assertNotIn("pushRemoteKey", view.split("swipeGesture:(UISwipeGestureRecognizer", 1)[1])
            select = view.split("- (BOOL)handleRemoteSelect:", 1)[1].split("if (down)", 1)[0]
            self.assertIn("case SDL_SCANCODE_RETURN:", select)
            self.assertNotIn("SDL_SCANCODE_ESCAPE", select)
            self.assertNotIn("SDL_SCANCODE_PAUSE", select)
