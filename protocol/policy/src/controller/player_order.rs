//! Who is Player 1: the order of the controllers as the player chose it, for every Nightjar. A
//! choice lasts until Nightjar is closed, also for a controller that drops out and comes back. Until
//! somebody chooses, controllers are numbered as they come.
//!
//! Players count from 0 here, as on the wire.

use crate::controller::MAX_GAMEPADS;

/// How long a controller's line has the focus before that controller says hello: nothing rumbles
/// while the focus only runs past.
pub const DWELL_MS: u64 = 450;
/// The hello: both motors at this strength, before the Vibration setting shapes it.
pub const HELLO_STRENGTH: u16 = 0x6000;
pub const HELLO_MS: u32 = 220;

/// One physical controller, known again after it drops out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    /// Which model: vendor and product, or its name.
    pub model: String,
    /// Which one of that model (a serial number or the like); empty when it doesn't say.
    pub unit: String,
}

impl Who {
    pub fn new(model: impl Into<String>, unit: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            unit: unit.into(),
        }
    }

    /// Whether it can be `other`: one that says nothing of its unit may be any of its model.
    fn may_be(&self, other: &Self) -> bool {
        self.model == other.model
            && (self.unit == other.unit || self.unit.is_empty() || other.unit.is_empty())
    }
}

/// The order the player chose, empty until then. Controllers that are gone keep their number here.
#[derive(Clone, Debug, Default)]
pub struct PlayerOrder {
    seats: Vec<(Who, u8)>,
}

impl PlayerOrder {
    pub const fn new() -> Self {
        Self { seats: Vec::new() }
    }

    /// Whether anybody changed the order since Nightjar started.
    pub fn is_chosen(&self) -> bool {
        !self.seats.is_empty()
    }

    /// The player chose: the connected controllers have these numbers now.
    pub fn choose(&mut self, now: &[(Who, u8)]) {
        for (who, _) in now {
            if let Some(at) = best(&self.seats, who, |_| true) {
                self.seats.remove(at);
            }
        }
        // First, so one that came back is found before one that stayed away.
        self.seats.splice(0..0, now.iter().cloned());
    }

    /// The number `who` had, for one that comes back during a stream, where the others keep theirs:
    /// None when it is new, or another has that number now (a bit of `taken`).
    pub fn seat(&self, who: &Who, taken: u16) -> Option<u8> {
        let free = |number: u8| usize::from(number) < MAX_GAMEPADS && taken & (1 << number) == 0;
        best(&self.seats, who, free).map(|at| self.seats[at].1)
    }

    /// The connected controllers, as places in `present`, from Player 1 on: first those the player
    /// put in order, then the others as they stand.
    pub fn arrange(&self, present: &[Who]) -> Vec<usize> {
        let mut left = self.seats.clone();
        let mut ranks = vec![u8::MAX; present.len()];
        // The ones sure of their unit first: an unnamed twin must not take their place.
        for named in [true, false] {
            for (rank, who) in ranks.iter_mut().zip(present) {
                if *rank == u8::MAX
                    && let Some(at) = best(&left, who, |_| true)
                    && (!named || left[at].0 == *who)
                {
                    *rank = left.remove(at).1;
                }
            }
        }
        let mut order: Vec<usize> = (0..present.len()).collect();
        order.sort_by_key(|&i| ranks[i]);
        order
    }
}

/// The place of `who` among `seats` whose number passes: itself, else one that it may be.
fn best(seats: &[(Who, u8)], who: &Who, free: impl Fn(u8) -> bool) -> Option<usize> {
    let find = |same: &dyn Fn(&Who) -> bool| {
        (seats.iter()).position(|(seat, number)| free(*number) && same(seat))
    };
    find(&|seat| seat == who).or_else(|| find(&|seat| seat.may_be(who)))
}

/// The number a controller gets when its line is pressed: that of the one above it, who gets its own
/// in exchange. The first line changes with the second. None when there is nobody to change with.
///
/// `taken` has a bit for each number in use. `first` is the lowest a controller can have: 1 while
/// the on-screen controls are a player of their own. One that is alone below `first` players who
/// left moves up to them, so no gap has to stay.
pub fn change(taken: u16, mine: u8, first: u8) -> Option<u8> {
    let used = |number: &u8| taken & (1 << number) != 0;
    let last = MAX_GAMEPADS as u8;
    if mine >= last {
        return None;
    }
    (first..mine)
        .rev()
        .find(used)
        .or_else(|| (first < mine).then_some(first))
        .or_else(|| (mine + 1..last).find(used))
}

