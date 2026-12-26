# Installing NodeCraft

Downloads are on [GitHub Releases](https://github.com/CypherNaught-0x/nodecraft/releases). Each
release lists a `SHA256SUMS.txt`; compare a download's checksum against it if you want to be sure
the file is the one our CI built (`shasum -a 256 <file>` on macOS, `Get-FileHash <file>` in
PowerShell, `sha256sum <file>` on Linux).

> [!IMPORTANT]
> Until NodeCraft has code-signing certificates ([#100](https://github.com/CypherNaught-0x/nodecraft/issues/100)), the **macOS and Windows builds are not
> signed by a verified developer**. Your system will warn you the first time you open them. The
> steps below get past that warning once; after that the app opens normally.

## macOS

macOS builds are for Apple Silicon Macs (M1 and later) running macOS 11 or newer. Intel Macs are
no longer supported: they keep the last universal release, which still runs on them, but newer
releases don't ship an Intel build. If you installed a universal release on an Apple Silicon Mac,
download the `macos-arm64` release by hand.

1. Download `nodecraft-<version>-macos-arm64.dmg`, open it, and drag **NodeCraft** onto
   **Applications**.
2. Open NodeCraft from Applications (or Launchpad). macOS shows *"NodeCraft" Not Opened: Apple
   could not verify "NodeCraft" is free of malware…*. Click **Done** (not *Move to Trash*).
3. Open **System Settings › Privacy & Security** and scroll down to **Security**. Next to
   *"NodeCraft" was blocked to protect your Mac*, click **Open Anyway**, and confirm with your
   password or Touch ID.
4. In the dialog that follows, click **Open Anyway** again. From now on NodeCraft opens like any
   other app.

The *Open Anyway* button appears for about an hour after step 2; if it's gone, repeat step 2.
(Right-click › Open no longer skips this check on current macOS.)

**Command-line tool** (`nodecraft-cli-<version>-macos-arm64.zip`): unzip it and run
`./nodecraft-cli --version` in Terminal. macOS blocks it the first time; go to **System Settings ›
Privacy & Security**, click **Allow Anyway** next to *nodecraft-cli*, run the command again and
choose **Open**. Alternatively, download and unpack it from Terminal, which doesn't trigger the
check at all:

```sh
curl -fLO https://github.com/CypherNaught-0x/nodecraft/releases/download/v<version>/nodecraft-cli-<version>-macos-arm64.zip
unzip nodecraft-cli-<version>-macos-arm64.zip
./nodecraft-cli-<version>-macos-arm64/nodecraft-cli --version
```

## Windows

Pick the installer (`nodecraft-<version>-windows-x64.msi`, or `-arm64` for ARM PCs) or the portable
zip (`…-portable.zip`, no installation: unzip and run `nodecraft.exe`).

1. **Browser warning.** Edge may say the file *isn't commonly downloaded*. Click **…** next to the
   download › **Keep** › **Show more** › **Keep anyway**. (Chrome and Firefox may ask similarly;
   choose to keep the file.)
2. **SmartScreen.** When you run the installer or `nodecraft.exe`, Windows may show *Windows
   protected your PC*. Click **More info**, check that the app is NodeCraft, then click **Run
   anyway**. You only see this once per file.
3. The installer adds NodeCraft to the Start menu; the portable zip runs from wherever you unpacked
   it. The portable zip includes a `portable.txt`: while it sits next to `nodecraft.exe`, settings
   are kept in a `config` folder beside it instead of `%APPDATA%\nodecraft`.

**Smart App Control** (Windows 11): if it is turned on, Windows blocks unsigned apps outright and
offers no *Run anyway*. Until signed builds exist, the only way around it is turning Smart App
Control off (Windows Security › App & browser control › Smart App Control settings), which
Windows doesn't let you turn back on without resetting the PC. If you'd rather not, wait for
signed releases ([#100](https://github.com/CypherNaught-0x/nodecraft/issues/100)).

## Linux

No signing step is needed.

- **AppImage:** `chmod +x nodecraft-<version>-linux-x86_64.AppImage` and run it. On first run it
  adds itself to your application menu (set `NODECRAFT_NO_DESKTOP_INTEGRATION=1` to skip that).
- **Debian/Ubuntu:** `sudo apt install ./nodecraft-<version>-linux-x86_64.deb`
- **Fedora/openSUSE:** `sudo dnf install ./nodecraft-<version>-linux-x86_64.rpm` (or `zypper install`)
- **Flatpak:** `flatpak install --user nodecraft-<version>-linux-x86_64.flatpak`
- **Tarball:** unpack anywhere and run `bin/nodecraft`.

Use the `aarch64` files on ARM machines.

## Web (preview)

`nodecraft-web-<version>.zip` is a static site. Unzip it and serve the folder over HTTP from any
host or path, for example `python3 -m http.server` inside it, then open the page in a browser with
WebGPU or WebGL 2. Opening `index.html` from disk does not work, because browsers refuse to load
WebAssembly from `file://`. The browser can open and save projects, recover unsaved work and
paste PNG images (#118, #717, #633). It stores keys and provider server addresses per site.
Supported cards run when the provider allows requests from the app's origin. The **Providers**
panel configures a ComfyUI server and fetches its option lists in the background (#721).
See [provider and browser limits](providers.md).

### Live sharing in the browser

Open **Share** to start a room or join one. The browser uses the same `nodecraft-cli relay`
as the desktop. For local development, a page served over HTTP can connect to a relay on plain
WebSocket (`ws://`). A page served over HTTPS may only open a secure WebSocket (`wss://`): start
the relay with a certificate chain and its private key (PEM files, for example from Let's
Encrypt) and it serves `wss://` too, on the next port or `--tls-listen`:

```sh
nodecraft-cli relay --listen 0.0.0.0:7342 --tls-cert fullchain.pem --tls-key privkey.pem
```

Browsers and the desktop app then use `wss://<host>:7343/`; `ws://<host>:7342/` reaches the same
rooms without encryption. A link names the address it was shared through: for a browser on an
HTTPS page, change a `ws://` link's start to `wss://<host>:7343/` and keep the `#room=` or `#link=`
part. A TLS proxy in front of the relay works as well.

The desktop app takes an address without its start as `wss://`, or as `ws://` when it is this
machine or the local network, and warns when a project goes over `ws://` anywhere else. The
relay's certificate must be one the computer trusts.

A relay keeps its rooms only in memory unless you start it with a store folder:
`nodecraft-cli relay --store <folder>` keeps each room, its share links and its media there, so
a restart loses nothing and a share link works while its owner is away. A room nobody joined for
`--keep-days` (default 30) is forgotten. Past `--store-max-gib` (default 8) a room that grows
takes the place of those used longest ago, but only of rooms nobody used for seven days. If that
wouldn't make enough space, none of them goes, and the store keeps the growing room as it last had
it, with its current share links. Folders are named by a hash of the room id; the id is never
written. A relay from NodeCraft 0.6.0 or older doesn't read all that a newer one keeps there: keep a
copy of the folder before you go back.

### Sharing with other people

Once a project is shared, **Share** has a **Links** section. Make a link for each person: give it their
name, choose whether they look, comment or edit, and how long it works (1 hour to 30 days, or until you
revoke it). **Create and copy link** puts it on the clipboard; they paste it under **Share › Join** in
their NodeCraft. A link's menu changes its name, role or time, or revokes it. That counts at once for
people who are already in: a new role applies while they stay, and a revoked or expired link puts them
out. What they already received stays with them. Only the window that made a link can copy it again,
until it closes; make a new one if you need it later.

**People** lists who is here and what they may do. **Remove** revokes the link someone came with, which
also puts out anyone else using that link. It works in the window that made the link, and needs a relay
that says who came with which: one from NodeCraft 0.6.0 or older doesn't.

The **join link** under **Your other devices** opens the project with full control, its links included.
It can't be changed, revoked or run out, and who comes in with it can't be removed: keep it to yourself.
People who use it choose their own name (**Your name** in the same panel), and the list says so. To shut it
out, stop sharing and share the project in a **New room**.

**What others see** lists every canvas, sheet and Technique, before you share and while you do. Turn on
**Private** there, or **Keep private** in a canvas's menu in the Canvases panel, and the canvas, its
Techniques and the media only it uses stay with you. Making a canvas private while people are here takes it
from their projects, but they may have kept what they received. In a window that joined the project, that
takes it from the project it is shared from too, so NodeCraft asks first; save a copy there to keep it. A
canvas that a restored version brings back while you share is private until you turn that off. A card on a shared canvas that uses a
private Technique is still seen, with the Technique's name and settings, but others can't open or run it.

Stopping doesn't revoke links: on a relay that keeps the room they go on working. If there are any,
**Stop sharing** asks, and can revoke them first.

### Sharing again, and keeping a copy

After you stop sharing or restart the desktop app, **Share › Resume sharing** goes back into the same
room, with the same links. It continues from the project as last saved, so it is offered for that
file only: not for work recovered after a crash, nor for an older or another copy, which could undo
what others did. Open the file you last saved to go back. This needs a relay that still has the
room, or takes the project from you again. **New room** gives the project a new link; the old one no
longer leads to you.

A window that joined someone else's project holds it in memory. When the sharing ends or the window
closes, NodeCraft asks whether to keep a copy, if the link lets you edit. **File › Copies and backups › Save a copy…**
does it at any time.

### Running a relay others can reach

Anyone who can reach a relay can use it. Without further options, one address may have 64
connections and 16 projects open at once (`--per-address-connections`, `--per-address-rooms`);
connections from the relay's own machine aren't counted. If a proxy stands in front, every
connection has the proxy's address: start the relay with `--behind-proxy`, which turns these two
limits off, and limit connections in the proxy.

To decide who may share projects, put a token of 16 to 256 letters, digits and signs in a file
only the relay can read, and hand it to those people:

```sh
openssl rand -hex 24 > relay-token
nodecraft-cli relay --listen 0.0.0.0:7342 --access-token-file relay-token
```

They enter it once under **Share › Access token**; NodeCraft keeps it in the keychain, for that
relay. People who join a project need no token. Over plain `ws://` the token travels unencrypted,
as the project itself does: give people the `wss://` address. NodeCraft 0.6.0 and older can join projects on such a relay but can't
share one.

`--room-max-mib <n>` bounds how large one project's document, and its media, may each grow (at
most, and by default, 512). Every ten minutes (`--status-minutes <n>`, 0 for never) the relay
writes a line to its standard error with how many projects and people it has and how much it
holds, if that changed; it names neither. A peer that hasn't answered for a minute is let go, and
its app connects again by itself. When the relay is full, the app says so and keeps trying.

### Joining in the browser

The browser has a single window, so joining replaces the project in the current tab. It is refused
while that tab has changes of its own; save them first, or join in a new tab.

## Building from source

See [`development.md`](development.md): `cargo run --release -p nodecraft`. To keep a build of your
checkout installed beside the released app, with settings and keys of its own, use
[`cargo xtask install-dev`](development.md#installing-a-dev-build).

## Updates

NodeCraft checks GitHub for a newer release at startup and links its release notes. Turn that off
with **Don't check at startup** on the banner (there while the check is on), in **Settings › Updates**, which also
chooses whether early releases count, or with **Check for updates at startup: off** in the
command palette (`[updates] check = false` in the settings file); **Check for updates at startup:
on** turns it on again.

> [!NOTE]
> Released builds **can't install updates yet**: download the new version and install it over the
> old one. Settings and projects stay where they are.

In a build that carries an update key (see [`releasing.md`](releasing.md#owner-checklist)), the
macOS app in Applications, the AppImage and the Windows MSI install can replace themselves.
**Install update** downloads it in the background and checks its signature; **Restart to update**
then replaces this copy and reopens your project (unsaved changes come back through crash recovery).
Restarting waits while a generation runs. Other installs (the deb, rpm, Flatpak, the portable zip)
say where to get the new version instead. On Windows the installer asks for permission as it does
when you first install.

## Settings

**Settings** (⌘, or Ctrl+, or the project menu) has what you may want to change: theme, interface
size, motion, scrolling and zoom speed, recipes in exports, calls for attention, update checks and the media tools. A
change counts at once, nothing needs a restart, and **Reset** beside a setting takes it back to
what NodeCraft starts with. The browser version shows the settings that work there and keeps them in
that browser.

When a run ends, fails or needs a decision while you are in another app, the desktop app calls for attention: its dock icon bounces
once on macOS, its taskbar entry flashes on Windows, and on Linux the desktop marks the window in its own way. **Call for attention**
under Notices turns that off.

The desktop app keeps its settings in `config.toml`, which you can edit by hand (comments and unknown
keys are kept). Several windows can be open: each saves only what was changed in it, and takes over what the
others and your own edits changed when you come back to it or open Settings. The file is in:

| Platform | Folder |
|---|---|
| macOS | `~/Library/Application Support/nodecraft` |
| Windows | `%APPDATA%\nodecraft` (portable zip: `config\` next to `nodecraft.exe`) |
| Linux | `$XDG_CONFIG_HOME/nodecraft` (usually `~/.config/nodecraft`); Flatpak: `~/.var/app/io.github.cyphernaught0x.nodecraft/config/nodecraft` |

Set `NODECRAFT_CONFIG_DIR` to use another folder, or to an empty value to keep settings in memory
only. A window with its own folder doesn't know which projects your other windows have open; saving
still refuses to replace a file that changed since it was opened. A `portable.txt` next to the executable (next to `NodeCraft.app` on macOS) turns on portable
mode on any platform. (An installed [dev build](development.md#installing-a-dev-build) then uses `config-dev` instead of `config`.) A damaged file is renamed aside and the defaults are used; an invalid value
resets its section to the defaults, and the next save writes them over it.

```toml
schema_version = 1    # written by NodeCraft; leave it as it is
[appearance]
theme = "dark"        # or "light"

[canvas]
scroll = "pan"        # "zoom": the mouse wheel zooms, horizontal scroll still pans
zoom_speed = 1.0      # 0.25 to 4

[export]
include_recipe = false # true: exported images also hold how they were made
```

## The log and bug reports

The desktop app keeps a log in the `logs` folder of its settings folder (above): warnings, errors,
what it says about starting, saving and recovering, and where it panicked. It stays on your
computer; nothing is sent. **File › Help › Open log folder** shows it.

Every start writes its own file, `nodecraft-<start in UTC>-<process id>.log`. Files are at most
512 KB; a long session keeps its first and its last two. The ten newest sessions are kept, and older
files are removed when NodeCraft starts. Only NodeCraft's own log files are touched. With settings
kept in memory (`NODECRAFT_CONFIG_DIR` empty) no log is written.

For a bug report, choose **File › Help › Copy diagnostics…**. It shows NodeCraft's version, your system
and graphics card, whether FFmpeg was found, the latest warnings, and how the session before ended.
If several windows ran, it tells about one that crashed rather than one that closed normally. Read
it, choose **Copy**, and paste it into the report. The browser version collects no warnings, and the
text says so; the browser's developer console may show them.

Keys, tokens, prompts, quoted text, the paths and queries of links, file paths and your account
name are left out before a line is written. This works by the shape of the text and leaves out too
much rather than too little, but no rule finds everything: read the text before you share it.
Of paths in NodeCraft's settings folder, those of its own files stay readable, as
`<app-folder>/recovery/…`; anything else in that folder is left out like any other path.

NodeCraft tidies these folders itself, in the background. Lock files for projects that aren't open go
after a day, as do temporary files from a write that a crash cut off. Copies of unsaved work
(`recovery/session.journal.unrecovered-*`) stay until you recover and save them, or
delete them: **File › Copies and backups › Recovery copies…** lists them with what each one holds.

## Moving to another computer

**File › Copies and backups › Back up…** writes the open project with its media, and your techniques, saved files, Elements,
shaders and skills, to one `.ncbackup` file. Protect it with a passphrase: without one, anyone who has the
file can read it, and a lost passphrase can't be recovered. On the other computer choose **Restore a
backup…**. It adds to what is there and replaces nothing. Only the open project goes in, so back up each
project, or copy the other `.ncraft` files yourself.

API keys, accounts and settings are never in a backup: enter your keys again on the new computer, and
install plugins again. If NodeCraft is killed while it restores, a hidden folder named
`.nodecraft-restore-…` can stay in the folder you chose; you can delete it. The browser version has no
backups; save its project as a file instead.

## Optional FFmpeg tools

The desktop app plays videos on cards with a user-installed FFmpeg and ffprobe; it does not
bundle or install them. **Settings › Media tools** chooses each program with a file dialog, and **Check**
there says the version found; what it finds is used at once. At startup NodeCraft resolves each tool in this order: an absolute
`NODECRAFT_FFMPEG` / `NODECRAFT_FFPROBE` environment override, an absolute path in `[media]`
settings, then the first executable `ffmpeg` / `ffprobe` on `PATH` (`.exe` on Windows).
On macOS it then checks `/opt/homebrew/bin` and `/usr/local/bin`, so Homebrew tools are found
when Finder or the Dock starts the app without the shell’s `PATH`.
Choosing a program in Settings writes:

```toml
[media]
ffmpeg = "/usr/bin/ffmpeg"
ffprobe = "/usr/bin/ffprobe"
```

An invalid explicit path does not fall back to another executable. Discovery skips empty and
relative `PATH` entries, is bounded, and is not saved into settings. After installing FFmpeg while
NodeCraft is open, press **Check**; a changed environment variable needs a restart. Only you can choose a program:
a project can't name one, and agents may neither set these paths nor read them. Without the tools a video card explains how to install or configure
them. The same pair serves sound playback, video actions and Timeline rendering.
MP4 output additionally needs an H.264 encoder that works on the computer (the graphics hardware's, x264 or
OpenH264) and an AAC encoder in that FFmpeg; the usual full builds have them, and WebM needs neither.
HEVC, AV1, ProRes, 10-bit and HDR videos are converted before they are edited, with the decoders of that FFmpeg.
See [media-video.md](media-video.md) for capabilities, Flatpak/browser limitations and resource
contracts. Installing NodeCraft alone does not install a video toolchain.
