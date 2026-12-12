# Super-V Manager: reference

The details behind the [README](../README.md) ([en français](../README.fr.md)):
what each feature does exactly and where its limits are, how to run, build and
test the program, and how it is put together. This document exists in English
only.

## Features

**Virtual machines**

- Create in three ways: *Easy* (pick what to install and answer a few plain
  questions), *From a template*, or *Custom* (every option); import, export,
  rename, delete
- Start, shut down, turn off, save, pause, resume, reset
- A built-in console for the screen, keyboard and mouse (see below)
- Live overview: screen preview, CPU history, memory in demand next to memory
  assigned (`5 GB / 8 GB`, in half-gigabyte steps), uptime, guest IP addresses
- Settings: processors, nested virtualization, static and dynamic memory, Secure Boot,
  TPM, boot order, automatic start/stop actions, integration services, notes
- Storage: create, attach and detach disks, DVD drives and ISO images, SCSI controllers
- Network: adapters, virtual switch, VLAN, static or dynamic MAC, MAC spoofing
- Checkpoints: tree view, take, apply, rename, export, delete one or a whole subtree
- Virtual switch manager with plainly named kinds, switches that belong to a
  folder, and a reset to a clear set of defaults (see below); Hyper-V host settings

**Folders**

A `/` in a virtual machine's name is a folder separator: `TestOne/Test` and
`TestOne/TestTwo` appear inside a folder `TestOne` that can be opened,
collapsed, renamed, nested (`Lab/Web/Frontend`) and used as a drop target.
Moving a virtual machine to a folder renames it, so the structure lives in
Hyper-V itself and is visible to every other tool; nothing is kept in a side
database. Only folders that are still empty are remembered locally. New virtual
machines store their files in a matching directory tree.

**Easy and Advanced**

The *Easy | Advanced* switch in the top bar decides how much is shown. In
*Easy*, a virtual machine's Settings page holds only what most people change:
processors, memory (with *Use only what is needed*) and notes, and the Network
tab leaves out VLAN and MAC settings. *Advanced* shows every setting and adds
the *Advanced* tab with GPU acceleration.

**Easy setup**

*New VM › Easy* asks what to install (Windows 11, Windows 10, Windows Server,
Ubuntu Desktop or Server, Debian, Kali Linux, Linux Mint, Fedora, Arch Linux,
or something else) and sizes the
virtual machine for this computer without asking: generation, Secure Boot
template, TPM for Windows 11, processors, memory and disk. What remains are
plain questions: the name, *Should the virtual machine have internet?*, where
the installation image comes from and, for Windows and Ubuntu, the user name
and password of the first account.

- A chosen image file is looked at, not trusted by its name: the form says
  what it recognised and sets the virtual machine up for what the image
  contains.
- *Install without asking questions* writes the answers to a small setup disc
  (`SuperV-Setup-….iso`) next to the virtual machine: an `autounattend.xml`
  for Windows, an autoinstall seed for Ubuntu (the password is stored as a
  salted SHA-512 hash there; Windows needs it readable). The Overview reminds
  you to remove the disc once the system is installed, and does it in one
  click. The password never passes through PowerShell and is wiped from the
  activity list.
- *Change…* hands everything to the Custom form.

**Downloads**

Easy setup can fetch the installation image itself (*Download it for me*).
This is the only part of the application that uses the network. Only
`https://` addresses are requested, redirects included; a download can be
cancelled, and what was fetched is kept and continued next time.

*Linux images* are kept only if they can be proved genuine:

1. The proof is downloaded first and checked against the distribution's
   signing key, which is built into the application and compared with its
   expected fingerprint at every use. Signatures with outdated hash
   algorithms, expired ones, and ones dated in the future or before their key
   existed are refused.
2. Only then is the image downloaded, to a `.part` file. It gets its real
   name only if it passes; anything else is deleted. An image already on disk
   goes through the same check before it is used again.

