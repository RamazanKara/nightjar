# JSON for other programs

[Nightjar docs](index.md) › [Launcher integrations](FRONTENDS.md)

`nightjar json <request>` lets a launcher, a plugin or a script use the PCs, games and settings Nightjar already has. It opens no window. Nightjar's own [Decky plugin](../decky/README.md) is built on it. It needs Nightjar 8.0.2 or later for Windows, Linux or macOS.

| Request | Answers with |
| --- | --- |
| `hosts` | `hosts`: the saved PCs and what they do now |
| `games <PC> [--covers]` | `games`: the PC's games. `--covers` first loads the covers this device doesn't have yet |
| `wake <PC> [--wait <seconds>]` | nothing more without `--wait`; with `--wait` (1–300 s), waits until the PC answers and returns `ready` and `state` |
| `state [--watch]` | what Nightjar streams. `--watch` writes a line a second until you stop reading |
| `disconnect` | nothing more; leaves the stream, or stops one that is starting, in every Nightjar window |
| `quit <PC> <game>` | nothing more; quits that game on the PC, streamed or not |
| `settings [changes]` | `settings`, after the changes |

`<PC>` is the PC's `id`, or its name in any case. To **start** a game, use [`nightjar stream <PC> <game>`](FRONTENDS.md#windows-and-linux) with the game's `uuid`, or its `name` when that is empty.

For `quit`, `<game>` is the game's `uuid`, or its `id` when that is empty. Always pass the game you showed the player: if the PC runs another one by now, nothing is quit and you get `other_game`. `quit <PC>` quits whatever that PC runs, and `quit` alone the game of the only stream.

In the Flatpak, write `flatpak run io.github.ramazankara.nightjar json hosts`.

## Every answer

One JSON object on one line of standard output. Messages for people go to standard error.

```json
{"interface":1,"nightjar":"8.1.0","ok":false,"error":{"code":"no_such_host","message":"no saved PC is named attic or has that UUID"}}
```

- The exit code is 0 when `ok` is true, 1 when it is false, and 64 for a command line Nightjar doesn't know. Versions before 8.0.2 answer every `json` request with 64.
- New fields can appear in any version, so ignore those you don't know. `interface` grows only when an existing field changes its meaning or goes away.

| `error.code` | Meaning |
| --- | --- |
| `no_such_host` | No paired PC has that id or name, or several have the name |
| `unpaired` | The PC no longer knows this device |
| `no_identity` | This device has never paired a PC |
| `away` | The PC doesn't answer |
| `cannot_wake` | Nightjar knows no network card to wake the PC by |
| `timeout` | `wake --wait` reached its time limit before the PC answered |
| `not_running` | The PC runs no game, or none it tells this device about |
| `other_game` | The PC runs another game than the one you named. Nothing was quit |
| `other_device` | Another device started the game, and only that device can quit it. A Rubylight PC tells this only to a device that has streamed the game too; for any other it is `not_running` |
| `no_stream` | There is no stream to leave |
| `several_streams` | More than one Nightjar window streams, so `quit` needs the PC and the game |
| `locked` | The PIN locks the whole of Nightjar. Only `state`, `disconnect` and quitting a streamed game work while that lock is on, and quitting only when the window doesn't ask for the PIN |
| `busy` | A Nightjar window is open and didn't answer. A quit or a disconnect it didn't answer isn't done later; try again |
| `no_channel` | Nightjar's windows can't be asked from here, so `state`, `disconnect`, `quit` and changed settings don't work. On Linux, set `XDG_RUNTIME_DIR` to the player's, usually `/run/user/1000` |
| `no_config`, `failed` | Something else; `message` says what |

## `hosts`

```json
{"id":"0F1E…","name":"Living room PC","state":"playing","can_wake":true,"running":{"id":7,"uuid":"A1B2…","name":"Amber Harbor"}}
```

`state` is `on`, `playing` (a game runs), `away` (asleep, off or not reachable: a network can't tell these apart) or `unpaired`. A Rubylight PC that runs another device's game is `on`, unless this device has streamed that game too. `running.name` is null for a game Nightjar has not seen in the PC's list. The answer takes up to four seconds when a PC is away.

## `games`

```json
{"ok":true,"host":"0F1E…","live":true,"games":[{"id":7,"uuid":"A1B2…","name":"Amber Harbor","running":true,"can_quit":true,"favourite":false,"hidden":false,"last_played":1766361600,"cover":"/home/deck/…/7-v2.img"}]}
```

- `live` is false when the PC is away and the list is the last one it sent.
- `can_quit` is true for the running game when this device can quit it. Offer `quit` only then. Nightjar before 8.3.0 doesn't send it.
- `favourite`, `hidden` and `last_played` (seconds since 1970, or null) are this device's own.
- `cover` is a PNG or JPEG file, whatever its name ends with, or null. Read it, don't change it.

## `wake`

Without `--wait`, `nightjar json wake <PC>` sends Wake-on-LAN and exits 0 with `{"interface":1,"nightjar":"…","ok":true}` as before.

With `--wait <seconds>` (1 to 300), it first checks whether the PC already answers. If not, it sends Wake-on-LAN once and keeps checking until the PC answers or the time limit runs out:

```json
{"interface":1,"nightjar":"…","ok":true,"ready":true,"state":"on"}
```

`state` is `on` or `playing`. If the PC answers as unpaired, you get `unpaired`. If the PC has no saved wake address and isn't already online, you get `cannot_wake`. If the time limit runs out before the PC answers, you get `timeout` (exit code 1).

## `state`

```json
{"ok":true,"open":true,"starting":false,"stream":{"host":"0F1E…","host_name":"Living room PC","game":"A1B2…","game_id":7,"game_name":"Amber Harbor","width":1280,"height":800,"fps":90,"hdr":true,"codec":"HEVC","bitrate_kbps":30000,"seconds":640,"live":{"shown_fps":89.97,"received_fps":90.0,"mbps":27.41,"network_ms":3.1,"host_ms":4.2,"decode_ms":2.2,"loss_percent":0.0}}}
```

`open` says whether a Nightjar window is open, and `stream` is null when none streams. `game` is the game's `uuid`, empty where the PC has none, and `game_id` its `id`. When several windows stream, you get one of them. `starting` is true from the moment a stream is asked for, also while the PC wakes up or a question waits for the player.

`ok` after quitting a streamed game means that Nightjar leaves the stream and asks the PC to quit. Whether the PC did is in `hosts`.

`live` holds the last second's measurements, null where there is none. `network_ms` is the round trip to the PC.

## `settings`

```json
{"ok":true,"settings":{"width":0,"height":0,"native_scale":100,"fps":90,"bitrate_kbps":0,"hdr":true}}
```

These are the main settings on Nightjar's settings page, used from the next stream on. A PC or game with settings of its own keeps them. 0 means this screen's size or rate, or an automatic bitrate. `native_scale` is the percentage of this screen's size that `width` and `height` 0 stand for.

| Change | Values |
| --- | --- |
| `--resolution` | `1280x800` and so on, or `native` for this screen's whole size |
| `--fps` | 10 to 500, or `display` |
| `--bitrate` | 500 to 2000000 Kbps, or `auto` |
| `--hdr`, `--no-hdr` | |

To change something for one stream only, give [`stream` its options](FRONTENDS.md#windows-and-linux) instead.
