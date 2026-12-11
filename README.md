# Super-V Manager

**English** · [Français](README.fr.md)

A native Windows application for managing the Hyper-V virtual machines on your
own PC. It covers the everyday work of Hyper-V Manager and adds what is
missing there: folders, a setup that downloads and verifies the installation
image for you, a console in a tab, file transfer, and GPU acceleration in one
dialog.

![The overview of a running virtual machine, with the folder tree on the left](docs/images/en/overview.png)

*The pictures on this page show the demo mode (`--demo`): a simulated host
that lets you try the whole interface without Hyper-V.*

## What it adds to Hyper-V Manager

Compared with the tools that come with Windows: Hyper-V Manager, Virtual
Machine Connection and Quick Create.

| | With Windows' own tools | With Super-V Manager |
|---|---|---|
| **Finding your virtual machines** | One flat list | Folders, nested as deep as you like, and a search box |
| **Creating one** | A wizard that asks for generation, memory, switch and disk, page by page | Say what you want to install; the virtual machine is sized for your PC |
| **Installation images** | You find, download and check the image yourself; Quick Create offers a short gallery | Six Linux distributions, downloaded and checked against the project's signature; Windows 11, 10 and Server evaluations from Microsoft's servers |
| **Installing the system** | The installer asks its questions | Windows 11, Windows 10 and Ubuntu are installed without their questions, with the account you chose |
| **Screen, keyboard and mouse** | A separate Virtual Machine Connection window per virtual machine | A *Console* tab that connects by itself |
| **Files** | Copy and paste in an enhanced session, or PowerShell | A *Files* tab: send files to a running guest, browse a Windows guest, open the disks of a powered-off one |
| **Graphics card** | No interface: GPU partitioning is set up in PowerShell and the driver files are copied by hand | One dialog that does the whole job, driver included |
| **Starting points** | Export and import | Templates: just the settings, or a full copy with everything installed |
| **Virtual switches** | External, Internal, Private | *Bridged*, *This PC only*, *Isolated*, each with a sentence saying what it does; a switch can belong to a folder |
| **Interface** | The classic management console | *Easy* or *Advanced*, dark or light, English or French, translatable with one file |

## A closer look

### Folders

Put a `/` in a name and it becomes a folder: `Lab/Web/Frontend` lives in
*Web*, inside *Lab*. Folders can be opened, collapsed, renamed, nested and
used as a drop target.

The structure is stored in the names themselves, in Hyper-V. There is no side
database to lose, and every other tool sees the same names. New virtual
machines keep their files in a matching directory tree.

![A folder with a sub-folder and two virtual machines](docs/images/en/folders.png)

### Easy setup, with downloads that are checked

*New VM › Easy* asks what to install and a few plain questions: the name,
*Should the virtual machine have internet?*, and where the installation image
comes from. Generation, Secure Boot, TPM, processors, memory and disk are
chosen for your PC.

![The Easy form, set to download Ubuntu Desktop and install it without questions](docs/images/en/easy-setup.png)

- **Download it for me.** Ubuntu Desktop and Server, Debian, Kali Linux, Linux
  Mint, Fedora and Arch Linux are downloaded and then checked against the
  OpenPGP signature of the distribution. The signing keys are built into the
  application, and a file that does not pass is deleted. The fingerprints are
  listed in the [reference](docs/reference.md).
- **Windows too.** Windows 11 and Windows 10 Enterprise (evaluation, 90 days)
  and Windows Server 2025, 2022, 2019, 2016 and 2012 R2 (evaluation, 180 days)
  come from Microsoft's Evaluation Center, in the language you pick. Microsoft
  publishes no signature for these images, and the application says so
  instead of calling them verified. It does make sure that every address on
  the way is Microsoft's, that the file is complete and in the language asked
  for, and that it is a Windows installation disc. It shows the SHA-256 at the
  end.