| Images | What is signed | Signing key built in |
|---|---|---|
| Ubuntu Desktop, Ubuntu Server | checksum list, signature beside it | `8439 38DF 228D 22F7 B374 2BC0 D94A A3F0 EFE2 1092` |
| Debian | checksum list, signature beside it | `DF9B 9C49 EAA9 2984 3258 9D76 DA87 E80D 6294 BE9B` |
| Kali Linux | checksum list, signature beside it | `827C 8569 F251 8CC6 77FE CA1A ED65 462E C8D5 E4C5` |
| Linux Mint (Cinnamon) | checksum list, signature beside it | `27DE B156 44C6 B3CF 3BD7 D291 300F 846B A25B AE09` |
| Fedora Workstation 45 | checksum list, signed inline | `4F50 A611 4CD5 C697 6A7F 1179 655A 4B02 F577 861E` |
| Fedora Workstation 46 | checksum list, signed inline | `D924 B10D 3E81 0DAB DD8B 56B5 96E7 E914 9121 1FCE` |
| Arch Linux | the image itself | `3E80 CA1A 8B89 F69C BA57 D98A 76A5 EF90 5444 9A5C` |

With a signed checksum list, the image's SHA-256 is computed while it arrives
and must equal the signed one. Arch signs the image directly, so the signature
is checked over the whole file. Fedora signs every release with a new key: the
newest release whose key the application knows is offered. The dialog shows
where each project documents its fingerprint, and the result names the signer.

*Windows images* come from Microsoft's Evaluation Center: Windows 11 and
Windows 10 Enterprise (they work for 90 days) and Windows Server 2025, 2022,
2019, 2016 and 2012 R2 (180 days), each in the languages Microsoft offers
there. Microsoft publishes no signature or checksum for these images, so they
cannot be verified the way the Linux images are, and the application says so
instead of calling them genuine. What it does enforce:

- every address on the way, redirects included, is a Microsoft one
  (`microsoft.com` and its sub-domains, `aka.ms`); anything else stops the
  download before a byte is fetched;
- the file must be the image and the language that were asked for, arrive
  complete to the byte, and be a Windows installation disc for this kind of
  PC; anything else is deleted;
- an interrupted download is only continued if the server confirms it is still
  the same version of the file;
- the SHA-256 is shown at the end and recorded beside the image
  (`<name>.sha256`); a copy on disk is used again only if it still matches.

Evaluation images hold one edition and need no product key; *Install without
asking questions* works with the Windows 11 and Windows 10 ones. The retail
images (Home, Pro) are not downloaded: Microsoft hands those out through its
download page only, and the form gives its address under *Use a file I already
have*. For such a file, *Check it against Microsoft's checksums* compares its SHA-256 with the ones Microsoft publishes on its
Windows 11 and Windows 10 download pages. A match proves the file is one
Microsoft offers today; no match is normal for an older release, an evaluation
image or one made with the Media Creation Tool. The result stays readable
under *Activity*.

**Templates**

A template is a starting point saved for later (*Templates* in the top bar,
*Save as template…* in a virtual machine's menu or in the Custom form), in one
of two modes:

- *Configuration*: only the settings, as if the New virtual machine form had
  been filled in. New virtual machines start with an empty disk.
- *Full copy*: the settings and a copy of the disks with everything installed
  on them, taken while the virtual machine is off. New virtual machines are
  independent copies with an identity of their own; the template can be saved
  again later to update it.

*New VM › From a template* creates from either kind, with name, processors,
memory and network still adjustable. Templates are small JSON files in
`%APPDATA%\Super-V Manager\templates`; full copies live in a folder you choose.

**Switches**

Hyper-V's three kinds are shown by what they do: *Bridged* (external: virtual
machines appear on your network), *This PC only* (internal) and *Isolated*
(private); Windows' own "Default Switch" is shown as *Internet*.

- *Folder switches.* A switch can belong to a folder; only virtual machines in
  that folder or its sub-folders can then be connected to it. Lists only offer
  the switches a virtual machine may use, and connecting is refused otherwise.
  Moving a virtual machine out of the folder, or narrowing a switch's folder,
  disconnects the adapters that no longer qualify and says so. The folder is
  recorded in the switch's notes in Hyper-V (`[Super-V folder: Lab/Web]`), so
  it survives restarts and other tools. It is a guard rail inside this
  application, not a security boundary: Hyper-V Manager and PowerShell do not
  know about it.
