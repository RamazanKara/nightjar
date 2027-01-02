"""Exercise Apple Pencil tilt, roll and hover-end code from Nightjar's iOS SDL patch without an iPad."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SDL = Path(__file__).resolve().parents[2] / "vendor/sdl3-src"
PATCH = SDL / "patches/ios-pencil-hover-roll.patch"


class IosPencilPatch(unittest.TestCase):
    @unittest.skipUnless(shutil.which("patch") and shutil.which("cc"), "needs patch and a C compiler")
    def test_pencil_geometry_roll_and_hover_patch(self):
        with tempfile.TemporaryDirectory() as work:
            files = (
                "src/video/uikit/SDL_uikitpen.h",
                "src/video/uikit/SDL_uikitpen.m",
                "src/video/uikit/SDL_uikitview.m",
                "src/events/SDL_touch.c",
            )
            for path in files:
                target = Path(work) / path
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(SDL / "SDL" / path, target)

            # Verify our patch applies cleanly before the tvOS patches on SDL_uikitview.m
            # (the exact sorted order sdl3-src/build.rs applies every patch in).
            for change in (
                PATCH,
                PATCH.with_name("tvos-back-leaves.patch"),
                PATCH.with_name("tvos-remote-keys.patch"),
                PATCH.with_name("tvos-remote-swipe.patch"),
            ):
                subprocess.run(["patch", "-p1", "-F0", "-i", str(change)], cwd=work, check=True)

            pen_m = (Path(work) / "src/video/uikit/SDL_uikitpen.m").read_text(encoding="utf-8")
            view_m = (Path(work) / "src/video/uikit/SDL_uikitview.m").read_text(encoding="utf-8")
            policy = pen_m.split("// Begin pencil geometry policy", 1)[1].split("// End pencil geometry policy", 1)[0]

            program = """
#include <assert.h>
#include <math.h>
#include <stdbool.h>
#include <stdio.h>

#define DEG(d) ((d) * 3.14159265358979323846 / 180.0)

static void near_f(float got, float want, float eps, const char *label) {
    if (fabsf(got - want) > eps) {
        fprintf(stderr, "FAIL %s: got=%.4f want=%.4f\\n", label, got, want);
        assert(0);
    }
}

