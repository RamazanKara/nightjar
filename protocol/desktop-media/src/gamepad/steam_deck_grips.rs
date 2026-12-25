//! Sends a Steam Deck back grip once. In Game Mode Steam Input may already turn L4, R4, L5 or R5
//! into a button of its virtual gamepad, while [`super::steam_deck_imu`] reads the same grip from
//! the Deck itself: sent as both, one press pressed two buttons in the game.
//!
//! The Deck's report shows which buttons are really pressed. A button that goes down on Steam's
//! gamepad right after a grip, but not on the Deck, is that grip's, and the grip itself stays
//! here. The first press of a grip waits [`HOLD_US`] for Steam's answer; from then on the grip
//! either goes out at once or not at all, until Steam's layout shows something else.

use nightjar_core::input::packets::button;

/// How long a grip not yet known waits for a button from Steam before it goes to the PC.
pub(super) const HOLD_US: u64 = 40_000;
/// How long after a grip a button from Steam still counts as that grip's.
const LEARN_US: u64 = 100_000;
/// How far a button from Steam may seem to come before its press: two threads read the two.
const EARLY_US: u64 = 20_000;
/// How long a button from Steam waits for the Deck's report that explains it, two reports.
const REPORT_US: u64 = 8_000;
/// How long a button let go on the Deck still explains the same button from Steam.
const EXPLAINS_US: u64 = 100_000;
/// How long a press that had to wait stays down on the PC at least.
const TAP_US: u64 = 40_000;

/// Buttons are `1 << SDL_GamepadButton` up to the D-pad, and these.
pub(super) const LEFT_TRIGGER: u32 = 1 << 28;
pub(super) const RIGHT_TRIGGER: u32 = 1 << 29;
/// Trackpad clicks, which Steam's gamepad has no button for.
pub(super) const LEFT_PAD_CLICK: u32 = 1 << 30;
pub(super) const RIGHT_PAD_CLICK: u32 = 1 << 31;

/// The grips' flags for the PC: R4, L4, R5 and L5.
const FLAGS: [u32; 4] = [
    button::PADDLE1,
    button::PADDLE2,
    button::PADDLE3,
    button::PADDLE4,
];

/// A press of one of the Deck's own buttons.
struct Press {
    button: u32,
    down_at: u64,
    up_at: Option<u64>,
    /// Steam's gamepad has shown it.
    answered: bool,
}

/// What is really pressed on the Deck.
#[derive(Default)]
pub(super) struct Physical {
    held: u32,
    presses: Vec<Press>,
    grips: u32,
    grip_down_at: [u64; 4],
}