- *Reset to defaults…* brings the switches back to three clearly named ones:
  *Internet* (Windows' Default Switch, left as it is), *This PC only* and
  *Isolated*. The dialog lists every other switch with a tick box before
  anything is removed, can reconnect their virtual machines to *Internet*, and
  warns that removing a bridged switch briefly interrupts this computer's own
  connection on that adapter.
- *Switches of other programs* are left alone. WSL and Windows' own networking
  (the Default Switch, and every switch the Host Network Service keeps) create
  switches for themselves; removing one cuts that program off its network.
  They are shown with their owner, cannot be renamed, restricted or removed
  here, and a reset names them as "left as they are".

**Languages**

The interface follows the language of Windows, or the one chosen under
`⋯` › *Language*. French is built in. A language is one JSON file named after
its code (`de.json`), in a `lang` folder next to the program or in
`%APPDATA%\Super-V Manager\lang`:

```json
{ "language": "Deutsch", "strings": { "Start": "Starten", "Delete {name}": "{name} löschen" } }
```

*Add or edit a translation…* opens that folder and puts a template there with
every text of the program, and *Reload translations* applies changes without a
restart. A file only needs the texts it wants to change; anything missing
stays in English, and a file with the code of a built-in language overrides
single texts of it. A translation that loses a `{place}` is ignored for that
text rather than shown broken.

**Console**

Every virtual machine has a *Console* tab: its screen, keyboard and mouse
inside the application, without Virtual Machine Connection (`vmconnect.exe`).
Double-clicking a virtual machine opens it, and it connects by itself as soon
as the machine runs.

- *The keyboard is the real one.* While the console has the keyboard, keys are
  taken from the window's own key messages the moment they arrive, before the
  interface sees them, and sent as the scancodes the keys produce, so the
  virtual machine sees the keys you press, not characters: layouts, AltGr,
  dead keys, key repeat, the keypad (told apart from the arrow block and the
  main Enter key) and Pause all behave as on a real keyboard. This is where
  every Windows program gets its keys, so it works the same for a keyboard,
  an on-screen keyboard and the remote control software used to reach this
  computer. Hover the hint next to *Connected* to see how many key presses
  have left for the virtual machine.
- *The keypad works as it does on this computer.* Num Lock, Caps Lock and
  Scroll Lock in the virtual machine follow this computer: its state is sent
  when the console connects and each time it takes the keyboard, the lock keys
  act on both sides at once, and when the virtual machine reports a different
  state for a moment longer than a key press takes, the difference is
  corrected. The `NUM` and `CAPS` indicators show the state and warn when the
  two disagree. Following can be switched off in the toolbar.
- *The mouse needs no capture, and there is one pointer.* The pointer is
  positioned absolutely, with wheel (both directions) and the back/forward
  buttons. Over the virtual machine's screen this computer's own pointer takes
  the shape the guest asks for, as in Virtual Machine Connection: it moves with
  the hand instead of with the next frame, and remote control software (Parsec,
  Remote Desktop…) passes it on as a pointer instead of a picture of one
  trailing behind the viewer's. A guest that draws its pointer into its own
  screen (most Linux guests) says so, and this computer's pointer then becomes
  invisible over it. Should a guest draw its own without saying so, the pointer
  button in the toolbar hides this computer's arrow over the screen for good.
- *Shortcuts.* While the virtual machine has the keyboard, the Windows key,
  Alt+Tab, Alt+Esc, Ctrl+Esc and Print Screen go to it (the keyboard button in
  the toolbar turns this off; it is always on in full screen). Windows only
  hands those keys over through a keyboard hook, so one is installed while a
  console has the keyboard and this application's window is in front, and
  removed otherwise. While it is in place every key is read there, in the
  order it was pressed, so that a quick Alt+Tab cannot be split between this
  computer and the guest. Volume and media keys always stay here. The
  toolbar's tooltip says whether Windows granted the hook. With remote control
  software (Parsec, Remote Desktop…) these keys only arrive if that software
  passes them on; the menu next to *Ctrl+Alt+Del* sends them in any case
  (Windows key, Alt+Tab, Alt+F4, Ctrl+Esc, Ctrl+Shift+Esc, Win+R, Win+L,
  Print Screen).

  | Keys | |
  |---|---|
  | `Ctrl+Alt+←` | give the keyboard back to this computer |
  | `Ctrl+Alt+End` | Ctrl+Alt+Del in the virtual machine |
  | `Ctrl+Alt+Enter`, `Ctrl+Alt+Break` | full screen on and off |

- *A shared clipboard, in the enhanced session.* Hyper-V has no guest tools to
  install for this. It has two kinds of session. The basic one is the virtual
  machine's screen, keyboard and mouse, and has no way of carrying a
  clipboard. In the enhanced one, Hyper-V passes the connection on to the
  remote desktop service inside the guest, and that protocol's clipboard
  channel is the shared clipboard. The session button in the toolbar (two
  arrows) turns it on: what is copied on this computer can be pasted in the
  virtual machine with Ctrl+V and the other way round (text, pictures and
  files), and the guest's screen takes the size of the window, at this
  display's scaling. The guest asks its user to sign in, as it does for any
  remote desktop connection.

  A guest offers it once it has started, so the console shows the basic
  session during the boot and moves to the enhanced one by itself, and back
  when the guest restarts. What a guest needs:

  | Guest | |
  |---|---|
  | Windows 8.1 / Server 2012 R2 and later | nothing to install; not the Home editions, which have no remote desktop service. The *Remote Desktop Services* service must not be disabled. On Windows 11, sign-in with Windows Hello only (Settings, Accounts, Sign-in options) has to be off for accounts that sign in this way |
  | Linux | `xrdp` listening on Hyper-V's socket (Kali: `kali-tweaks`, Virtualization, *Configure the system for Hyper-V enhanced session mode*; Ubuntu: the image from Hyper-V's Quick Create), and once on this computer, from an elevated PowerShell: `Set-VM -VMName <name> -EnhancedSessionTransportType HvSocket`. Untested with this console, and probably refused by it: xrdp set up this way does not answer with the kind of sign-in the client library insists on after signing in to Hyper-V. The basic session is then shown, and *Open in Virtual Machine Connection* gives the enhanced one |

  *Allow enhanced session mode* in Host settings has to be on. When a guest
  does not take the session, the console says why and shows the basic one.