/// When a controller says hello: once, after its line has had the focus for [`DWELL_MS`], and at
/// once when it is pressed. `K` tells the controllers apart, not the lines.
#[derive(Clone, Debug)]
pub struct Hello<K> {
    focused: Option<(K, u64, bool)>,
}

impl<K> Default for Hello<K> {
    fn default() -> Self {
        Self { focused: None }
    }
}

impl<K: Copy + PartialEq> Hello<K> {
    /// Call while the list shows, with the controller whose line has the focus. Which one rumbles
    /// now, if any.
    pub fn focus(&mut self, on: Option<K>, now_ms: u64) -> Option<K> {
        let Some(key) = on else {
            self.focused = None;
            return None;
        };
        match &mut self.focused {
            Some((same, since, said)) if *same == key => {
                let due = !*said && now_ms.saturating_sub(*since) >= DWELL_MS;
                *said |= due;
                due.then_some(key)
            }
            other => {
                *other = Some((key, now_ms, false));
                None
            }
        }
    }

    /// How long until the focused one says hello; None when nothing is due.
    pub fn due_in(&self, now_ms: u64) -> Option<u64> {
        let (_, since, said) = self.focused.as_ref()?;
        (!said).then(|| DWELL_MS.saturating_sub(now_ms.saturating_sub(*since)))
    }

