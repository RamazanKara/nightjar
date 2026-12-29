# Play away from home

[Nightjar docs](index.md) › [Play anywhere](index.md#play-anywhere) · [Pairing](pairing.md) · [Troubleshooting](TROUBLESHOOTING.md)

Pair and test a stream at home first. With any Moonlight-compatible host, you can install a VPN such as Tailscale on both devices. With Rubylight you can also [connect directly](#without-a-vpn) or [join a private network in the apps](#private-networks). Nightjar leaves your router settings alone.

## Set up on Android

Long-press a saved PC, choose **PC settings…**, then **Play away from home**. The first step says whether this PC is ready to be played from other networks, or which step is left: turning on Play over the internet on the PC or on this device, or opening Nightjar once at home. Desktop says the same in the PC's **View details**. A PC that is ready needs no VPN, so the guide goes straight to the test. Otherwise it has three steps:

1. **Prepare at home.** Pair on the home network, check that a normal stream works, and keep the PC awake. Waking a sleeping PC from outside needs an always-on device on the home network, such as a [wake relay](#wake-the-pc-from-away); the guide does not set one up.
2. **Connect your devices.** **Open Tailscale setup** opens the official installation guide. Install Tailscale on the PC and on this device, sign in to your own account on both, and enable the connection. An existing VPN works as well. If Nightjar does not find the PC on the VPN, save its VPN address with **Add address**.
3. **Test this PC.** Switch this device to another network, such as mobile data, and run the test. It sends five small HTTPS requests that verify the paired PC's certificate. It does not start a game or a stream, measure bandwidth or change the host, and leaving the screen cancels it.

<p align="center">
  <img src="assets/shots/tv-away-from-home.webp" width="720" alt="Play away from home on a TV, step 2 of 3: connect both devices with a private VPN such as Tailscale">
</p>

## Without a VPN

**Settings → Streaming → Play over the internet** (on by default) reaches a PC without a VPN or port forwarding when its host offers it (Rubylight with Play over the internet on). Away from home, Nightjar tries the local network, the PC's IPv6 address and a forwarded port, and, if none of them answers within a second, also a direct path that both sides punch through their routers, found through public servers and a public peer-to-peer directory that holds only encrypted notes ([Privacy](PRIVACY.md)). Connect once at home or through a VPN such as Tailscale first, so the PC can give this device its key. While Nightjar still looks, the PC's line says so. The PC's line names the path in use. When none works, Nightjar says what to do from where you are: set the PC up once you're home, check your VPN, turn on **Play over the internet**, wake the PC, or try another network. The paths it tried and why each failed are in **View details** on desktop and in the message you get when you open the PC on Android.

If both routers change ports per destination, the direct punch fails. A forwarded port, IPv6, a system VPN or an in-app private network can still work.

## Private networks

Turn on **Play over the internet** in both apps, then restart Rubylight when it asks. Join the same network under **Settings → Network → Private networks** in Rubylight's local console and **Streaming → Private networks** in Nightjar. Sign in to Tailscale on both devices or approve both nodes in your ZeroTier controller. On Android TV, **Sign in** shows a QR code. Scan it with your phone. Tailscale keys expire after 180 days by default; choose **Sign in again** then, or disable key expiry for the device in Tailscale's admin console. Over Tailscale you can pair from away directly by adding the PC's Tailscale name or IP address; for ZeroTier, connect once at home to refresh the PC's addresses. See [Rubylight's setup steps](https://github.com/RamazanKara/Rubylight/blob/main/docs/internet-play.md#private-networks).

Nightjar tries that network alongside the direct punch. The provider may relay the encrypted stream, adding delay. You don't need a system VPN. A guest invite gives no access to this network. Turning off **Play over the internet** suspends the app's memberships. [Remove a profile](PRIVACY.md#private-networks) to delete its local identity.

## Wake the PC from away

Wake-on-LAN's magic packets don't cross the internet, so a sleeping PC can't be woken from away on its own. With a Rubylight PC that offers it, a wake relay does it for you: an always-on device on the PC's network, such as a Linux mini PC running desktop Nightjar's `nightjar wake-relay` ([how to run one](../protocol/desktop/README.md#away-wake-relay)), or an Android TV box running Nightjar from GitHub with **Settings → Streaming → Remote wake relay** on. Set it up once:

1. Pair the relay device with the PC in Nightjar, on the PC's network.
2. In the Rubylight console, turn on **Host control** for the relay (**Devices**, **Settings** beside it, **Custom permissions**), and **Play over the internet** and **Remote wake relay** under **Settings → Network → Discovery and internet** ([the PC's side](https://github.com/RamazanKara/Rubylight/blob/main/docs/internet-play.md#away-wake-relay)).
3. Keep `nightjar wake-relay` running on the computer, or turn on **Settings → Streaming → More → Remote wake relay** on the Android TV. The TV shows a quiet notification, pauses the relay while streaming and restarts it after a reboot. Keep the box connected to the home network in standby and test a wake before you leave. Some boxes disconnect to save power. The Google Play build does not include the relay service.
4. Connect this device once on the home network, so the PC gives it its wake access.

Away from home, waking the PC on Android asks the relay, through the same direct paths as [Play over the internet](#without-a-vpn), and says how it went: the wake signal sent, then the PC awake, or why not, for example the relay is offline or not on the PC's network, too many wake requests in a short time, a refused request (check this device's clock, or connect once at home to refresh its wake access), or a PC that did not answer within 45 seconds. When the PC offers waking from away but has no relay yet, Nightjar says that it can't be woken from outside the home network and how to set one up.

## Home network, Tailscale/VPN and Internet

Nightjar distinguishes three kinds of address when polling a PC and choosing stream settings:

- **Home network (LAN):** private RFC 1918 IPv4 addresses (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and standard local IPv6 ranges (`fc00::/7`, `fe80::/10`, excluding Tailscale's overlay prefix).
- **Private overlay VPN (Tailscale / CGNAT):** `100.64.0.0/10` (RFC 6598 Shared Address Space) and Tailscale's `fd7a:115c:a1e0::/48` IPv6 prefix. These are **not** treated as public WAN addresses and **not** treated as LAN; Nightjar keeps conservative VPN packet sizing (`1024` bytes) and skips LAN-only probes.
- **Public Internet (WAN):** publicly routable IPv4/IPv6 addresses (port forwarding) and punched **Play over the internet** paths.

When a PC has multiple addresses (for example a home LAN IP, a Tailscale `100.x.y.z` IP, and an IPv6 or forwarded WAN address), Nightjar keeps the extra addresses alongside the primary slots and probes them in precedence order (**local LAN → manual/VPN → IPv6 → remote WAN → extra saved addresses**, and away from home the **Play over the internet** path beside them, ended by the first address that answers). Adding a third address preserves earlier endpoints instead of overwriting them, and pinning an address restricts polling to that single endpoint.

## Test from Windows and Linux

In the PC's details, **Play away from home → Remote access → Test this PC** runs the same five-request check of the paired PC. The Tailscale setup steps are the same as above.

## Reading the result

A successful test confirms that the paired host is reachable from the current network and presents its paired identity. The response time includes the host's request processing, and a failed request is not a measure of video packet loss. The streaming ports and sustained bandwidth are only exercised by a real stream, and a test run from inside the home network cannot show whether remote access works.

With **View streams** or **Launch apps** permission, Rubylight can report this device's Tailscale route as **direct**, **DERP relay**, **peer relay** or **unknown**. For an in-app connection, Rubylight asks the embedded provider. For other connections it can check a separately installed Tailscale service on Windows. ZeroTier, idle peers and subnet routes can show **unknown** even when a stream works. The report omits addresses, other peers, names, keys and account details. The guide never sends traffic to force a direct route.