- *Type the clipboard*: types the text on this computer's clipboard into the
  virtual machine as key presses, which works at a login prompt, in a boot
  menu, in the basic session or in a guest without any integration (both
  sides need the same keyboard layout).
- *Fit or 1:1*, full screen, Ctrl+Alt+Del, reconnecting after a restart.

Built for a short path between a key press and the picture: input leaves at
once on a connection without send delays, mouse movements that pile up are
merged, nothing is compressed or encoded, no finished frame waits in a queue
behind the one on screen, and when Hyper-V offers it the picture is read from
the frame buffer it shares with programs on the same computer instead of
being sent over the connection. The toolbar says which is in use (*shared
memory*, *direct stream* or *enhanced session*). The basic session is the
default for that reason: the enhanced one goes through the guest's remote
desktop service, which encodes the screen and has it decoded here.

Limits: sound and drive redirection are not part of the enhanced session
here; *Open in Virtual Machine Connection* remains in the virtual machine's
menu for those. While this computer waits for clipboard data from the guest
(a paste here of something copied there), the interface waits with it, ten
seconds at most. Hyper-V lets one viewer at a time watch a virtual machine:
opening it elsewhere takes the screen away, and the console then waits for
*Connect* rather than taking it back. A guest without the Hyper-V mouse driver (a
running installer of an old system, for instance) will not follow the pointer.

**Files**

- *Send to guest*: copy files and whole folders into a running guest without
  credentials (Guest Service Interface; works with Linux guests). Files can be
  dropped onto the window when the app is not elevated.
- *Guest browser*: sign in to a running Windows guest (PowerShell Direct) to
  browse it, upload, download, delete and create folders.
- *Offline access*: mount a powered-off machine's disks on the host, read-only
  or read-write, and open them in File Explorer.
- *Disk tools*: create (dynamic, fixed, differencing), inspect, expand, shrink,
  compact, convert and merge VHD/VHDX files.

**GPU acceleration (advanced mode)**

Switch to *Advanced* in the top bar; each virtual machine then gets an
*Advanced* tab. *Set up GPU acceleration* shares a slice of a host graphics card
with the guest through GPU partitioning (GPU-P) and does the whole job:

1. picks the discrete GPU by default (any partitionable GPU can be chosen);
2. copies the host's GPU driver into the guest's system disk, in the layout
   Windows expects (`System32\HostDriverStore` plus the files the driver
   declares for guests), using what the driver itself registered;
3. attaches the GPU partition and sizes its video memory, encode, decode and
   compute budgets from the share you choose;
4. enables guest-controlled cache types and reserves memory-mapped I/O space;
5. turns off automatic checkpoints and replaces the *Save* stop action, because
   a virtual machine using a GPU partition cannot be saved or checkpointed.

After a host driver update, *Update guest drivers* brings the guest's copy back
in line (both versions must match). *Disable* detaches the GPU again.

Limits: the virtual machine must be off during setup; driver installation
supports Windows guests whose system disk is not BitLocker-encrypted (untick it
for Linux guests); the host needs Windows 10 2004 or later, or Windows 11, with a
GPU driver that supports partitioning.