impl Physical {
    /// One report: the buttons apart from the grips, and the grips' flags.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn update(&mut self, held: u32, grips: u32, at: u64) {
        for (down_at, flag) in self.grip_down_at.iter_mut().zip(FLAGS) {
            if grips & !self.grips & flag != 0 {
                *down_at = at;
            }
        }
        self.grips = grips;
        if held == self.held {
            return;
        }
        for press in &mut self.presses {
            if press.up_at.is_none() && held & press.button == 0 {
                press.up_at = Some(at);
            }
        }
        self.presses
            .retain(|press| press.up_at.is_none_or(|up| up + 2 * EXPLAINS_US >= at));
        let down = held & !self.held;
        self.presses.extend(
            (0..32)
                .map(|bit| 1 << bit)
                .filter(|button| down & button != 0)
                .map(|button| Press {
                    button,
                    down_at: at,
                    up_at: None,
                    answered: false,
                }),
        );
        self.held = held;
    }

    /// Whether a press on the Deck is behind Steam's `button` at `at`. Each explains one, and any
    /// more while it is held: a trigger that hovers where Steam's counts as pulled, or turbo.
    fn explain(&mut self, button: u32, at: u64) -> bool {
        let press = self
            .presses
            .iter_mut()
            .filter(|press| press.button == button && press.down_at <= at + EARLY_US)
            .find(|press| match press.up_at {
                None => true,
                Some(up) => at <= up || (!press.answered && up + EXPLAINS_US >= at),
            });
        press.map(|press| press.answered = true).is_some()
    }

    /// Whether something was pressed shortly before `at` that Steam's gamepad hasn't shown: Steam
    /// may have turned that into another button.
    fn unanswered_near(&self, at: u64) -> bool {
        self.presses
            .iter()
            .filter(|press| !press.answered)
            .any(|press| press.down_at <= at + EARLY_US && press.down_at + LEARN_US >= at)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Route {
    #[default]
    Unknown,
    /// Steam does nothing with it: the PC gets the grip. With a button that once came right after
    /// it all the same: a second time in a row makes it Steam's.
    Grip(Option<u32>),
    /// Steam presses this button for it.
    Steam(u32),
}

#[derive(Clone, Copy, Default)]
struct Grip {
    route: Route,
    held: bool,
    /// The press whose button from Steam may still come.
    pressed_at: Option<u64>,
    /// The PC sees it held.
    sent: bool,
    /// Whether this press was sent already.
    settled: bool,
    /// Until when a press that had to wait stays down at least.
    down_until: u64,
    /// When a press goes up that was let go before that.
    up_at: Option<u64>,
}

#[derive(Clone, Copy)]
struct Onset {
    button: u32,
    at: u64,
}

/// The four grips of one Deck, in the order of [`FLAGS`].
#[derive(Default)]
pub(super) struct Grips {
    grips: [Grip; 4],
    /// What Steam's gamepad holds.
    steam_held: u32,
    /// Buttons of Steam's that neither the Deck nor a grip has explained so far.
    onsets: Vec<Onset>,
    /// Until when nothing went to the PC: a grip pressed before that isn't pressed for the game.
    paused_until: Option<u64>,
}

impl Grips {
    /// A button or trigger of Steam's gamepad.
    pub(super) fn steam(&mut self, button: u32, down: bool, at: u64) {
        if !down {
            self.steam_held &= !button;
        } else if self.steam_held & button == 0 {
            self.steam_held |= button;
            self.onsets
                .retain(|onset| onset.at + LEARN_US + EARLY_US >= at);
            self.onsets.push(Onset { button, at });
        }
    }

    /// What Steam's gamepad holds when input goes to the PC again.
    pub(super) fn resume(&mut self, steam_held: u32) {
        self.steam_held = steam_held;
        self.onsets.clear();
    }

    /// The grips held on the Deck at `at`.
    pub(super) fn deck(&mut self, flags: u32, physical: &Physical, at: u64) {
        for (i, grip) in self.grips.iter_mut().enumerate() {
            let held = flags & FLAGS[i] != 0;
            if held == grip.held {
                continue;
            }
            grip.held = held;
            if !held {
                if grip.sent && at < grip.down_until {
                    grip.up_at = Some(grip.down_until);
                } else {
                    grip.sent = false;
                }
            } else if physical.grips & FLAGS[i] == 0
                || self
                    .paused_until
                    .is_none_or(|until| physical.grip_down_at[i] > until)
            {
                grip.up_at = None;
                grip.down_until = 0;
                grip.pressed_at = Some(at);
                grip.sent = matches!(grip.route, Route::Grip(_));
                grip.settled = grip.sent;
            }
        }
    }

    /// Decides what is due at `now`.
    pub(super) fn settle(&mut self, physical: &mut Physical, now: u64) {
        // A grip known to be Steam's only needs its button down, whoever else presses it too.
        for grip in &mut self.grips {
            let (Route::Steam(button), Some(pressed)) = (grip.route, grip.pressed_at) else {
                continue;
            };
            let onset = self.onsets.iter().position(|onset| {
                onset.button == button
                    && onset.at + EARLY_US >= pressed
                    && onset.at <= pressed + LEARN_US
            });
            if onset.is_some() || self.steam_held & button != 0 {
                grip.pressed_at = None;
            }
            if let Some(onset) = onset {
                let at = self.onsets.remove(onset).at;
                // The Deck's own press, if there is one too, has its answer with this.
                physical.explain(button, at);
            }
        }
        self.onsets
            .retain(|onset| !physical.explain(onset.button, onset.at));
        self.learn(physical, now);
        self.onsets
            .retain(|onset| onset.at + LEARN_US + EARLY_US >= now);
        for grip in &mut self.grips {
            grip.settle(&self.onsets, now);
        }
    }

    /// Gives what neither the Deck nor a known grip explains to the grip pressed last before it.
    fn learn(&mut self, physical: &Physical, now: u64) {
        let grips = &mut self.grips;
        self.onsets.retain(|onset| {
            if now < onset.at + REPORT_US || physical.unanswered_near(onset.at) {
                return true;
            }
            let last = grips
                .iter_mut()
                .filter(|grip| !matches!(grip.route, Route::Steam(_)))
                .filter(|grip| {
                    grip.pressed_at
                        .is_some_and(|at| at <= onset.at + EARLY_US && onset.at <= at + LEARN_US)
                })
                .max_by_key(|grip| (grip.pressed_at <= Some(onset.at), grip.pressed_at));
            let Some(grip) = last else {
                return true;
            };
            grip.pressed_at = None;
            if matches!(grip.route, Route::Grip(before) if before != Some(onset.button)) {
                grip.route = Route::Grip(Some(onset.button));
            } else {
                grip.route = Route::Steam(onset.button);
                grip.sent = false;
                grip.up_at = None;
            }
            false
        });
    }

    /// The grips the PC sees held.
    pub(super) fn sent(&self) -> u32 {
        self.grips
            .iter()
            .zip(FLAGS)
            .filter(|(grip, _)| grip.sent)
            .fold(0, |all, (_, flag)| all | flag)
    }

    /// When [`Self::settle`] next has something to send or end.
    pub(super) fn due_at(&self) -> Option<u64> {
        self.grips
            .iter()
            .flat_map(|grip| {
                let hold = grip
                    .pressed_at
                    .filter(|_| !grip.settled)
                    .map(|at| at + grip.hold());
                [hold, grip.up_at]
            })
            .flatten()
            .min()
    }

    /// Whether [`Self::settle`] has anything to look at.
    pub(super) fn pending(&self) -> bool {
        !self.onsets.is_empty()
            || self
                .grips
                .iter()
                .any(|grip| grip.pressed_at.is_some() || grip.up_at.is_some())
    }

    /// Nothing goes to the PC at `now` (the menu is open, the stream paused). What was learned
    /// stays.
    pub(super) fn pause(&mut self, now: u64) {
        for grip in &mut self.grips {
            *grip = Grip {
                route: grip.route,
                ..Grip::default()
            };
        }
        self.onsets.clear();
        self.paused_until = Some(now);
    }
}

impl Grip {
    fn hold(&self) -> u64 {
        // Known to be Steam's: only a changed layout leaves the button out.
        if matches!(self.route, Route::Steam(_)) {
            LEARN_US
        } else {
            HOLD_US
        }
    }

    fn settle(&mut self, onsets: &[Onset], now: u64) {
        if self.up_at.is_some_and(|up| now >= up) {
            self.up_at = None;
            self.sent = false;
        }
        let Some(pressed) = self.pressed_at else {
            return;
        };
        // A button that came just now may be this grip's: its next report tells.
        let waits = onsets
            .iter()
            .any(|onset| onset.at + EARLY_US >= pressed && now < onset.at + REPORT_US);
        if !self.settled && now >= pressed + self.hold() && !waits {
            self.settled = true;
            self.sent = true;
            self.down_until = now + TAP_US;
            self.up_at = (!self.held).then_some(self.down_until);
            if matches!(self.route, Route::Steam(_)) {
                self.route = Route::Unknown;
            }
        }
        if self.settled && now > pressed + LEARN_US + REPORT_US {
            self.pressed_at = None;
            self.route = Route::Grip(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::button::{PADDLE1, PADDLE2};
    use super::*;

    const A: u32 = 1;
    const B: u32 = 1 << 1;
    const X: u32 = 1 << 2;
    const MS: u64 = 1_000;

    /// Grips and the Deck's own buttons, stepped a millisecond at a time.
    #[derive(Default)]
    struct Deck {
        grips: Grips,
        physical: Physical,
        now: u64,
        /// The Deck's own buttons and its grips.
        own: u32,
        flags: u32,
    }

    impl Deck {
        fn new() -> Self {
            Self {
                now: 1_000 * MS,
                ..Self::default()
            }
        }
        /// Lets `ms` pass and returns every flag the PC saw meanwhile.
        fn pass(&mut self, ms: u64) -> u32 {
            let mut seen = 0;
            for _ in 0..ms {
                self.now += MS;
                self.grips.settle(&mut self.physical, self.now);
                seen |= self.grips.sent();
            }
            seen
        }
        fn grip(&mut self, flags: u32) {
            self.flags = flags;
            self.physical.update(self.own, flags, self.now);
            self.grips.deck(flags, &self.physical, self.now);
        }
        fn steam(&mut self, button: u32, down: bool) {
            self.grips.steam(button, down, self.now);
        }
        fn own(&mut self, held: u32) {
            self.own = held;
            self.physical.update(held, self.flags, self.now);
        }
        /// The Deck's own button, which Steam passes on 8 ms later.
        fn own_and_steam(&mut self, button: u32, down: bool) -> u32 {
            self.own(if down { button } else { 0 });
            let seen = self.pass(8);
            self.steam(button, down);
            seen
        }
        /// One press of L4 that Steam answers with `button` after `delay` ms.
        fn mapped_press(&mut self, button: u32, delay: u64) -> u32 {
            self.grip(PADDLE2);
            let mut seen = self.grips.sent() | self.pass(delay);
            self.steam(button, true);
            seen |= self.pass(80);
            self.grip(0);
            seen |= self.pass(delay);
            self.steam(button, false);
            seen | self.pass(300)
        }
        /// One press of L4 that Steam does nothing with.
        fn plain_press(&mut self, ms: u64) -> u32 {
            self.grip(PADDLE2);
            let mut seen = self.grips.sent() | self.pass(ms);
            self.grip(0);
            seen |= self.pass(300);
            seen
        }
        fn l4_is(&self) -> Route {
            self.grips.grips[1].route
        }
    }

    #[test]
    fn a_grip_steam_presses_a_button_for_never_reaches_the_pc() {
        let mut deck = Deck::new();
        for delay in [8, 0, 30, 12, 60, 95] {
            assert_eq!(deck.mapped_press(A, delay), 0, "{delay} ms");
        }
        let mut deck = Deck::new();
        assert_eq!(deck.mapped_press(LEFT_TRIGGER, 38), 0, "just in time");
    }

    #[test]
    fn a_grip_steam_leaves_alone_waits_once_and_then_goes_out_at_once() {
        let mut deck = Deck::new();
        deck.grip(PADDLE2);
        assert_eq!(deck.pass(39), 0);
        assert_eq!(deck.pass(1), PADDLE2);
        deck.pass(100);
        deck.grip(0);
        assert_eq!(deck.grips.sent(), 0);
        deck.pass(200);
        deck.grip(PADDLE2);
        assert_eq!(deck.grips.sent(), PADDLE2);
        assert_eq!(deck.grips.due_at(), None);
    }

    #[test]
    fn a_first_tap_shorter_than_the_wait_still_arrives_and_ends() {
        let mut deck = Deck::new();
        assert_eq!(deck.plain_press(15), PADDLE2);
        assert_eq!(deck.grips.sent(), 0);
        assert_eq!(deck.grips.due_at(), None);
    }

    #[test]
    fn a_late_answer_takes_the_grip_back_and_is_remembered() {
        let mut deck = Deck::new();
        deck.grip(PADDLE2);
        assert_eq!(deck.pass(70), PADDLE2);
        deck.steam(A, true);
        deck.pass(8);
        assert_eq!(deck.grips.sent(), 0);
        deck.grip(0);
        deck.steam(A, false);
        deck.pass(200);
        assert_eq!(deck.mapped_press(A, 70), 0);
    }

    #[test]
    fn a_changed_layout_is_noticed_both_ways() {
        let mut deck = Deck::new();
        assert_eq!(deck.mapped_press(A, 8), 0);
        assert_eq!(deck.plain_press(150), PADDLE2, "taken out of the layout");
        assert_eq!(deck.plain_press(150), PADDLE2);
        deck.grip(PADDLE2);
        assert_eq!(deck.grips.sent(), PADDLE2);
        deck.pass(150);
        deck.grip(0);
        deck.pass(100);
        // Put in again: once could be chance, twice isn't.
        deck.mapped_press(B, 8);
        deck.mapped_press(B, 8);
        assert_eq!(deck.mapped_press(B, 8), 0);
    }

    #[test]
    fn the_decks_own_buttons_are_not_taken_for_the_grips() {
        let mut deck = Deck::new();
        // X is pressed together with the grip and tapped so fast that it is up again already.
        deck.grip(PADDLE2);
        deck.own(X);
        deck.pass(5);
        deck.own(0);
        deck.pass(3);
        deck.steam(X, true);
        assert_eq!(deck.pass(60), PADDLE2);
        // Steam's X seems to come before the Deck's.
        let mut deck = Deck::new();
        deck.grip(PADDLE2);
        deck.pass(2);
        deck.steam(X, true);
        deck.pass(4);
        deck.own(X);
        assert_eq!(deck.pass(60), PADDLE2);
    }

    #[test]
    fn mashing_a_button_leaves_a_held_grip_down() {
        let mut deck = Deck::new();
        deck.plain_press(200);
        deck.plain_press(200);
        deck.grip(PADDLE2);
        for _ in 0..12 {
            deck.own_and_steam(A, true);
            deck.pass(20);
            deck.own_and_steam(A, false);
            for _ in 0..30 {
                deck.pass(1);
                assert_eq!(deck.grips.sent(), PADDLE2);
            }
        }
        assert_eq!(deck.l4_is(), Route::Grip(None));
    }

    #[test]
    fn a_hovering_trigger_or_turbo_is_not_taken_for_a_grip() {
        for button in [RIGHT_TRIGGER, A] {
            let mut deck = Deck::new();
            // Held on the Deck throughout, while Steam's goes up and down.
            deck.own_and_steam(button, true);
            deck.pass(400);
            for round in 0..5 {
                deck.steam(button, false);
                deck.pass(20);
                deck.grip(PADDLE2);
                let mut seen = deck.pass(10);
                deck.steam(button, true);
                seen |= deck.pass(200);
                assert_eq!(seen, PADDLE2, "round {round}");
                deck.grip(0);
                deck.pass(200);
            }
            assert_eq!(deck.l4_is(), Route::Grip(None));
        }
    }

    #[test]
    fn a_button_is_judged_by_when_it_came_not_by_when_the_loop_looks() {
        let mut deck = Deck::new();
        deck.own_and_steam(RIGHT_TRIGGER, true);
        deck.pass(400);
        deck.steam(RIGHT_TRIGGER, false);
        deck.grip(PADDLE2);
        deck.now += 14 * MS;
        deck.steam(RIGHT_TRIGGER, true);
        deck.now += 8 * MS;
        deck.own(0);
        deck.now += 6 * MS;
        assert_eq!(deck.pass(200), PADDLE2);
    }

    #[test]
    fn a_press_that_had_to_wait_is_long_enough_for_a_game() {
        let mut deck = Deck::new();
        deck.grip(PADDLE2);
        deck.pass(45);
        deck.grip(0);
        assert_eq!(deck.grips.sent(), PADDLE2, "5 ms so far");
        deck.pass(34);
        assert_eq!(deck.grips.sent(), PADDLE2);
        deck.pass(2);
        assert_eq!(deck.grips.sent(), 0);
        assert_eq!(deck.grips.due_at(), None);
    }

    #[test]
    fn a_grip_right_after_the_decks_own_same_button_stays_quiet() {
        let mut deck = Deck::new();
        assert_eq!(deck.mapped_press(A, 8), 0);
        deck.own_and_steam(A, true);
        deck.pass(40);
        deck.own_and_steam(A, false);
        deck.pass(40);
        assert_eq!(deck.mapped_press(A, 8), 0);
        assert_eq!(deck.l4_is(), Route::Steam(A));
        // Also learned from the first press like that.
        let mut deck = Deck::new();
        deck.own_and_steam(A, true);
        deck.pass(40);
        deck.own_and_steam(A, false);
        deck.pass(40);
        assert_eq!(deck.mapped_press(A, 8), 0);
    }

    #[test]
    fn a_mapped_grip_stays_quiet_while_its_button_is_held_on_the_deck() {
        let mut deck = Deck::new();
        assert_eq!(deck.mapped_press(A, 8), 0);
        deck.own_and_steam(A, true);
        deck.pass(300);
        assert_eq!(deck.plain_press(150), 0);
        assert_eq!(deck.l4_is(), Route::Steam(A));
    }

    #[test]
    fn a_button_steam_swaps_teaches_nothing_about_a_grip() {
        let mut deck = Deck::new();
        // Steam sends B for the Deck's A, pressed together with a grip it does nothing with.
        deck.own(A);
        deck.grip(PADDLE2);
        deck.pass(8);
        deck.steam(B, true);
        assert_eq!(deck.pass(60), PADDLE2);
        assert_ne!(deck.l4_is(), Route::Steam(B));
    }

    #[test]
    fn a_chance_button_does_not_take_a_known_grip_back() {
        let mut deck = Deck::new();
        deck.plain_press(200);
        deck.grip(PADDLE2);
        deck.pass(30);
        // Steam's long press of a button held for longer.
        deck.steam(B, true);
        deck.pass(100);
        assert_eq!(deck.grips.sent(), PADDLE2);
        deck.grip(0);
        deck.steam(B, false);
        deck.pass(100);
        assert_eq!(deck.plain_press(200), PADDLE2);
        assert_eq!(deck.l4_is(), Route::Grip(None));
    }

    #[test]
    fn two_grips_keep_their_own_buttons() {
        for gap in [0, 1, 5, 15, 25] {
            let mut deck = Deck::new();
            assert_eq!(deck.mapped_press(A, 28), 0);
            // R4 isn't in Steam's layout, known and not.
            for _ in 0..2 {
                deck.grip(PADDLE2);
                let mut seen = deck.pass(gap);
                deck.grip(PADDLE1 | PADDLE2);
                seen |= deck.pass(28 - gap);
                deck.steam(A, true);
                seen |= deck.pass(200);
                assert_eq!(seen, PADDLE1, "{gap} ms");
                assert_eq!(deck.grips.sent(), PADDLE1, "{gap} ms");
                deck.grip(0);
                deck.steam(A, false);
                deck.pass(200);
            }
        }
        // Two unknown ones, the second pressed right after the first one's button.
        let mut deck = Deck::new();
        deck.grip(PADDLE2);
        deck.pass(8);
        deck.steam(A, true);
        deck.pass(4);
        deck.grip(PADDLE1 | PADDLE2);
        assert_eq!(deck.pass(200), PADDLE1);
        assert_eq!(deck.l4_is(), Route::Steam(A));
        // Two unknown ones one after the other, each with its button.
        let mut deck = Deck::new();
        deck.grip(PADDLE2);
        deck.pass(8);
        deck.steam(A, true);
        deck.pass(22);
        deck.grip(PADDLE1 | PADDLE2);
        deck.pass(8);
        deck.steam(B, true);
        assert_eq!(deck.pass(200), 0);
        assert_eq!(deck.l4_is(), Route::Steam(A));
        assert_eq!(deck.grips.grips[0].route, Route::Steam(B));
    }

    #[test]
    fn a_pause_ends_everything_but_what_was_learned() {
        let mut deck = Deck::new();
        deck.plain_press(200);
        deck.grip(PADDLE2);
        deck.pass(5);
        deck.grips.pause(deck.now);
        assert_eq!(deck.grips.sent(), 0);
        assert_eq!(deck.pass(300), 0);
        assert_eq!(deck.l4_is(), Route::Grip(None));
        // Held on through the pause: it wasn't pressed for the game.
        deck.grips.resume(0);
        deck.grips.deck(PADDLE2, &deck.physical, deck.now);
        assert_eq!(deck.pass(300), 0);
        deck.grip(0);
        deck.pass(5);
        deck.grip(PADDLE2);
        assert_eq!(deck.grips.sent(), PADDLE2);
    }

    #[test]
    fn the_menu_leaves_no_wrong_button_behind() {
        // L4, which is Steam's A, chose something in the menu that closed it, and is still held.
        let mut deck = Deck::new();
        assert_eq!(deck.mapped_press(A, 8), 0);
        deck.grips.pause(deck.now);
        deck.pass(5);
        deck.physical.update(0, PADDLE2, deck.now);
        deck.pass(20);
        deck.grips.pause(deck.now);
        deck.pass(1);
        deck.grips.resume(A);
        deck.grips.deck(PADDLE2, &deck.physical, deck.now);
        assert_eq!(deck.pass(300), 0);
        deck.grip(0);
        deck.steam(A, false);
        deck.pass(300);
        assert_eq!(deck.l4_is(), Route::Steam(A));

        // A was held as the menu opened and let go in it.
        let mut deck = Deck::new();
        deck.own_and_steam(A, true);
        deck.grips.pause(deck.now);
        deck.own(0);
        deck.pass(300);
        deck.grips.pause(deck.now);
        deck.grips.resume(0);
        deck.pass(20);
        assert_eq!(deck.mapped_press(A, 8), 0);
    }
}