- **Your own image.** A file you choose is looked at, not trusted by its name:
  the form says what it recognised. A Windows 11 or Windows 10 image from
  Microsoft's download page can be compared with the checksums Microsoft
  publishes there (*Check it against Microsoft's checksums*).
- **Install without asking questions.** For Windows 11, Windows 10 and Ubuntu,
  give a user name and a password and the installer gets its answers from a
  small setup disc next to the virtual machine (Ubuntu's asks once whether to
  continue). The Overview offers to remove the disc afterwards.
- **Change…** hands everything to the *Custom* form, with every option.

### A console in a tab

Every virtual machine has a *Console* tab: its screen, keyboard and mouse
inside the application. Double-clicking a virtual machine opens it, and it
connects by itself as soon as the machine runs.

![The Console tab, connected to the demo guest](docs/images/en/console.png)

- **The keyboard is the real one.** Keys are sent as the keys you press, not
  as characters, so layouts, AltGr, dead keys and the keypad behave as on a
  real keyboard. Num Lock and Caps Lock in the virtual machine follow your PC.
- **Shortcuts go where you expect.** While the virtual machine has the
  keyboard, the Windows key, Alt+Tab and Print Screen go to it. A menu sends
  them when something on the way keeps them.
- **One pointer, no capture.** The mouse moves in and out freely.
- **Made to be used from afar.** It works the same when you reach your PC
  through remote control software such as Parsec or Remote Desktop.
- **A shared clipboard.** In the enhanced session, text, pictures and files
  can be copied between your PC and the virtual machine, and the guest's
  screen takes the size of the window. Without it, the clipboard's text can
  be typed into the virtual machine as key presses, which also works at a
  login prompt or in a boot menu.
- **A short path from key to picture.** In the basic session nothing is
  compressed or queued, and when Hyper-V offers it the picture is read
  straight from shared memory.

| Keys | |
|---|---|
| `Ctrl+Alt+←` | give the keyboard back to your PC |
| `Ctrl+Alt+End` | Ctrl+Alt+Del in the virtual machine |
| `Ctrl+Alt+Enter` | full screen on and off |

### Files in and out of a guest

![The Files tab: files waiting to be sent, and the guest's folders](docs/images/en/files.png)

- **Send to the guest**: copy files and whole folders into a running guest,
  without a password. It works with Linux guests too.
- **Browse the guest**: sign in to a running Windows guest to browse it,
  upload, download, delete and create folders.
- **Offline access**: mount the disks of a powered-off virtual machine on your
  PC, read-only or read-write, and open them in File Explorer.
- **Disk tools**: create, inspect, expand, shrink, compact, convert and merge
  VHD and VHDX files.

### GPU acceleration in one dialog

Hyper-V can share a slice of your graphics card with a virtual machine (GPU
partitioning), but Windows offers no interface for it. Here it is one dialog,
in *Advanced* mode:

![The GPU dialog: the graphics card to share, its share, and what setup changes](docs/images/en/gpu.png)

- picks the discrete graphics card by default, and lets you choose its share;
- copies your PC's GPU driver into the Windows guest, where Windows looks for
  it;
- adjusts the settings a virtual machine with a GPU needs, and tells you which.

After a driver update on your PC, *Update guest drivers* brings the guest back
in line. *Disable* detaches the GPU again.

### Switches that say what they do

![The switch manager, with a switch that belongs to the folder Lab/Web](docs/images/en/switches.png)

- Hyper-V's three kinds carry plain names: *Bridged* (virtual machines appear
  on your network), *This PC only* and *Isolated*. Windows' own Default Switch
  is shown as *Internet*.
- **Folder switches.** A switch can belong to a folder. Only the virtual
  machines in that folder are then offered it, which keeps a lab's network to
  the lab. It is a guard rail in this application, not a security boundary:
  other tools do not know about it.
- **Reset to defaults** brings the switches back to three clearly named ones,
  after showing exactly what would be removed.
- **Other programs' switches are left alone.** The switches that WSL and
  Windows make for themselves are shown with their owner and cannot be
  removed, renamed or restricted here.

### Templates

Save a virtual machine as a starting point, in one of two ways: only its
settings, or a full copy with everything installed on its disks. *New VM ›
From a template* creates from either, with name, processors, memory and
network still adjustable.

![The list of templates: a full copy and a configuration](docs/images/en/templates.png)

### Easy or Advanced, dark or light, your language

- The **Easy | Advanced** switch in the top bar decides how much is shown.
  *Easy* keeps to what most people change; *Advanced* shows every setting.
- **Dark and light** themes.
- **English and French** are built in, and the interface follows the language
  of Windows. A translation is one JSON file: *Add or edit a translation…*
  gives you a template with every text, and *Reload translations* applies your
  changes without a restart.

![The same overview in the light theme, in Advanced mode](docs/images/en/light.png)

### And the everyday work

- Start, shut down, turn off, save, pause, resume and reset
- A live overview: screen preview, CPU history, memory in demand next to
  memory assigned, uptime and the guest's IP addresses
- Settings: processors, nested virtualization, static and dynamic memory,
  Secure Boot, TPM, boot order, automatic start and stop actions, integration
  services, notes
- Storage: disks, DVD drives, ISO images and SCSI controllers
- Network: adapters, switch, VLAN, MAC address
- Checkpoints as a tree: take, apply, rename, export, delete one or a subtree
- Import, export, rename, delete; Hyper-V host settings
- An *Activity* list that shows what is running, with progress and *Cancel*

## What it does not do

- It manages the PC it runs on. Other computers, clusters, Replica and live
  migration stay with Hyper-V Manager.
- The built-in enhanced session carries the clipboard and the screen size, not
  sound or drives. *Open in Virtual Machine Connection* remains in every
  virtual machine's menu for those.
- Installing without questions covers Windows 11, Windows 10 and Ubuntu. Other
  systems ask their questions in the console.
- The Home and Pro editions of Windows are not downloaded: Microsoft hands
  them out through its download page only. The form gives the address and
  takes the file.
- Copying the GPU driver into a guest works for Windows guests whose system
  disk is not encrypted with BitLocker, with the virtual machine off.

This is version 0.1.0: young software. Export or checkpoint the virtual
machines that matter to you before handing them to any new tool.

## Getting started

You need:

- a 64-bit PC with Windows 10 or Windows 11 (Pro, Enterprise or Education) or
  Windows Server, with Hyper-V enabled, its PowerShell module included;
- an account that may manage Hyper-V: an administrator, or a member of the
  local *Hyper-V Administrators* group.

There is no installer. The program is a single file, `super-v-manager.exe`,
with nothing else to install. It asks for elevation when your account can
give it, as Hyper-V Manager does.

```
super-v-manager.exe                 manage Hyper-V on this computer
super-v-manager.exe --demo          try the interface with a simulated host
super-v-manager.exe --light         start with the light theme
super-v-manager.exe --language fr   use this language for this run
```

Preferences, templates and added languages are kept in
`%APPDATA%\Super-V Manager`.

## What it does with your PC and your network

- It uses the internet only for what you ask of it: downloading an
  installation image, or fetching Microsoft's published checksums to compare
  a file with. Both over `https` only.
- The password of an unattended installation never passes through PowerShell
  and is wiped from the activity list. On Ubuntu's setup disc it is stored as
  a salted hash; Windows needs it readable there, which is why the Overview
  reminds you to remove the disc.
- Folders live in the names of your virtual machines, and a switch's folder in
  the switch's notes. Hyper-V itself holds them, so other tools see them too;
  the application only remembers folders that are still empty.

## Building

On Windows, with Rust and the Visual Studio C++ build tools:

```
cargo build --release
```

From WSL or Linux, against an existing Visual Studio and Windows SDK
installation:

```
tools/build-windows.sh
```

The result is `target/x86_64-pc-windows-msvc/release/super-v-manager.exe`.
`cargo test` runs the tests, which need neither Hyper-V nor the network.

## More detail

The [reference](docs/reference.md) has the rest: the signing keys and exactly
what is verified in a download, everything about the console and the enhanced
session, the limits of each feature, the self-test for a real host, what the
tests cover and how the program is put together.

## Licence

MIT.
