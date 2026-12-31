//! Where the player left the on-screen menu button, kept from stream to stream in `menu_button.json`.

use serde::{Deserialize, Serialize};

/// Its place as parts of the room it has in the window, 0 to 1 from the left and the top: it stands
/// at the same edge in a window of another size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MenuButtonPlace {
    pub x: f32,
    pub y: f32,
}
