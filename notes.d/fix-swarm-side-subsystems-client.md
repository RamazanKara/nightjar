## en
- A folder download that fails or is cancelled no longer deletes a picked file that already had content in it.
- A leftover partial download no longer blocks downloading the same file again.
- Pending Downloads entries left behind by an interrupted download are cleaned up.
- An unresponsive forwarded USB device no longer freezes the app when a transfer is cancelled or the device is closed.
- If a hub profile was changed on the PC while its deletion was queued offline, Nightjar now asks instead of deleting the newer version silently.
## desktop
- Cover artwork memory is bounded on long libraries: a cover's ambient backdrop goes with the cover instead of being kept forever, and oversized cover images are rejected before decoding.
- Older cover versions are pruned from the cache, and the version-less cover copy now follows the newest version.
- The second screen now closes with Nightjar even if Nightjar exits ungracefully (Windows and Linux).
- Leaving a wake-relay PC that could not be told keeps the saved assignment, so the leave can be retried.
- Leftover staged clipboard files from a stopped session are cleaned up.