""" + policy + """
int main(void) {
    float x = 0.0f, y = 0.0f;

    // 1. Upright (altitude = 90 deg) in any azimuth -> (0, 0).
    for (int deg = -180; deg <= 180; deg += 45) {
        UIKit_PencilTiltDegrees(DEG(deg), DEG(90.0), &x, &y);
        near_f(x, 0.0f, 0.01f, "upright x");
        near_f(y, 0.0f, 0.01f, "upright y");
    }

    // 2. Almost upright (altitude = 85 deg) pointing East -> (5, 0), NOT (90, 5).
    UIKit_PencilTiltDegrees(DEG(0.0), DEG(85.0), &x, &y);
    near_f(x, 5.0f, 0.05f, "almost upright east x");
    near_f(y, 0.0f, 0.05f, "almost upright east y");

    // 3. Flat (altitude = 0 deg) in all 8 compass directions.
    const struct { double az; float ex; float ey; } flat[8] = {
        {    0.0,  90.0f,   0.0f }, // E
        {   45.0,  90.0f,  90.0f }, // SE
        {   90.0,   0.0f,  90.0f }, // S
        {  135.0, -90.0f,  90.0f }, // SW
        {  180.0, -90.0f,   0.0f }, // W
        { -135.0, -90.0f, -90.0f }, // NW
        {  -90.0,   0.0f, -90.0f }, // N
        {  -45.0,  90.0f, -90.0f }, // NE
    };
    for (int i = 0; i < 8; i++) {
        UIKit_PencilTiltDegrees(DEG(flat[i].az), DEG(0.0), &x, &y);
        near_f(x, flat[i].ex, 0.05f, "flat x");
        near_f(y, flat[i].ey, 0.05f, "flat y");
    }

    // 4. 45 deg altitude in all 8 directions (diagonal must be atan(cos 45) = 35.264 deg).
    const float diag45 = 35.2644f;
    const struct { double az; float ex; float ey; } mid[8] = {
        {    0.0,  45.0f,    0.0f },
        {   45.0,  diag45,  diag45 },
        {   90.0,   0.0f,   45.0f },
        {  135.0, -diag45,  diag45 },
        {  180.0, -45.0f,    0.0f },
        { -135.0, -diag45, -diag45 },
        {  -90.0,   0.0f,  -45.0f },
        {  -45.0,  diag45, -diag45 },
    };
    for (int i = 0; i < 8; i++) {
        UIKit_PencilTiltDegrees(DEG(mid[i].az), DEG(45.0), &x, &y);
        near_f(x, mid[i].ex, 0.05f, "45deg x");
        near_f(y, mid[i].ey, 0.05f, "45deg y");
    }

    // 5. Typical right-hand hold (tail pointing bottom-right: az=+35 deg, alt=55 deg).
    UIKit_PencilTiltDegrees(DEG(35.0), DEG(55.0), &x, &y);
    near_f(x, 29.839f, 0.05f, "right-hand x");
    near_f(y, 21.883f, 0.05f, "right-hand y");

    // 6. Barrel roll: UIKit rollAngle grows CCW in radians; SDL is CW in [-180, 180).
    near_f(UIKit_PencilRollDegrees(0.0), 0.0f, 0.01f, "roll 0");
    near_f(UIKit_PencilRollDegrees(DEG(90.0)), -90.0f, 0.05f, "roll +90 CCW -> -90 CW");
    near_f(UIKit_PencilRollDegrees(DEG(-90.0)), 90.0f, 0.05f, "roll -90 CW -> +90 CW");
    near_f(UIKit_PencilRollDegrees(DEG(270.0)), 90.0f, 0.05f, "roll 270 CCW -> +90 CW");
    near_f(UIKit_PencilRollDegrees(DEG(180.0)), -180.0f, 0.05f, "roll 180 -> -180");
    near_f(UIKit_PencilRollDegrees(DEG(-180.0)), -180.0f, 0.05f, "roll -180 -> -180");
    near_f(UIKit_PencilRollDegrees(DEG(360.0)), 0.0f, 0.05f, "roll 360 -> 0");
    near_f(UIKit_PencilRollDegrees(DEG(45.0)), -45.0f, 0.05f, "roll +45 CCW -> -45 CW");

    // 7. Roll gating: iPadOS < 17.5 and non-roll Pencils (always 0) stay unknown; Pencil Pro sends once non-zero is seen.
    bool seen = false;
    assert(!UIKit_PencilShouldSendRoll(false, 0.5f, &seen) && !seen);
    assert(!UIKit_PencilShouldSendRoll(true, 0.0f, &seen) && !seen);
    assert(UIKit_PencilShouldSendRoll(true, 0.25f, &seen) && seen);
    assert(UIKit_PencilShouldSendRoll(true, 0.0f, &seen) && seen);

    return 0;
}
"""
            executable = Path(work) / "pencil-test"
            subprocess.run(["cc", "-std=c11", "-x", "c", "-", "-lm", "-o", str(executable)],
                           input=program, text=True, check=True)
            subprocess.run([str(executable)], check=True)

            # Structural checks on hover-end, release proximity, pre-16.4 hover tilt, and non-roll gating.
            self.assertIn("UIKit_HandlePenHoverEnd(self);", view_m)
            self.assertIn("SDL_SendPenProximity(0, apple_pencil_id, [view getSDLWindow], false, false);", pen_m)
            self.assertIn("SDL_SendPenProximity(timestamp, penId, window, false, false);", pen_m)
            self.assertIn("SDL_SendPenAxis(timestamp, penId, window, SDL_PEN_AXIS_XTILT, NAN);", pen_m)
            self.assertIn("UIKit_PencilShouldSendRoll(rollAvailable, rollAngle, &apple_pencil_has_roll)", pen_m)
            self.assertNotIn("FIXME: this might need adjustment", pen_m)


if __name__ == "__main__":
    unittest.main()
