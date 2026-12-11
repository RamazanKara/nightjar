## en
- **Android backup no longer copies synced-profile caches or WebView data.** The `hub_sync` caches and `app_webview` cookies/state are excluded from backup and device transfer, like pairing keys already were.
- **Play-over-the-internet records rotate their signing key every hour.** DHT directory nodes could previously link a device's records across days by its one static key; now the key changes hourly. Each record is also published under the old static key until a future release drops it, so PCs and devices that have not updated yet can still find it — those old-key copies stay linkable by that static key until then.
- **The legacy external-address lookup now follows Play over the internet.** With that setting off, Nightjar no longer asks STUN for a LAN PC's public address (desktop and Android); local and manual addresses are unaffected.
- **The automatic network test after a failure can be turned off (Android).** Under Settings → Streaming → Connection, the test now runs by itself only while the new switch is on (it is on by default); choosing Test the network by hand always works.

## desktop
- Update checks now send only a plain `Nightjar` user agent — no version or operating system — to GitHub.