    /// Its line was pressed, so it rumbles now and not again for keeping the focus.
    pub fn pressed(&mut self, key: K, now_ms: u64) {
        self.focused = Some((key, now_ms, true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(name: &str) -> Who {
        Who::new("usb:045e:0b13", name)
    }

    /// Controllers at their numbers, as an app keeps them.
    struct Couch {
        order: PlayerOrder,
        here: Vec<(Who, u8)>,
    }

    impl Couch {
        fn new(names: &[&str]) -> Self {
            let here = (0..).zip(names).map(|(i, n)| (who(n), i)).collect();
            Self {
                order: PlayerOrder::new(),
                here,
            }
        }

        fn taken(&self) -> u16 {
            self.here.iter().fold(0, |mask, (_, n)| mask | (1 << n))
        }

        fn press(&mut self, name: &str) {
            let mine = self.number(name);
            let Some(to) = change(self.taken(), mine, 0) else {
                return;
            };
            for (_, number) in &mut self.here {
                if *number == mine {
                    *number = to;
                } else if *number == to {
                    *number = mine;
                }
            }
            self.order.choose(&self.here);
        }

        fn number(&self, name: &str) -> u8 {
            let of = |(w, _): &&(Who, u8)| w.unit == name;
            self.here.iter().find(of).unwrap().1
        }

        fn drop_out(&mut self, name: &str) {
            self.here.retain(|(w, _)| w.unit != name);
        }

        /// In a stream.
        fn back(&mut self, name: &str) {
            let taken = self.taken();
            let number = (self.order.seat(&who(name), taken))
                .unwrap_or_else(|| (!taken).trailing_zeros() as u8);
            self.here.push((who(name), number));
        }

        fn names(&self) -> Vec<&str> {
            let mut here: Vec<_> = self.here.iter().collect();
            here.sort_by_key(|(_, n)| *n);
            assert!(here.windows(2).all(|two| two[0].1 != two[1].1));
            here.iter().map(|(w, _)| w.unit.as_str()).collect()
        }
    }

    #[test]
    fn two_change_places_whichever_line_is_pressed() {
        let mut couch = Couch::new(&["a", "b"]);
        couch.press("b");
        assert_eq!(couch.names(), ["b", "a"]);
        couch.press("b");
        assert_eq!(couch.names(), ["a", "b"]);
    }

    #[test]
    fn with_more_than_four_one_climbs_to_the_top_and_nobody_shares_a_number() {
        let mut couch = Couch::new(&["a", "b", "c", "d", "e", "f"]);
        for _ in 0..5 {
            couch.press("f");
        }
        assert_eq!(couch.names(), ["f", "a", "b", "c", "d", "e"]);
        assert_eq!(couch.taken(), 0b11_1111);
    }

    #[test]
    fn one_that_drops_out_gets_its_number_back() {
        let mut couch = Couch::new(&["a", "b", "c"]);
        couch.press("c");
        couch.press("c");
        assert_eq!(couch.names(), ["c", "a", "b"]);
        couch.drop_out("c");
        couch.drop_out("b");
        couch.back("b");
        couch.back("c");
        assert_eq!(couch.names(), ["c", "a", "b"]);
    }

    #[test]
    fn a_number_somebody_else_took_meanwhile_stays_theirs() {
        let mut couch = Couch::new(&["a", "b"]);
        couch.press("b");
        couch.drop_out("b");
        couch.back("new");
        assert_eq!(couch.names(), ["new", "a"]);
        couch.back("b");
        assert_eq!(couch.names(), ["new", "a", "b"]);
    }

    #[test]
    fn two_of_one_model_without_a_serial_number_get_the_two_numbers() {
        let twin = Who::new("usb:045e:028e", "");
        let other = who("a");
        let mut order = PlayerOrder::new();
        order.choose(&[(twin.clone(), 0), (other.clone(), 1), (twin.clone(), 2)]);
        assert_eq!(order.seat(&twin, 0b010), Some(0));
        assert_eq!(order.seat(&twin, 0b011), Some(2));
        assert_eq!(order.seat(&twin, 0b111), None);
        assert_eq!(order.seat(&other, 0), Some(1));
    }

    #[test]
    fn before_a_stream_the_order_closes_up() {
        let mut order = PlayerOrder::new();
        assert_eq!(order.arrange(&[who("a"), who("b")]), [0, 1]);
        order.choose(&[(who("a"), 2), (who("b"), 1), (who("c"), 0)]);
        // "c" is off, and "new" is there for the first time.
        let here = [who("new"), who("a"), who("b")];
        assert_eq!(order.arrange(&here), [2, 1, 0]);
    }

    #[test]
    fn a_choice_forgets_no_one_who_is_away() {
        let mut order = PlayerOrder::new();
        order.choose(&[(who("a"), 1), (who("b"), 0), (who("c"), 2)]);
        // "b" is away while the others change.
        order.choose(&[(who("c"), 1), (who("a"), 2)]);
        assert_eq!(order.seat(&who("b"), 0b110), Some(0));
        assert_eq!(order.seat(&who("a"), 0), Some(2));
    }

    #[test]
    fn who_is_alone_moves_up_to_a_player_who_left() {
        assert_eq!(change(0b010, 1, 0), Some(0));
        assert_eq!(change(0b001, 0, 0), None);
        assert_eq!(change(0b000, 20, 0), None);
    }

    #[test]
    fn on_screen_controls_of_their_own_stay_player_1() {
        // The controllers are players 2 and 3.
        assert_eq!(change(0b111, 2, 1), Some(1));
        assert_eq!(change(0b111, 1, 1), Some(2));
        assert_eq!(change(0b011, 1, 1), None);
    }

    #[test]
    fn a_controller_says_hello_once_and_never_while_the_focus_runs_past() {
        let mut hello = Hello::default();
        for (at, key) in [(0, 1), (100, 2), (200, 3), (300, 1)] {
            assert_eq!(hello.focus(Some(key), at), None);
        }
        assert_eq!(hello.due_in(400), Some(DWELL_MS - 100));
        assert_eq!(hello.focus(Some(1), 300 + DWELL_MS), Some(1));
        assert_eq!(hello.focus(Some(1), 9_000), None);
        assert_eq!(hello.due_in(9_000), None);
        // Pressed: the app rumbles at once, and the focus that stays adds nothing.
        hello.pressed(2, 10_000);
        assert_eq!(hello.focus(Some(2), 20_000), None);
        assert_eq!(hello.focus(None, 21_000), None);
        assert_eq!(hello.focus(Some(2), 22_000), None);
        assert_eq!(hello.focus(Some(2), 22_000 + DWELL_MS), Some(2));
    }
}