## Running

Hyper-V must be enabled, including its PowerShell module. Managing Hyper-V
needs either an elevated session or membership of the local *Hyper-V
Administrators* group. The executable asks for elevation when the account can
provide it (as Hyper-V Manager does); otherwise it explains what is missing and
offers *Restart as administrator*.

```
super-v-manager.exe                    manage Hyper-V on this computer
super-v-manager.exe --demo             explore the interface with a simulated host
super-v-manager.exe --light            start with the light theme
super-v-manager.exe --language fr      use this language for this run
super-v-manager.exe --self-test <file> check the backend on this computer (see below)
super-v-manager.exe --console-test <vm> <file>
                                       check the console of a virtual machine (see below)
```

Preferences are stored in `%APPDATA%\Super-V Manager\settings.json`, templates
and added languages in the `templates` and `lang` folders next to it.

## Building

On Windows, with Rust and the Visual Studio C++ build tools:

```
cargo build --release
```

From WSL or Linux, against an existing Visual Studio and Windows SDK
installation (no extra tools needed, the linker that ships with Rust is used):

```
tools/build-windows.sh
```

The result is `target/x86_64-pc-windows-msvc/release/super-v-manager.exe`
(`target/release/super-v-manager.exe` for the plain build on Windows), a
single file with no runtime dependencies: the C runtime is linked into it
(`.cargo/config.toml`), so no Visual C++ redistributable is needed.

Set `SUPERV_EXECUTION_LEVEL=asInvoker` while building for a variant that never
asks for elevation at startup.

No C compiler is involved. `vendor/winscard` is a copy of that crate with one
dependency feature changed to keep it that way; `vendor/README.md` has the
details.

## Releases

Publishing a release on GitHub starts `.github/workflows/release.yml`. On
GitHub's Windows machines it runs the tests and builds the program from the
release's tag, then adds `super-v-manager.exe` to the release's files. Nothing
is attached when a test fails.

The tag has to be the version in `Cargo.toml`, with or without a leading `v`
(`v0.1.0` or `0.1.0`), because that is the version the program shows. So, for
a new version: change it in `Cargo.toml`, build once so that `Cargo.lock`
follows (the workflow builds with `--locked` and refuses a lock file that is
behind), commit both, then publish the release with the matching tag.

*Run workflow* on the repository's Actions page does the same without a
release. The executable is then kept with the run only, which is a way to try
a build before releasing it.

## Testing

```
cargo test
```

covers folder logic, the simulated host, downloads and their verification
(with a throwaway key and a fake server: a good signature, a signature by
another project's key, a changed list, an image that does not match, an
interrupted download, a link that leaves Microsoft's servers, a file that is
not the Windows image asked for; nothing real is fetched), the setup discs,
templates,
folder switches, the translations (the built-in languages must cover every
text and keep every `{place}`), the PowerShell bridge (against a real
Windows PowerShell when one is reachable), a static check that every cmdlet and
parameter used by the embedded scripts exists (`tools/validate-scripts.ps1`),
the self-test sequence against the simulated host, and the console: where each
key goes (guest, host or both), lock key following, the keypad, typing text,
pointer pictures and their scaling, both forms of the input messages, the
settings and the clipboard channel of the enhanced session, and a whole
session against a simulated guest. On Windows the tests also create a
window that is never shown and post key messages to it, to follow keys from
the message queue to the guest (keypad, AltGr, text without a key, shortcuts,
losing the focus) and to check which pointer the window answers with; nothing
is typed into or hooked on the desktop, and the clipboard's contents are left
alone (sharing is started and ended, nothing is copied). The enhanced session
itself needs a running guest with a remote desktop service and has no
automatic test. The screenshot tour types its demo
text the same way, through the real window. The notification cards are laid
out without a window to check that each one takes only the space it draws on,
that a click dismisses it (also while a dialog is open) and that the one under
the pointer stays.

The tests that talk to the real servers are left out unless asked for:

| `cargo test -- --ignored …` | What it fetches |
|---|---|
| `live_lists` | every Linux list and signature, a few kilobytes each |
| `live_microsoft_links` | the first bytes behind every Windows link, in every language |
| `live_microsoft_checksums` | Microsoft's two download pages |
| `live_microsoft_start` | the first 100 MB of one Windows image, stopped halfway and continued |
| `live_download` | one whole image: `SUPERV_LIVE_IMAGE` names it (`arch`, `windows-server-2022`, …), `SUPERV_LIVE_DIR` the folder to use |

