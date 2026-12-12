<p align="center">
  <img src="docs/images/logo.png" width="96" alt="Super-V Manager logo">
</p>

<h1 align="center">Super-V Manager</h1>

<p align="center">
  A simpler way to create and use Hyper-V virtual machines on your Windows PC.
</p>

<p align="center">
  <b>English</b> · <a href="README.fr.md">Français</a>
</p>

![Super-V Manager showing a running virtual machine](docs/images/en/overview.png)

Hyper-V is built into Windows, but the app that comes with it is showing its
age. Super-V Manager is a free, open-source app that replaces it for the
virtual machines (VMs) on your own PC. You pick a system, it gets downloaded
and installed, and you use your VM in the same window.

## Three reasons to try it

| A new VM in a few clicks | Everything in one window | Your graphics card in a VM |
|---|---|---|
| Pick Windows or a Linux system. It is downloaded, set up for your PC, and can even install itself. | The screen, files and settings of each VM are tabs. Folders keep the list tidy. | Share your graphics card with a VM from one dialog, without typing PowerShell commands. |

## Features

### Create

![The New VM form, set to download and install Ubuntu](docs/images/en/easy-setup.png)

* Choose what to install: Windows 11, Windows 10, Windows Server, Ubuntu,
  Debian, Kali Linux, Linux Mint, Fedora or Arch Linux
* The installation image is downloaded for you, and Linux images are checked
  against the official signature of the distribution
* Windows 11, Windows 10 and Ubuntu can install themselves: enter a user name
  and a password, and the installer does the rest
* Memory, processors, disk and security settings are chosen to suit your PC,
  and you can still change all of them
* Save a VM as a template and create copies of it later

Windows downloads are the free evaluation versions from Microsoft (90 days
for Windows 11 and 10, 180 days for Windows Server). For Windows Home or Pro,
use an ISO file of your own.

### Use

![The screen of a VM in the Console tab](docs/images/en/console.png)

* See and control each VM from a tab in the app, or in full screen
* Copy and paste text, pictures and files between your PC and a Windows VM
* Send files and folders to a running VM, Linux included
* Browse the files of a Windows VM, or open the disks of a VM that is turned
  off
* Take checkpoints and go back to them when something breaks

### Organize

![VMs sorted into folders](docs/images/en/folders.png)

* Sort your VMs into folders and subfolders, and find them with the search box
* *Easy* mode shows the essentials, *Advanced* mode shows every setting
* Dark and light themes
* Available in English and French, and you can add your own translation

### Graphics and network

![The dialog that shares the graphics card with a VM](docs/images/en/gpu.png)

* Share your graphics card with a VM (GPU partitioning). The driver is copied
  into the VM for you
* Networks have plain names: *Internet*, *Bridged*, *This PC only* and
  *Isolated*
* A network can be reserved for the VMs of one folder
* The networks that WSL and Windows create for themselves cannot be removed by
  mistake

It also does the everyday things you know from Hyper-V Manager: start, stop,
pause and save VMs, change their settings, manage disks, network adapters and
checkpoints, import and export.

## Comparison

How Super-V Manager compares with the tools Microsoft provides:

| | Super-V Manager | Hyper-V Manager | Windows Admin Center |
|---|:---:|:---:|:---:|
| Folders for VMs | ✅ | ❌ | ❌ |
| Downloads the system for you | ✅ | A few, in Quick Create | ❌ |
| Installs the system for you | ✅ Windows 11, 10, Ubuntu | ❌ | ❌ |
| VM screen inside the app | ✅ | ❌ Separate window | ✅ In the browser |
| Sending files to a VM | ✅ | Copy and paste only | ❌ |
| Graphics card sharing | ✅ | ❌ PowerShell only | ✅ On Windows Server |
| VM templates | ✅ | ❌ | ❌ |
| Remote servers and clusters | ❌ | ✅ | ✅ |
| Live migration | ❌ | ✅ | ✅ |
| Setup | One file, no installer | Built into Windows | Separate install, used in a browser |

Hyper-V Manager here includes Virtual Machine Connection and Quick Create,
which come with it. If you manage servers or clusters, the Microsoft tools are
the right choice.

Other open-source apps for Hyper-V are worth a look too, such as
[ExHyperV](https://github.com/Justsenger/ExHyperV) and
[VMPlex Workstation](https://github.com/0xf005ba11/vmplex-ws).

## Get started

1. Make sure Hyper-V is turned on. It is available on Windows 10 and 11 Pro,
   Enterprise and Education, and on Windows Server. To turn it on, search for
   *Turn Windows features on or off* in the Start menu, tick *Hyper-V* and
   restart.
2. Download `super-v-manager.exe` from the
   [Releases page](https://github.com/Aeryle/SuperV-Manager/releases).
3. Run it. There is nothing to install. Windows asks for administrator rights,
   as it does for Hyper-V Manager.
4. Click *New VM*.

Only curious? `super-v-manager.exe --demo` opens the app with sample VMs and
changes nothing on your PC. The screenshots on this page were taken that way.

## Good to know

* Super-V Manager is new (version 0.1.0). Expect some bugs, and keep a backup
  of the VMs you care about.
* It manages the VMs on your own PC. For remote servers, clusters or live
  migration, use Hyper-V Manager or Windows Admin Center.
* The VM screen has no sound. If you need it, *Open in Virtual Machine
  Connection* is in the menu of each VM.
* It only goes online when you ask it to download something. There is no
  telemetry and no automatic update.

## More screenshots

<p align="center">
  <img src="docs/images/en/files.png" width="49%" alt="The Files tab of a VM">
  <img src="docs/images/en/switches.png" width="49%" alt="The network switches">
</p>
<p align="center">
  <img src="docs/images/en/templates.png" width="49%" alt="The list of templates">
  <img src="docs/images/en/light.png" width="49%" alt="The light theme, in Advanced mode">
</p>

## Building from source

You need Rust and the Visual Studio C++ build tools.

```
cargo build --release
```

`tools/build-windows.sh` builds the Windows program from Linux or WSL.

## Documentation

The [reference](docs/reference.md) has the details: how downloads are
verified, what each feature needs and where its limits are, the command-line
options, and how the program is built and tested.

## License

MIT
