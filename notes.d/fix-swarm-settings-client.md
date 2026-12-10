## en
- Times and counts now use the right plural: "1 second/minute/picture burst window" instead of the plural form for a single one, in the launch timeout, PIN grace, stream-doctor and health messages.

## desktop
- Settings written by a newer Nightjar are kept when an older Nightjar saves: an older version now carries settings it does not know (and the newer settings version) through instead of dropping them.
- One-time migrations for settings files from before the settings-version markers: Auto-reconnect turns on, a 100% UI zoom becomes Auto, and a saved Captured mouse mode becomes Automatic. A choice made explicitly before the marker cannot be told from the old default, so it flips once and then stays as the user sets it.