`super-v-manager.exe --self-test report.txt`, run from an elevated session,
checks the real backend end to end. Existing virtual machines are only read.
All changes are made to a scratch virtual machine created in a temporary
folder (never started) and deleted at the end: create in a folder, settings,
disks and disk tools, DVD, network adapter, boot order, checkpoints, moving
and renaming folders, export, import and GPU partitioning. The report lists
each check.

Not covered by the self-test, because they need a running guest or change the
host itself: power actions, the guest file features, virtual switch and host
settings, TPM, and copying GPU drivers into a Windows guest.

`super-v-manager.exe --console-test <name or id> report.txt` connects to the
console of a running virtual machine the way the Console tab does and writes
down what happened: how long connecting took, how the picture arrives, what
the guest reports about its lock keys, and a picture of the screen
(`report-1.png`). It only watches. With `--console-keys` it also types (a few
spaces and backspaces to time the screen's reaction, a short text and three
keypad digits) and saves a second picture: use that with a virtual machine
made for testing, sitting at a prompt. Add `--demo` to run the same against
the simulated guest. The account needs access to the console: an elevated
session, membership of *Hyper-V Administrators*, or `Grant-VMConnectAccess`.

## Pictures in the READMEs

The pictures under `docs/images` come from the screenshot tour, which draws
every view against the simulated host:

```
super-v-manager.exe --demo --screenshot tour-en
super-v-manager.exe --demo --language fr --screenshot tour-fr
tools/readme-images.sh tour-en en
tools/readme-images.sh tour-fr fr
```

`--screenshot-from 23` starts the tour at the first view whose name starts
with that. The script copies the views the READMEs use and gives them their
names there. `docs/images/logo.png` is the application's own icon
(`src/icon.rs`) at 256 pixels.

## How it works

- `src/backend/scripts/svm.ps1` is a library of `Svm-*` functions that wrap the
  Hyper-V PowerShell module. `src/backend/ps_host.rs` keeps a small pool of
  hidden Windows PowerShell sessions and talks to them over a line protocol;
  arguments always travel as data, never as script text.
- The Hyper-V module caches what it reads per process, and that cache is
  wrong for a few seconds after a change (a new checkpoint is missing, a
  setting reads back empty, a DVD drive cannot be added where a hard drive
  was just removed). Reads therefore share the pooled sessions, every change
  runs in a session of its own, and after a change the pooled sessions are
  replaced.
- `src/backend/mod.rs` defines the `Backend` trait and the `Action` enum that
  describes every change. `hyperv.rs` implements it with PowerShell, `mock.rs`
  with the simulated host used by `--demo` and the tests.
- `src/app/` is the interface (egui). It never blocks on Hyper-V: queries and
  actions run on worker threads and report back through a channel.
- `src/folders.rs` derives the folder tree from virtual machine names.
- `src/fetch/` downloads installation images; `verify.rs` holds the signing
  keys and the OpenPGP and checksum checks. Nothing else uses the network.
- `src/media.rs` recognises installation images and writes the setup discs
  (its own small ISO 9660/Joliet writer); `src/templates.rs` stores templates.
- `src/i18n.rs` is the translation layer: every text goes through `t!("…")`,
  the build script collects those texts into the template, and
  `src/lang/*.json` are the built-in languages.
- `src/console/` is the built-in console. Hyper-V serves the screen of every
  virtual machine on local port 2179 as a remote desktop session with a
  preamble that names the virtual machine. `rdp.rs` speaks it with the IronRDP
  crates: preamble, TLS, sign-in as the current Windows user (CredSSP), then
  plain bitmap updates, or the shared-memory frame buffer when Hyper-V offers
  one. The same preamble with a suffix asks for the enhanced session, which
  Hyper-V hands to the guest's remote desktop service; `clipboard.rs` is this
  computer's side of the clipboard channel that comes with it (IronRDP's
  Windows clipboard, kept on the interface's thread for the length of the
  session), and the display control channel carries the window's size.
  `window.rs` looks at the application window's messages before the
  interface does; `keyboard.rs` takes the keys from there (and holds the
  optional hook for the shortcuts Windows keeps to itself); `cursor.rs` turns
  the guest's pointer into this computer's; `keys.rs` is the portable part
  that decides where each key goes and is covered by tests; `demo.rs` is the
  simulated guest behind `--demo`; `probe.rs` is `--console-test`.
